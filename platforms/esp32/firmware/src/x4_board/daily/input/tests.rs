use super::*;
use sinopia_core::{Display, Frame, Input as Turn};
use sinopia_esp32::x4::daily::Reader;
use sinopia_esp32::{waveshare::Button, x4::Event};
use std::{fs, io};

const UP: Levels = (true, true, true);
const NEXT: Levels = (true, false, true);
const PREV: Levels = (false, true, true);
const POWER: Levels = (true, true, false);
const BOTH: Levels = (false, false, true);

fn key(button: Button) -> Input {
    Input::Reader(Event::Button(button))
}

// Each pair starts with a 100 ms Next press. Previous lands entirely
// during, crosses the end of, or starts 10 ms after the 2.08 s step.
fn trace(now: u64) -> Levels {
    let offset = now % 5000;
    let second = [1100, 2260, 2320][(now / 5000 % 3) as usize];
    if (100..200).contains(&offset) {
        NEXT
    } else if (second..second + 100).contains(&offset) {
        PREV
    } else {
        UP
    }
}

const RUN_MS: u64 = 25 * 5000;
const STEP_MS: u64 = 2080;

#[test]
fn foreground_only_and_rearming_after_every_draw_loses_every_second_press() {
    let mut keys = PageKeys::default();
    let mut busy_until = 0;
    let mut count = 0;
    for now in (0..RUN_MS).step_by(10) {
        if now >= busy_until {
            let (left, right, _) = trace(now);
            if keys.sample(left, right).is_some() {
                count += 1;
                busy_until = now + STEP_MS;
                keys = PageKeys::default();
            }
        }
    }
    assert_eq!(count, 25);
}

