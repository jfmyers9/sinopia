use super::*;
use crate::{
    sdcard::{Session, ShelfLabels},
    waveshare::Button,
    x4::{App, Event, panel_crc},
};
use sinopia_core::Input;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Call {
    #[default]
    Begin,
    Row(usize),
    Refresh,
    Busy,
    Acknowledge,
    Abort,
}

// Check the order and bounds as each call arrives. Keep only the next
// expected call, never a second image or an unbounded transaction log.
#[derive(Default)]
struct Bus {
    next: Call,
    fail: Option<Call>,
    busy_for: usize,
    polls: usize,
    attempts: usize,
    shown: usize,
    aborted: usize,
}

impl Bus {
    fn check(&mut self, call: Call, next: Call) -> io::Result<()> {
        assert_eq!(call, self.next);
        if self.fail == Some(call) {
            self.next = Call::Abort;
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.next = next;
        Ok(())
    }
}

impl Transport for Bus {
    fn begin(&mut self) -> io::Result<()> {
        self.attempts += 1;
        self.polls = 0;
        self.check(Call::Begin, Call::Row(0))
    }

    fn write_row(&mut self, i: usize, bytes: &[u8]) -> io::Result<()> {
        assert_eq!(bytes.len(), 100);
        let next = if i == 479 {
            Call::Refresh
        } else {
            Call::Row(i + 1)
        };
        self.check(Call::Row(i), next)
    }

    fn refresh(&mut self) -> io::Result<()> {
        self.check(Call::Refresh, Call::Busy)
    }

    fn busy(&mut self) -> io::Result<bool> {
        self.polls += 1;
        let busy = self.polls <= self.busy_for;
        let next = match (busy, self.polls) {
            (false, _) => Call::Acknowledge,
            (true, MAX_BUSY_POLLS) => Call::Abort,
            _ => Call::Busy,
        };
        self.check(Call::Busy, next)?;
        Ok(busy)
    }

    fn acknowledge(&mut self) -> io::Result<()> {
        self.check(Call::Acknowledge, Call::Begin)?;
        self.shown += 1;
        Ok(())
    }

    fn abort(&mut self) {
        assert_eq!(self.next, Call::Abort);
        self.next = Call::Begin;
        self.aborted += 1;
    }
}

#[test]
fn wrong_format_or_geometry_never_touches_the_bus() {
    let mut driver = Driver::new(Bus::default());
    for frame in [
        Frame::new(480, 800, 384_000).unwrap(),
        Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap(),
    ] {
        assert_eq!(
            driver.present(&frame).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert_eq!(driver.transport().attempts, 0);
    assert_eq!(driver.transport().aborted, 0);
}

#[test]
fn every_transport_fault_stops_once_and_allows_a_new_full_transaction() {
    let frame = crate::render_sample(|_| {}).unwrap();
    let expected = Some(panel_crc(&frame));
    let mut driver = Driver::new(Bus::default());
    // Driver state is constant size even on the largest supported frame.
    assert!(core::mem::size_of_val(&driver) <= core::mem::size_of::<Bus>() + 8);
    for (i, failure) in [
        Call::Begin,
        Call::Row(0),
        Call::Row(239),
        Call::Row(479),
        Call::Refresh,
        Call::Busy,
        Call::Acknowledge,
    ]
    .into_iter()
    .enumerate()
    {
        driver.transport_mut().fail = Some(failure);
        assert_eq!(
            driver.present(&frame).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        let bus = driver.transport();
        assert_eq!((bus.next, bus.aborted, bus.shown), (Call::Begin, i + 1, i));
        assert_eq!(
            driver.transfer_crc(),
            match failure {
                Call::Begin | Call::Row(_) => None,
                _ => expected,
            }
        );
        driver.transport_mut().fail = None;
        driver.present(&frame).unwrap();
        assert_eq!(driver.transport().shown, i + 1);
        assert_eq!(driver.transfer_crc(), expected);
    }
}

#[test]
fn busy_timeout_preserves_sleep_and_only_a_successful_retry_wakes_the_reader() {
    let frame = sinopia_reader::Limits::embedded().frame(480, 800).unwrap();
    let session = Session::open(None, &frame, |_| {}).unwrap();
    let mut app = App::new(session, frame).unwrap();
    let mut driver = Driver::new(Bus::default());
    app.start(&mut driver).unwrap();
    let original = app.session().displayed().unwrap();
    let labels = &ShelfLabels::BUTTONS;
    app.step(&mut driver, Event::Sleep, labels).unwrap();
    driver.transport_mut().busy_for = usize::MAX;
    let err = app.step(&mut driver, Event::Wake, labels).unwrap_err();
    assert_eq!(
        err.downcast_ref::<io::Error>().unwrap().kind(),
        io::ErrorKind::TimedOut
    );
    assert!(app.sleeping());
    let bus = driver.transport();
    assert_eq!((bus.polls, bus.aborted, bus.shown), (MAX_BUSY_POLLS, 1, 1));
    driver.transport_mut().busy_for = MAX_BUSY_POLLS - 1;
    app.step(&mut driver, Event::Wake, labels).unwrap();
    assert!(!app.sleeping());
    assert_eq!(driver.transport().polls, MAX_BUSY_POLLS);
    assert_eq!(driver.transport().shown, 2);

    let turn = Event::Button(Button::Page(Input::Next));
    driver.transport_mut().busy_for = MAX_BUSY_POLLS;
    assert!(app.step(&mut driver, turn, labels).is_err());
    assert_eq!(app.session().displayed(), Some(original));
    assert!(app.step(&mut driver, turn, labels).is_err());
    let bus = driver.transport();
    assert_eq!((bus.attempts, bus.shown, bus.aborted), (4, 2, 2));
}

#[test]
fn work_only_runs_once_after_busy_and_never_counts_as_an_acknowledgement() {
    let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
    for (busy_for, fail, expected, ok) in [
        (0, None, 0, true),
        (4, None, 1, true),
        (4, Some(Call::Refresh), 0, false),
        (4, Some(Call::Busy), 0, false),
        (4, Some(Call::Acknowledge), 1, false),
        (MAX_BUSY_POLLS, None, 1, false),
    ] {
        let mut driver = Driver::new(Bus {
            busy_for,
            fail,
            ..Default::default()
        });
        let mut staged = 0;
        let result = driver.present_with_work(&frame, &mut || staged += 1);
        assert_eq!(result.is_ok(), ok);
        assert_eq!(staged, expected);
        assert_eq!(driver.transport().shown, usize::from(ok));
        assert_eq!(driver.transport().aborted, usize::from(!ok));
    }
}
