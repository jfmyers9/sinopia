use super::*;
use sinopia_core::{Display, Input, PixelFormat};
use sinopia_esp32::{
    sdcard::{Session, ShelfLabels},
    waveshare::Button,
    x4::{App, Event},
};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
enum Fault {
    #[default]
    None,
    Command(u8),
    Row(u8),
    MissingPulse,
    Stuck,
}

#[derive(Default)]
struct Trace {
    writes: Vec<(u8, Vec<u8>)>,
    now: u64,
    started: u64,
    fault: Fault,
}

impl Trace {
    fn commands(&self) -> Vec<u8> {
        self.writes.iter().map(|w| w.0).collect()
    }

    fn check_planes(&self, partial: bool) {
        let first = self.writes.iter().position(|w| w.0 == 0x13).unwrap();
        let writes = &self.writes[first..];
        let new = &writes[0].1;
        assert_eq!(new.len(), 60_000);
        assert!(new[48_000..].iter().all(|b| *b == 0xff));
        if !partial {
            assert_eq!(writes[1], (0x10, vec![0xff; 60_000]));
        }
        let old = &writes[writes.len() - 2];
        assert_eq!(old.0, 0x10);
        assert_eq!(&old.1, new);
        assert_eq!(writes.last().unwrap().0, 0x02);
        let bytes: usize = writes
            .iter()
            .filter(|w| matches!(w.0, 0x10 | 0x13))
            .map(|w| w.1.len())
            .sum();
        assert_eq!(bytes, if partial { 120_000 } else { 180_000 });
        assert_eq!(writes.iter().any(|w| w.0 == 0x91), partial);
    }
}

impl Bus for Trace {
    fn reset(&mut self, _: u32, _: u32, _: u32) -> io::Result<()> {
        Ok(())
    }

    fn read(&mut self, command: u8, response: &mut [u8]) -> io::Result<()> {
        response.copy_from_slice(match command {
            0x71 => &[0x13],
            0x70 => &[0, 0, 1, 0xff, 0xff],
            _ => panic!("unexpected read"),
        });
        Ok(())
    }