#[test]
fn fifty_presses_across_busy_intervals_turn_fifty_times() {
    struct Card(std::path::PathBuf);
    impl Drop for Card {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    struct Panel(usize);
    impl Display for Panel {
        type Error = io::Error;
        fn present(&mut self, _: &Frame) -> io::Result<()> {
            self.0 += 1;
            Ok(())
        }
    }
    let path = std::env::temp_dir().join(format!("sinopia-key-replay-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let card = Card(path);
    fs::create_dir(card.0.join("Sinopia")).unwrap();
    fs::write(card.0.join("Sinopia/last.id"), "9ad7e5a436520384").unwrap();
    fs::write(
        card.0.join("clock.epub"),
        include_bytes!("../../../../../../../examples/the-tide-clock.epub"),
    )
    .unwrap();
    let mut board = super::super::Board::open();
    let mut reader = Reader::open(&card.0, &mut board).unwrap();
    let mut panel = Panel(0);
    reader.start(&mut panel).unwrap();
    assert!(reader.reading());
    let initial = reader.app().session().displayed().unwrap();
    let mut state = State::new();
    let mut busy_until = 0;
    let mut turns = 0;
    for now in (0..RUN_MS).step_by(10) {
        state.sample(now, trace(now));
        if now < busy_until {
            continue;
        }
        if now == busy_until && now > 0 {
            state.after_refresh(now, reader.reading());
        }
        if let (Some(action), true) = state.take(now) {
            let next = turns % 2 == 0;
            assert_eq!(
                action,
                key(Button::Page(if next { Turn::Next } else { Turn::Previous }))
            );
            assert!(reader.is_page_turn(action));
            assert!(!reader.step(&mut panel, action, &mut board).unwrap());
            assert_eq!(reader.app().session().displayed() == Some(initial), !next);
            turns += 1;
            busy_until = now + STEP_MS;
        }
    }
    assert_eq!(turns, 50);
    assert_eq!(panel.0, 51);
    assert_eq!(reader.app().session().tools().totals().turns, 50);
}

#[derive(Default)]
struct Clock(u64);

impl Clock {
    fn feed(&mut self, state: &mut State, samples: u64, levels: Levels) {
        for _ in 0..samples {
            self.0 += Buttons::POLL_MS;
            state.sample(self.0, levels);
        }
    }
}

#[test]
fn same_direction_repeats_at_half_second_cadence_without_duplicates() {
    // A 420 ms redraw ends after the following press has begun.
    for (levels, direction) in [(NEXT, Turn::Next), (PREV, Turn::Previous)] {
        let mut state = State::new();
        let mut busy_until = 0;
        let mut turns = 0;
        for now in (0..26_000).step_by(10) {
            let down = now < 25_000 && (100..200).contains(&(now % 500));
            state.sample(now, if down { levels } else { UP });
            if now < busy_until {
                continue;
            }
            if now == busy_until && now > 0 {
                state.after_refresh(now, true);
            }
            if let Some(action) = state.take(now).0 {
                assert_eq!(action, key(Button::Page(direction)));
                turns += 1;
                busy_until = now + 420;
            }
        }
        assert_eq!(turns, 50);
    }
}

#[test]
fn debounce_hold_chord_and_power_cancel_do_not_replay() {
    let mut s = State::new();
    let mut t = Clock::default();
    t.feed(&mut s, 120, NEXT);
    t.feed(&mut s, 4, UP);
    t.feed(&mut s, 3, NEXT);
    t.feed(&mut s, 4, UP);
    assert_eq!(s.take(t.0), (None, false));
    for (levels, button) in [
        (NEXT, Button::Middle),
        (PREV, Button::HoldMiddle),
        (BOTH, Button::Tools),
    ] {
        t.feed(&mut s, 45, levels);
        s.after_refresh(t.0, true);
        t.feed(&mut s, 45, levels);
        t.feed(&mut s, 4, UP);
        assert_eq!(s.take(t.0), (Some(key(button)), true));
        assert_eq!(s.take(t.0), (None, false));
    }
    for samples in [10, 90] {
        t.feed(&mut s, 7, NEXT);
        t.feed(&mut s, 4, UP);
        t.feed(&mut s, samples, POWER);
        t.feed(&mut s, 4, UP);
        assert_eq!(s.take(t.0), (Some(Input::Sleep), true));
        assert_eq!(s.take(t.0), (None, false));
    }
}

#[test]
fn bound_lookahead_and_cancel_on_changed_controls_or_stall() {
    let mut s = State::new();
    let mut t = Clock::default();
    t.feed(&mut s, 4, UP);
    for levels in [NEXT, PREV, PREV] {
        t.feed(&mut s, 8, levels);
        t.feed(&mut s, 4, UP);
    }
    s.after_refresh(t.0, true);
    assert_eq!(s.take(t.0).0, Some(key(Button::Page(Turn::Next))));
    assert_eq!(s.take(t.0).0, None);
    t.feed(&mut s, 8, PREV);
    t.feed(&mut s, 4, UP);
    t.feed(&mut s, 8, NEXT);
    s.after_refresh(t.0, false);
    t.feed(&mut s, 4, UP);
    assert_eq!(s.take(t.0).0, None);
    t.feed(&mut s, 8, NEXT);
    t.feed(&mut s, 4, UP);
    s.after_refresh(t.0, false);
    t.feed(&mut s, 8, PREV);
    t.feed(&mut s, 4, UP);
    assert_eq!(s.take(t.0).0, Some(key(Button::Page(Turn::Previous))));
    t.feed(&mut s, 8, PREV);
    t.feed(&mut s, 4, UP);
    t.feed(&mut s, 310, UP);
    assert_eq!(s.take(t.0).0, None);
}

#[test]
fn worker_samples_during_a_blocked_reader_and_joins_before_return() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let poller = Poller::start(|| match COUNT.fetch_add(1, Ordering::Relaxed) {
        4..=13 => NEXT,
        _ => UP,
    });
    assert!(poller.worker.is_some());
    poller.set_sleep(5);
    let deadline = Instant::now() + Duration::from_secs(3);
    while COUNT.load(Ordering::Relaxed) < 20 {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    poller.after_refresh(true);
    assert_eq!(
        poller.take(|| panic!("double polling")).0,
        Some(key(Button::Page(Turn::Next)))
    );
    poller.activity();
    assert_eq!(poller.take(|| panic!("double polling")).0, None);
    drop(poller);
}

#[test]
fn foreground_fallback_stays_armed_for_immediate_repeat() {
    let poller = Poller {
        state: Arc::new(Mutex::new(State::new())),
        worker: None,
        start: Instant::now(),
    };
    for _ in 0..4 {
        assert_eq!(poller.take(|| UP), (None, false));
    }
    for _ in 0..2 {
        for _ in 0..8 {
            assert_eq!(poller.take(|| NEXT), (None, true));
        }
        for _ in 0..3 {
            assert_eq!(poller.take(|| UP).0, None);
        }
        assert_eq!(
            poller.take(|| UP),
            (Some(key(Button::Page(Turn::Next))), true)
        );
        poller.after_refresh(true);
    }
}

#[test]
fn capacitive_home_is_distinct_from_held_previous() {
    use sinopia_esp32::x4::input::Contact;
    let mut pad = Contact::default();
    assert_eq!(pad.report(&[0x90], 0), None);
    assert_eq!(pad.report(&[0x90], 50), None);
    let home = pad.report(&[0x80], 100).map(Input::from_touch);
    assert_eq!(home, Some(Input::Home));
    assert_ne!(home, Some(key(Button::HoldMiddle)));
    assert_eq!(pad.report(&[0x80], 150), None);
}

#[test]
fn home_hold_is_one_shortcut_without_a_followup_tap_or_light_toggle() {
    use sinopia_esp32::x4::input::Contact;
    let mut pad = Contact::default();
    let mut home = HomeTap::default();
    let start = Instant::now();
    let mut report = |ms, status| {
        let event = pad.report(&[status], ms).map(Input::from_touch);
        home.sample(start + Duration::from_millis(ms), event)
    };
    for (ms, status) in [(0, 0x90), (400, 0), (800, 0x90), (1500, 0x90)] {
        assert_eq!(report(ms, status), None);
    }
    assert_eq!(report(1600, 0x80), Some(Input::Reader(Event::HoldHome)));
    assert_eq!(report(1610, 0x80), None);
    assert_eq!(report(2010, 0), None);
}

#[test]
fn two_clean_home_taps_toggle_the_frontlight_without_navigating_home() {
    use sinopia_esp32::x4::input::Contact;
    let mut pad = Contact::default();
    let mut home = HomeTap::default();
    let start = Instant::now();
    let mut report = |ms, status| {
        let event = pad.report(&[status], ms).map(Input::from_touch);
        home.sample(start + Duration::from_millis(ms), event)
    };
    for (ms, status) in [(0, 0x90), (60, 0x80), (70, 0x80), (250, 0x90)] {
        assert_eq!(report(ms, status), None);
    }
    assert_eq!(report(300, 0x80), Some(Input::ToggleFrontlight));
    for (ms, status) in [(380, 0x90), (430, 0x80), (650, 0x90)] {
        assert_eq!(report(ms, status), None);
    }
    assert_eq!(report(710, 0x80), Some(Input::ToggleFrontlight));
    assert_eq!(report(800, 0x80), None);

    assert_eq!(report(900, 0x90), None);
    assert_eq!(report(950, 0x80), None);
    assert_eq!(report(1349, 0), None);
    assert_eq!(report(1350, 0), Some(Input::Home));
    assert_eq!(report(1360, 0), None);
}

#[test]
fn other_input_breaks_the_home_pair_and_passes_through() {
    let start = Instant::now();
    for interrupt in [key(Button::HoldMiddle), Input::Sleep] {
        let mut home = HomeTap::default();
        assert_eq!(home.sample(start, Some(Input::Home)), None);
        assert_eq!(
            home.sample(start + Duration::from_millis(50), Some(interrupt)),
            Some(interrupt)
        );
        assert_eq!(home.sample(start + HomeTap::WINDOW, None), None);
    }
}

#[test]
fn indexing_skips_per_batch_waits_and_returns_to_normal_polling_on_cancel() {
    let mut pacer = IndexPacer::default();
    assert!(pacer.should_sleep(false));
    for _ in 0..3 {
        assert!((0..31).all(|_| !pacer.should_sleep(true)));
        assert!(pacer.should_sleep(true));
    }
    assert!(!pacer.should_sleep(true));
    assert!(pacer.should_sleep(false));
    assert!(pacer.should_sleep(false));
    assert!(!pacer.should_sleep(true));
}
