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

#[test]
fn keyboard_waits_collect_input_without_changing_cleanup_cadence() {
    let mut panel = open();
    let page = frame();
    panel.enable_differential();
    panel.present(&page).unwrap();
    for edit in 1..=7 {
        panel.0.writes.clear();
        let mut polls = 0;
        panel.present_key(&page, true, &mut || polls += 1).unwrap();
        // Four completion waits and two power delays. Never poll during
        // the two one-millisecond assertion waits.
        assert_eq!(polls, 6);
        panel.0.check_planes(edit != 6);
    }
    panel.0.writes.clear();
    panel.present(&page).unwrap();
    panel.0.check_planes(false);
}

#[test]
fn keyboard_dispatch_preserves_turns_and_stops_at_cancel_or_failure() {
    use crate::x4_board::daily::{Board, Keyboard};
    use sinopia_core::touch::Gesture;
    use sinopia_esp32::x4::daily::{Input, Reader};
    use std::fs;

    struct Card(std::path::PathBuf);
    impl Drop for Card {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    let card = Card(std::env::temp_dir().join(format!("sinopia-typing-{}", std::process::id())));
    fs::create_dir(&card.0).unwrap();
    fs::write(
        card.0.join("book.epub"),
        include_bytes!("../../../../../../examples/the-tide-clock.epub"),
    )
    .unwrap();
    let mut panel = open();
    panel.enable_differential();
    let mut board = Board::open();
    let mut reader = Reader::open(&card.0, &mut board).unwrap();
    reader.start(&mut panel).unwrap();
    let tap = |x, y| Input::Reader(Event::Touch(Gesture::Tap(x, y)));
    for action in [tap(128, 646), tap(120, 180)] {
        reader.step(&mut panel, action, &mut board).unwrap();
    }
    assert!(reader.reading());
    let mut keyboard = Keyboard::default();
    panel.0.writes.clear();
    let step = keyboard
        .step(&mut reader, &mut board, &mut panel, tap(440, 400), |_| {
            panic!("queued on turn")
        })
        .unwrap();
    assert!(step.turn && !step.edit && !step.sleep && step.presented.is_some());
    panel.0.check_planes(true);
    assert_eq!(keyboard.next(None), None);
    if !cfg!(feature = "x4-connected") {
        return;
    }
    let position = reader.app().session().displayed().unwrap();
    let turns = reader.app().session().tools().totals().turns;
    let username = tap(190, 228);
    let cancel = tap(72, 640);
    let digits = [tap(32, 326), tap(78, 326), tap(124, 326), tap(170, 326)];
    for action in [tap(240, 400), tap(240, 595), username] {
        panel.0.writes.clear();
        let step = keyboard
            .step(&mut reader, &mut board, &mut panel, action, |_| {
                panic!("queued on navigation")
            })
            .unwrap();
        assert!(!step.turn && !step.edit);
        panel.0.check_planes(false);
    }
    let mut during_busy = [digits[1], digits[2], digits[3], cancel, tap(190, 138)].into_iter();
    panel.0.writes.clear();
    let step = keyboard
        .step(&mut reader, &mut board, &mut panel, digits[0], |device| {
            assert!(device.is_some());
            during_busy.next()
        })
        .unwrap();
    assert!(step.edit && !step.turn && !step.sleep && step.presented.is_some());
    panel.0.check_planes(true);
    let next = keyboard.next(None).unwrap();
    assert_eq!(next, digits[1]);
    panel.0.writes.clear();
    keyboard
        .step(&mut reader, &mut board, &mut panel, next, |device| {
            assert!(device.is_some());
            None
        })
        .unwrap();
    panel.0.check_planes(true);
    assert_eq!(
        panel.0.commands().iter().filter(|&&op| op == 0x12).count(),
        1
    );
    let burst = panel.0.writes[0].1.clone();
    assert_eq!(keyboard.next(None), Some(cancel));
    panel.0.writes.clear();
    let step = keyboard
        .step(&mut reader, &mut board, &mut panel, cancel, |_| {
            panic!("queued on exit")
        })
        .unwrap();
    assert!(!step.edit && !step.turn);
    panel.0.check_planes(false);
    assert_eq!(keyboard.next(None), None);
    assert!(!reader.loading());

    reader.step(&mut panel, username, &mut board).unwrap();
    for digit in digits {
        panel.0.writes.clear();
        reader.step(&mut panel, digit, &mut board).unwrap();
    }
    assert!(
        panel.0.writes[0].1 == burst,
        "coalesced draft differs from sequential typing"
    );

    panel.0.fault = Fault::Row(0x10);
    assert!(
        keyboard
            .step(&mut reader, &mut board, &mut panel, digits[0], |_| {
                Some(digits[1])
            })
            .is_err()
    );
    assert_eq!(keyboard.next(None), None);
    panel.0.fault = Fault::None;
    panel.0.writes.clear();
    keyboard
        .step(&mut reader, &mut board, &mut panel, digits[2], |device| {
            assert!(device.is_some());
            None
        })
        .unwrap();
    panel.0.check_planes(false);
    // Showing a password never enables partial refresh. A burst is still
    // accepted during the long full refresh. Hide is a hard input boundary.
    let reveal = tap(240, 92);
    for action in [cancel, tap(190, 318), reveal] {
        keyboard
            .step(&mut reader, &mut board, &mut panel, action, |_| {
                panic!("input boundary")
            })
            .unwrap();
    }
    panel.0.writes.clear();
    let mut burst = [digits[1], reveal, digits[2]].into_iter();
    let step = keyboard
        .step(&mut reader, &mut board, &mut panel, digits[0], |_| {
            burst.next()
        })
        .unwrap();
    assert!(step.edit);
    panel.0.check_planes(false);
    assert_eq!(keyboard.next(None), Some(digits[1]));
    keyboard
        .step(&mut reader, &mut board, &mut panel, digits[1], |_| None)
        .unwrap();
    assert_eq!(keyboard.next(None), Some(reveal));
    keyboard
        .step(&mut reader, &mut board, &mut panel, reveal, |_| {
            panic!("hide")
        })
        .unwrap();
    assert_eq!(keyboard.next(None), None);
    assert_eq!(reader.app().session().displayed(), Some(position));
    assert_eq!(reader.app().session().tools().totals().turns, turns);
}

#[cfg(feature = "x4-daily")]
#[test]
fn changing_refresh_never_enables_an_unprobed_panel_or_reuses_old_history() {
    let mut panel = open();
    let page = frame();
    panel.set_refresh(12);
    assert!(!panel.1.enabled());
    panel.enable_differential();
    for cadence in [12, 1, 6] {
        panel.set_refresh(cadence);
        for turn in 0..=cadence {
            panel.0.writes.clear();
            panel.present_turn(&page).unwrap();
            panel.0.check_planes(turn % cadence != 0);
        }
    }
}

#[test]
fn only_begun_refreshes_can_stage_and_failed_sync_forces_a_full_seed() {
    for (fault, staged) in [
        (Fault::Command(0x12), false),
        (Fault::MissingPulse, false),
        (Fault::Row(0x13), false),
        (Fault::Stuck, true),
        (Fault::Row(0x10), true),
        (Fault::Command(0x02), true),
        (Fault::None, true),
    ] {
        let mut panel = open();
        let page = frame();
        panel.enable_differential();
        panel.present(&page).unwrap();
        panel.0.writes.clear();
        panel.0.fault = fault;
        let mut calls = 0;
        let result = panel.reader_turn(&page, &mut || calls += 1);
        assert_eq!(result.is_ok(), fault == Fault::None);
        assert_eq!(calls, usize::from(staged));
        assert_eq!(panel.partial_turn(), result.is_ok());
        if result.is_ok() {
            panel.0.check_planes(true);
        }
    }
}

#[test]
fn one_hundred_turns_keep_the_same_planes_cadence_and_voltage() {
    let mut page = frame();
    let mut panel = open();
    panel.enable_differential();
    panel.present(&page).unwrap();
    for turn in 1..=100 {
        panel.0.writes.clear();
        for (i, row) in page.rows_mut().enumerate() {
            row.fill(if (i + turn) % 19 < turn % 17 { 0 } else { 0xff });
        }
        panel.reader_turn(&page, &mut || {}).unwrap();
        let partial = turn % 6 != 0;
        let bench = cfg!(feature = "x4-bench-lut") && partial;
        panel.0.check_planes(partial);
        let writes = &panel.0.writes;
        let setting = writes.iter().find(|w| w.0 == 0).unwrap();
        assert_eq!(setting.1, [if bench { 0x3f } else { 0x1f }, 0x48]);
        assert!(writes.iter().any(|w| w.0 == 0x82 && w.1 == [0x14]));
        let tables: Vec<_> = writes
            .iter()
            .filter(|w| (0x20..=0x24).contains(&w.0))
            .collect();
        if bench {
            assert_eq!(tables.len(), 5);
            for (i, (command, data)) in tables.iter().enumerate() {
                assert_eq!(*command, 0x20 + i as u8);
                assert_eq!(data.len(), 42);
                assert!(data[12..].iter().all(|b| *b == 0));
            }
            assert_eq!(tables[4].1[..6], [0, 10, 0, 0, 0, 1]);
        } else {
            assert!(tables.is_empty());
        }
    }
    panel.0.writes.clear();
    panel.present_key(&page, true, &mut || {}).unwrap();
    assert!(!panel.0.writes.iter().any(|w| (0x20..=0x24).contains(&w.0)));
}

#[cfg(feature = "x4-bench-lut")]
#[test]
fn interrupted_table_load_never_triggers_the_panel_and_requires_a_full_seed() {
    let page = frame();
    for cmd in 0x20..=0x24 {
        let mut panel = open();
        panel.enable_differential();
        panel.present(&page).unwrap();
        panel.0.writes.clear();
        panel.0.fault = Fault::Command(cmd);
        assert!(
            panel
                .reader_turn(&page, &mut || panic!("untriggered"))
                .is_err()
        );
        assert!(!panel.0.commands().contains(&0x04));
        assert!(!panel.0.commands().contains(&0x12));
        assert!(!panel.partial_turn());
        panel.0.fault = Fault::None;
        panel.0.writes.clear();
        panel.reader_turn(&page, &mut || {}).unwrap();
        panel.0.check_planes(false);
    }
}
