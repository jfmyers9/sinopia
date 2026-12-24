//! Daily profile policy. The caller supplies monotonic milliseconds and the
//! raw active-low Power level. Only the board loop performs either action.

const DEBOUNCE_MS: u64 = 30;
const HOLD_MS: u64 = 800;
const IDLE_MS: u64 = 15 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Settings,
    Sleep,
}

enum Power {
    // A button held through boot or a clock discontinuity is not a press.
    Unarmed,
    Released,
    Pressed(u64),
}

pub(super) struct Idle {
    last_ms: u64,
    activity_ms: u64,
    edge_ms: u64,
    high: Option<bool>,
    power: Power,
    sleep_sent: bool,
}

impl Idle {
    pub(super) fn new(now_ms: u64) -> Self {
        Self {
            last_ms: now_ms,
            activity_ms: now_ms,
            edge_ms: now_ms,
            high: None,
            power: Power::Unarmed,
            sleep_sent: false,
        }
    }

    /// Call on user interaction, including settings changes, or on return
    /// from a cancelled sleep. Background polling should not extend the timer.
    pub(super) fn activity(&mut self, now_ms: u64) {
        if now_ms >= self.last_ms {
            self.last_ms = now_ms;
            self.activity_ms = now_ms;
            self.sleep_sent = false;
        }
    }

    /// A short press opens settings. Both manual and automatic sleep require
    /// a stable release so that the active-low wake source is inactive.
    pub(super) fn sample(&mut self, now_ms: u64, power_high: bool) -> Option<Action> {
        if now_ms < self.last_ms {
            self.power = Power::Unarmed;
            self.high = None;
            return None;
        }
        self.last_ms = now_ms;
        if self.high != Some(power_high) {
            if self.high == Some(false) && matches!(self.power, Power::Unarmed) {
                // Give a boot hold a full inactivity interval after release.
                self.activity_ms = now_ms;
            }
            self.high = Some(power_high);
            self.edge_ms = now_ms;
        }
        if now_ms - self.edge_ms < DEBOUNCE_MS {
            return None;
        }
        if !power_high {
            if matches!(self.power, Power::Released) {
                self.power = Power::Pressed(self.edge_ms);
            }
            return None;
        }

        // Measure edge to edge. A late poll confirming the release must
        // never turn a 799 ms press into a long one.
        let previous = core::mem::replace(&mut self.power, Power::Released);
        if let Power::Pressed(start) = previous {
            self.activity(now_ms);
            if self.edge_ms - start < HOLD_MS {
                return Some(Action::Settings);
            }
        } else if self.sleep_sent || now_ms - self.activity_ms < IDLE_MS {
            return None;
        }
        self.sleep_sent = true;
        Some(Action::Sleep)
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Idle};

    fn quiet(idle: &mut Idle, high: bool, times: &[u64]) {
        for &ms in times {
            assert_eq!(idle.sample(ms, high), None, "at {ms} ms");
        }
    }

    fn armed() -> Idle {
        let mut idle = Idle::new(0);
        quiet(&mut idle, true, &[0, 30]);
        idle
    }

    #[test]
    fn a_boot_hold_needs_a_clean_release_then_a_new_press() {
        let mut idle = Idle::new(10);
        quiet(&mut idle, false, &[10, 40, 810, 900_010]);
        quiet(&mut idle, true, &[900_020, 900_049]);
        quiet(&mut idle, false, &[900_050, 900_100]);
        quiet(&mut idle, true, &[900_120, 900_150, 900_200]);
        quiet(&mut idle, false, &[900_300, 900_330]);
        quiet(&mut idle, true, &[900_350, 900_379]);
        assert_eq!(idle.sample(900_380, true), Some(Action::Settings));
        quiet(&mut idle, true, &[900_380, 900_400]);
    }

    #[test]
    fn debounce_both_edges_and_measure_hold_to_release_not_confirmation() {
        for (duration, action) in [(799, Action::Settings), (800, Action::Sleep)] {
            let mut idle = armed();
            quiet(&mut idle, false, &[50, 79]);
            quiet(&mut idle, true, &[80, 110]); // too short to register
            quiet(&mut idle, false, &[200, 230]);
            quiet(&mut idle, true, &[300, 329]); // release bounce
            quiet(&mut idle, false, &[330, 380]);
            let release = 200 + duration;
            quiet(&mut idle, true, &[release, release + 29]);
            assert_eq!(idle.sample(release + 100, true), Some(action));
            quiet(&mut idle, true, &[release + 110, release + 800]);
        }
    }