    fn write(&mut self, data: bool, bytes: &[u8]) -> io::Result<()> {
        assert!(!self.busy(), "command while BUSY");
        if !data {
            assert_eq!(bytes.len(), 1);
            self.writes.push((bytes[0], vec![]));
            self.started = self.now;
            if self.fault == Fault::Command(bytes[0]) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
        } else {
            let (op, payload) = self.writes.last_mut().unwrap();
            if matches!(*op, 0x10 | 0x13) {
                assert_eq!(bytes.len(), 100);
                if self.fault == Fault::Row(*op) && payload.len() == 23_900 {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
            }
            payload.extend_from_slice(bytes);
        }
        Ok(())
    }

    fn busy(&self) -> bool {
        self.writes.last().is_some_and(|w| w.0 == 0x12)
            && match self.fault {
                Fault::Stuck => true,
                Fault::MissingPulse => false,
                _ => (2..42).contains(&(self.now - self.started)),
            }
    }

    fn delay(&mut self, ms: u32) {
        self.now += u64::from(ms);
    }

    fn now_ms(&self) -> u64 {
        self.now
    }
}

fn frame() -> Frame {
    let mut page = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
    page.clear();
    page.set_gray(0, 0, 0);
    page
}

fn open() -> Panel<Trace> {
    let mut panel = Panel::open(Trace::default(), true).unwrap().unwrap();
    panel.0.writes.clear();
    panel
}

#[test]
fn opt_in_seeds_full_then_turns_with_retained_plane_and_stock_voltage() {
    let mut panel = open();
    let mut page = frame();
    panel.present_turn(&page).unwrap();
    assert_eq!(
        panel.0.commands(),
        [
            0x13, 0x10, 0x50, 0xe0, 0xe5, 0x00, 0x04, 0x82, 0x12, 0x50, 0x02
        ]
    );
    panel.0.writes.clear();
    panel.enable_differential();
    panel.present_turn(&page).unwrap();
    panel.0.check_planes(false);
    assert_eq!(
        panel.0.commands(),
        [
            0x13, 0x10, 0x50, 0xe0, 0xe5, 0x00, 0x04, 0x82, 0x12, 0x50, 0x10, 0x02
        ]
    );
    assert_eq!(panel.0.writes[4].1, [0x1e]);
    assert_eq!(panel.0.writes[10].1[0], 0x7f);
    page.set_gray(0, 0, 255);
    page.set_gray(479, 799, 0);
    panel.0.writes.clear();
    panel.present_turn(&page).unwrap();
    panel.0.check_planes(true);
    assert_eq!(
        panel.0.commands(),
        [
            0x13, 0x50, 0xe0, 0xe5, 0x00, 0x03, 0xe1, 0x04, 0x82, 0x91, 0x12, 0x92, 0x50, 0x10,
            0x02
        ]
    );
    let writes = &panel.0.writes;
    assert_eq!(writes[0].1[0], 0xff);
    assert_eq!(writes[0].1[47_999], 0xfe);
    assert_eq!(writes[1].1, [0x29, 7]);
    assert_eq!(writes[2].1, [2]);
    assert_eq!(writes[3].1, [0x5a]);
    assert_eq!(writes[4].1, [0x1f, 0x48]);
    assert_eq!(writes[5].1, [0]);
    assert_eq!(writes[6].1, [2]);
    assert_eq!(writes[8].1, [0x14]);
    assert_eq!(writes[12].1, [0xa9, 7]);
    panel.0.writes.clear();
    panel.present(&page).unwrap(); // menu, sleep or another non-turn
    panel.0.check_planes(false);
}

#[test]
fn fifty_turns_and_ten_wakes_use_one_frame_and_bounded_cleanup() {
    assert!(size_of::<History>() <= 4);
    let mut page = frame();
    let mut panel = open();
    panel.enable_differential();
    panel.present(&page).unwrap();
    for turn in 1..=50 {
        panel.0.writes.clear();
        page.set_gray(turn, turn, 0);
        panel.present_turn(&page).unwrap();
        panel.0.check_planes(turn % 6 != 0);
    }
    for _ in 0..10 {
        let mut wake = open();
        wake.enable_differential();
        wake.present(&page).unwrap();
        wake.0.check_planes(false);
        wake.0.writes.clear();
        wake.present_turn(&page).unwrap();
        wake.0.check_planes(true);
    }
}

#[test]
fn failed_sixth_turn_retries_full_then_resumes_the_fifty_turn_cadence() {
    let mut panel = open();
    panel.enable_differential();
    let mut page = frame();
    panel.present(&page).unwrap();
    for turn in 1..=50 {
        page.set_gray(turn, turn, 0);
        if turn == 6 {
            // The clean waveform and DTM1 copy finished but power-off
            // failed. Neither that attempt nor a failed cleanup retry
            // authorizes a differential transition.
            panel.0.fault = Fault::Command(0x02);
            panel.0.writes.clear();
            assert!(panel.present_turn(&page).is_err());
            panel.0.check_planes(false);
            panel.0.writes.clear();
            assert!(panel.present_turn(&page).is_err());
            assert_eq!(panel.0.commands(), [0x02]);
            panel.0.fault = Fault::None;
        }
        panel.0.writes.clear();
        panel.present_turn(&page).unwrap();
        if turn == 6 {
            assert!(panel.0.commands().starts_with(&[0x02, 0x13, 0x10]));
        }
        panel.0.check_planes(turn % 6 != 0);
    }
}

#[test]
fn failed_turn_never_reuses_uncertain_ram_or_interrupts_busy() {
    let page = frame();
    for fault in [
        Fault::Row(0x13),
        Fault::Command(0x04),
        Fault::Command(0x91),
        Fault::Command(0x12),
        Fault::MissingPulse,
        Fault::Stuck,
        Fault::Command(0x92),
        Fault::Row(0x10),
        Fault::Command(0x02),
    ] {
        let mut panel = open();
        panel.enable_differential();
        panel.present(&page).unwrap();
        panel.0.writes.clear();
        panel.0.fault = fault;
        let before = panel.0.now;
        assert!(panel.present_turn(&page).is_err(), "{fault:?}");
        assert!(panel.0.now - before <= 30_050);
        if fault == Fault::Command(0x12) {
            // A failed transmit may still have triggered a refresh. Wait
            // for that pulse before leaving partial mode and powering off.
            assert_eq!(panel.0.now - before, 10 + 42 + 10);
        }
        if fault == Fault::Stuck {
            assert_eq!(panel.0.commands().last(), Some(&0x12));
            let count = panel.0.writes.len();
            assert!(panel.present_turn(&page).is_err());
            assert_eq!(panel.0.writes.len(), count);
        } else if fault != Fault::Row(0x13) {
            assert_eq!(panel.0.commands().last(), Some(&0x02));
        }
        panel.0.fault = Fault::None;
        panel.0.writes.clear();
        panel.present_turn(&page).unwrap();
        let expected: &[u8] = match fault {
            Fault::Stuck => &[0x92, 0x02, 0x13],
            Fault::Command(0x92) => &[0x92, 0x13],
            Fault::Command(0x02) => &[0x02, 0x13],
            _ => &[0x13],
        };
        assert!(panel.0.commands().starts_with(expected), "{fault:?}");
        panel.0.check_planes(false);
        panel.0.writes.clear();
        panel.present_turn(&page).unwrap();
        panel.0.check_planes(true);
    }
}

struct Turn<'a>(&'a mut Panel<Trace>);

impl Display for Turn<'_> {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.0.present_turn(frame)
    }
}

#[test]
fn failed_plane_sync_does_not_acknowledge_progress_or_turns() {
    let mut panel = open();
    panel.enable_differential();
    let page = frame();
    let session = Session::open(None, &page, |_| {}).unwrap();
    let mut app = App::new(session, page).unwrap();
    app.start(&mut panel).unwrap();
    let previous = app.session().displayed();
    let turns = app.session().tools().totals().turns;
    panel.0.writes.clear();
    panel.0.fault = Fault::Row(0x10);
    let next = Event::Button(Button::Page(Input::Next));
    assert!(
        app.step(&mut Turn(&mut panel), next, &ShelfLabels::BUTTONS)
            .is_err()
    );
    assert!(panel.0.commands().contains(&0x92));
    assert_eq!(app.session().displayed(), previous);
    assert_eq!(app.session().tools().totals().turns, turns);
}