    #[test]
    fn inactivity_fires_once_until_activity_and_never_while_held() {
        let mut idle = armed();
        idle.activity(500);
        idle.activity(100); // stale input
        quiet(&mut idle, true, &[900_000, 900_499]);
        assert_eq!(idle.sample(900_500, true), Some(Action::Sleep));
        quiet(&mut idle, true, &[900_500, 900_490, 900_510, 1_900_000]);
        idle.activity(2_000_000);
        quiet(&mut idle, true, &[2_899_999]);
        assert_eq!(idle.sample(2_900_000, true), Some(Action::Sleep));
        idle.activity(3_000_000);
        quiet(
            &mut idle,
            false,
            &[3_900_000, 3_900_030, 3_900_800, 5_000_000],
        );
        quiet(&mut idle, true, &[5_000_010, 5_000_039]);
        assert_eq!(idle.sample(5_000_040, true), Some(Action::Sleep));
        quiet(&mut idle, true, &[5_000_050, 6_000_000]);
    }

    #[test]
    fn short_press_over_the_deadline_renews_the_full_timeout() {
        let mut idle = armed();
        quiet(&mut idle, false, &[899_980, 900_010]);
        quiet(&mut idle, true, &[900_020]);
        assert_eq!(idle.sample(900_050, true), Some(Action::Settings));
        quiet(&mut idle, true, &[1_800_049]);
        assert_eq!(idle.sample(1_800_050, true), Some(Action::Sleep));
    }

    #[test]
    fn clock_reversal_discards_partial_gestures_without_overflow() {
        let mut idle = armed();
        quiet(&mut idle, false, &[100, 130]);
        quiet(&mut idle, true, &[900, 80, 930, 960]);
        quiet(&mut idle, false, &[1_000, 1_030]);
        quiet(&mut idle, true, &[1_050]);
        assert_eq!(idle.sample(1_080, true), Some(Action::Settings));
        let mut late = Idle::new(u64::MAX - 100);
        quiet(
            &mut late,
            true,
            &[u64::MAX - 100, u64::MAX - 70, u64::MAX, 0],
        );
    }

    #[cfg(feature = "x4-daily")]
    #[test]
    fn settings_pause_the_reader_through_return_and_cold_sleep() {
        use sinopia_core::{Display, Frame, Input, PixelFormat};
        use sinopia_esp32::{
            checksum,
            waveshare::Button,
            x4::{App, Event, SHELF_LABELS},
        };
        use std::{env, fs, io, path::PathBuf, process};

        struct Card(PathBuf);
        impl Drop for Card {
            fn drop(&mut self) {
                fs::remove_dir_all(&self.0).unwrap();
            }
        }

        #[derive(Default)]
        struct Panel(u32);
        impl Display for Panel {
            type Error = io::Error;
            fn present(&mut self, frame: &Frame) -> io::Result<()> {
                self.0 = checksum(frame);
                Ok(())
            }
        }

        let root = env::temp_dir().join(format!("sinopia-daily-idle-{}", process::id()));
        fs::create_dir(&root).unwrap();
        let card = Card(root);
        let book = include_bytes!("../../../../../examples/the-tide-clock.epub");
        fs::write(card.0.join("clock.epub"), book).unwrap();
        let open = || {
            let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
            App::open(&card.0, frame).unwrap()
        };
        let mut panel = Panel::default();
        let mut app = open();
        app.start(&mut panel).unwrap();
        let next = Event::Button(Button::Page(Input::Next));
        app.step(&mut panel, Event::Button(Button::Middle), &SHELF_LABELS)
            .unwrap();
        app.step(&mut panel, next, &SHELF_LABELS).unwrap();
        let page = panel.0;
        let anchor = app.session().displayed().unwrap();
        let mut idle = armed();
        for (start, return_to_book) in [(100, true), (60_000, false)] {
            quiet(&mut idle, false, &[start, start + 30]);
            quiet(&mut idle, true, &[start + 100]);
            assert_eq!(idle.sample(start + 130, true), Some(Action::Settings));
            // Settings takes over the display. The App retains its page.
            app.step(&mut panel, Event::Sleep, &SHELF_LABELS).unwrap();
            let paused = app.session().tools().totals();
            assert_eq!((paused.sessions, paused.turns), (1, 1));
            panel.0 = 0;
            idle.activity(start + 1_000);
            app.step(&mut panel, next, &SHELF_LABELS).unwrap();
            assert_eq!(panel.0, 0);
            if return_to_book {
                app.step(&mut panel, Event::Wake, &SHELF_LABELS).unwrap();
                assert_eq!(panel.0, page);
                assert_eq!(app.session().tools().totals(), paused);
            }
        }
        // Timeout with settings still visible. Close without waking the
        // reader, then restore the acknowledged page on a fresh App.
        let saved = app.session().tools().totals();
        assert_eq!(idle.sample(961_000, true), Some(Action::Sleep));
        assert!(app.sleeping());
        drop(app);
        let mut resumed = open();
        resumed.start(&mut panel).unwrap();
        assert_eq!(panel.0, page);
        assert_eq!(resumed.session().displayed(), Some(anchor));
        assert_eq!(resumed.session().tools().totals(), saved);
        resumed.step(&mut panel, next, &SHELF_LABELS).unwrap();
        let totals = resumed.session().tools().totals();
        assert_eq!((totals.sessions, totals.turns), (2, 2));
    }
}
