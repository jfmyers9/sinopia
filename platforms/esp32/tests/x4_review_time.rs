//! Drive the daily menu and one-use form on a disposable card. Only the
//! reviewer is scripted, so the reader owns suspension and the wake repaint.
#![cfg(feature = "sdcard")]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;
#[path = "x4_review_time/transfer.rs"]
mod transfer;

use sinopia_core::{BookId, Display, Frame, Input, ReadingPosition, touch::Gesture::Tap};
use sinopia_esp32::{
    checksum,
    waveshare::Button::{HoldMiddle, Middle, Page},
    x4::{
        Event::{Button, Poll, Touch},
        connect::Form,
        daily::{Check, Host, Input as Action, Outcome, Reader, Reviewer, Transfer},
    },
};
use sinopia_storage::record;
use std::{
    fs, io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const SELECT: Action = Action::Reader(Button(Middle));
const NEXT: Action = Action::Reader(Button(Page(Input::Next)));
const PENDING: usize = 16;
const NO_BOOK: ReadingPosition = ReadingPosition {
    chapter: None,
    byte_offset: 0,
};

const fn tap(x: u16, y: u16) -> Action {
    Action::Reader(Touch(Tap(x, y)))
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

#[derive(Default)]
struct Script {
    pending: Option<ReadingPosition>,
    wifi_root: Option<PathBuf>,
    wifi_form: Option<Box<Form>>,
    outcome: Option<Outcome>,
    polls: usize,
    checks: usize,
    confirmations: usize,
    cancelled: bool,
    review: Option<transfer::Review>,
}

impl Host for Script {
    fn reviewer(&mut self) -> Option<&mut dyn Reviewer> {
        Some(self)
    }

    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }

    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}

impl Reviewer for Script {
    fn profile_device(&self) -> Option<[u8; 6]> {
        self.wifi_root.as_ref().map(|_| [2, 4, 6, 8, 10, 12])
    }

    fn take_form(&mut self) -> Option<Box<Form>> {
        self.wifi_form.take()
    }

    fn begin(
        &mut self,
        check: Check,
        form: Box<Form>,
        path: &Path,
        position: ReadingPosition,
    ) -> Result<(), Outcome> {
        assert_eq!(check == Check::Wifi, self.outcome == Some(Outcome::WifiOk));
        if check == Check::Wifi {
            assert_eq!(Some(path), self.wifi_root.as_deref());
            assert_eq!(position, NO_BOOK);
            assert!(form.fields() == ("1", "11111111", "", "", ""));
            assert!(!form.uses_tailnet());
            self.wifi_form = Some(form);
        } else {
            assert_eq!(form.fields().2, "https://a.test");
            assert!(path.ends_with("Books/clock.epub"));
        }
        assert!(self.pending.replace(position).is_none());
        self.checks += 1;
        self.polls = 0;
        self.cancelled = false;
        Ok(())
    }

    fn poll(&mut self) -> Option<Outcome> {
        assert!(self.pending.is_some());
        self.polls += 1;
        let delay = match self.outcome {
            Some(Outcome::Published | Outcome::Unverified) => transfer::SEND_POLLS,
            _ => PENDING,
        };
        if self.polls <= delay {
            return None;
        }
        self.pending = None;
        self.outcome
    }

    fn upload(&self) -> Option<Transfer> {
        (self.review.is_some() && self.polls > PENDING).then_some(Transfer::SetNow)
    }

    fn confirm(
        &mut self,
        action: Transfer,
        path: &Path,
        book: BookId,
        position: ReadingPosition,
    ) -> Result<(), Outcome> {
        assert_eq!(self.upload(), Some(Transfer::SetNow));
        let review = self.review.take().unwrap();
        assert_eq!((book, position), (review.book, review.local));
        assert!(path.ends_with("Books/clock.epub"));
        assert_eq!(action, review.action);
        self.confirmations += 1;
        self.pending = Some(position);
        self.polls = 0;
        self.outcome = Some(review.completion);
        Ok(())
    }

    fn take_login(&mut self) -> Option<Vec<u8>> {
        // Display-only fixture. Clock failure precedes any approval.
        (self.polls == 2 && matches!(self.outcome, None | Some(Outcome::Ahead | Outcome::Behind)))
            .then(|| b"https://login.tailscale.com/a/synthetic-test".to_vec())
    }

    fn cancel(&mut self) {
        let held = self.review.take();
        assert!(self.pending.take().is_some() || held.is_some());
        self.cancelled = true;
    }
}

fn fill_form(reader: &mut Reader<'_>, panel: &mut Panel, host: &mut Script) {
    let wifi = host.wifi_root.is_some();
    let mut press = |input| assert!(!reader.step(panel, input, host).unwrap());
    let fields: &[&str] = if wifi {
        press(tap(352, 660)); // Settings
        press(tap(240, 317)); // Wi-Fi
        press(tap(240, 143)); // Add network
        &["1", "11111111"]
    } else {
        press(tap(360, 720)); // KOReader Sync
        &["1", "11111111", "a.test", "a", "1"]
    };
    let rows = ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm.-_"];
    for (index, text) in fields.iter().enumerate() {
        press(tap(190, 138 + index as u16 * 90));
        for c in text.chars() {
            let (row, col) = rows
                .iter()
                .enumerate()
                .find_map(|(r, keys)| keys.find(c).map(|k| (r, k)))
                .unwrap();
            press(tap(33 + col as u16 * 46, 326 + row as u16 * 60));
        }
        press(tap(384, 640)); // Done
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Exit {
    Setup,
    Wifi,
    ClockFailure,
    Cancel,
    Result,
    Sleep,
    Send(transfer::SendResult),
}

fn check_visible_time(before: u64, after: u64, resumed: Instant) {
    // Only the visible interval between attempts can earn reading time.
    // Allow one millisecond for the two truncated event timestamps.
    assert!(after >= before);
    assert!(u128::from(after - before) <= resumed.elapsed().as_millis() + 1);
}

fn run(exits: &[Exit]) {
    let card = card::Card::new();
    fs::create_dir(card.0.join("Books")).unwrap();
    fs::write(card.0.join("Books/clock.epub"), card::EPUB).unwrap();
    let mut panel = Panel::default();
    let mut host = Script {
        wifi_root: exits.contains(&Exit::Wifi).then(|| card.0.clone()),
        ..Script::default()
    };
    let mut reader = Reader::open(&card.0, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    let mut resumed = Instant::now();
    for input in [SELECT, SELECT, NEXT] {
        assert!(!reader.step(&mut panel, input, &mut host).unwrap());
    }
    assert!(reader.reading());
    let session = reader.app().session();
    let anchor = session.displayed().unwrap();
    let page = panel.0;
    let id = session.reader().book_id();
    let progress = card.0.join(format!("Sinopia/{id}.position"));
    let history = card.0.join(format!("Sinopia/statistics/{id}.txt"));
    let saved = record::encode(anchor);
    assert_eq!(fs::read_to_string(&progress).unwrap(), saved);
    let prior_position = fs::read(progress.with_extension("bak")).ok();

    let mut credited = reader.app().session().tools().totals().active_ms;
    for &exit in exits {
        let checks = host.checks;
        let confirmations = host.confirmations;
        let menu = if exit == Exit::Wifi {
            Action::Home
        } else {
            SELECT
        };
        assert!(!reader.step(&mut panel, menu, &mut host).unwrap());
        let paused = reader.app().session().tools().totals();
        check_visible_time(credited, paused.active_ms, resumed);
        assert_eq!((paused.sessions, paused.turns), (1, 1));
        assert_eq!(paused.active_ms, paused.undated_ms);
        assert_eq!(paused.today_ms, None);
        let published = fs::read(&history).unwrap();
        let backup = fs::read(history.with_extension("bak")).ok();
        fill_form(&mut reader, &mut panel, &mut host);
        assert!(host.pending.is_none());
        assert_eq!(reader.app().session().tools().totals(), paused);
        if exit != Exit::Setup {
            host.outcome = match exit {
                Exit::Wifi => Some(Outcome::WifiOk),
                Exit::ClockFailure => Some(Outcome::Clock),
                Exit::Result => Some(Outcome::Ahead),
                Exit::Send(_) => Some(Outcome::Behind),
                _ => None,
            };
            let submit = if exit == Exit::Wifi {
                tap(184, 710)
            } else {
                tap(364, 708)
            };
            assert!(!reader.step(&mut panel, submit, &mut host).unwrap());
            assert_eq!(
                host.pending,
                Some(if exit == Exit::Wifi { NO_BOOK } else { anchor })
            );
            if let Exit::Send(attempt) = exit {
                host.review = Some(attempt.review(id, anchor));
            }
            let checking = panel.0;
            // Exercise a nonzero monotonic interval without a latency threshold.
            thread::sleep(Duration::from_millis(3));
            for _ in 0..PENDING {
                assert!(reader.loading() && reader.app().sleeping());
                assert!(!reader.is_page_turn(NEXT));
                for input in [NEXT, Action::Reader(Poll)] {
                    assert!(!reader.step(&mut panel, input, &mut host).unwrap());
                }
                assert_eq!(reader.app().session().tools().totals(), paused);
            }
            assert_eq!(host.polls, PENDING);
            assert_eq!(
                panel.0 != checking,
                matches!(
                    exit,
                    Exit::Cancel | Exit::Sleep | Exit::Result | Exit::Send(_)
                )
            );
            if host.outcome.is_some() {
                assert!(
                    !reader
                        .step(&mut panel, Action::Reader(Poll), &mut host)
                        .unwrap()
                );
                assert!(!reader.loading() && reader.app().sleeping());
            }
            if let Exit::Send(attempt) = exit {
                attempt.confirm(&mut reader, &mut panel, &mut host);
                assert_eq!(reader.app().session().tools().totals(), paused);
            }
        }
        resumed = Instant::now();
        credited = paused.active_ms;
        if exit == Exit::Sleep {
            assert!(reader.step(&mut panel, Action::Sleep, &mut host).unwrap());
            assert!(host.pending.is_none());
            drop(reader);
            reader = Reader::open(&card.0, &mut host).unwrap();
            reader.start(&mut panel).unwrap();
        } else if exit == Exit::Wifi {
            assert!(host.wifi_form.is_none());
            assert!(!card.0.join("Sinopia/x4wifi.txt").exists());
            for input in [Action::Home, tap(240, 528)] {
                assert!(!reader.step(&mut panel, input, &mut host).unwrap());
            }
        } else {
            let dismiss = if exit == Exit::Setup {
                Action::Reader(Button(HoldMiddle))
            } else {
                tap(240, 448)
            };
            assert!(!reader.step(&mut panel, dismiss, &mut host).unwrap());
        }
        assert_eq!(host.checks, checks + usize::from(exit != Exit::Setup));
        assert_eq!(
            host.confirmations,
            confirmations + usize::from(matches!(exit, Exit::Send(_)))
        );
        assert_eq!(
            host.cancelled,
            matches!(
                exit,
                Exit::Cancel | Exit::Sleep | Exit::Send(transfer::SendResult::Cancel)
            )
        );
        assert!(host.pending.is_none());
        assert!(reader.reading() && !reader.loading());
        let session = reader.app().session();
        assert_eq!(session.displayed(), Some(anchor));
        assert_eq!(session.screen().anchor(), anchor);
        assert_eq!(panel.0, page);
        assert_eq!(session.tools().totals(), paused);
        assert_eq!(fs::read_to_string(&progress).unwrap(), saved);
        assert_eq!(
            fs::read(progress.with_extension("bak")).ok(),
            prior_position
        );
        assert_eq!(fs::read(&history).unwrap(), published);
        assert_eq!(fs::read(history.with_extension("bak")).ok(), backup);
    }

    assert!(!reader.step(&mut panel, NEXT, &mut host).unwrap());
    let session = reader.app().session();
    let next = session.displayed().unwrap();
    assert_ne!(next, anchor);
    assert_eq!(fs::read_to_string(&progress).unwrap(), record::encode(next));
    let after = session.tools().totals();
    assert_eq!(after.turns, 2);
    assert_eq!(after.sessions, 1 + u64::from(exits.contains(&Exit::Sleep)));
    check_visible_time(credited, after.active_ms, resumed);
    if matches!(exits.last(), Some(Exit::Send(_))) {
        transfer::restart(&card, reader, &mut panel, &mut host);
    }
}

#[test]
fn cancelling_setup_preserves_the_passage_without_starting_a_check() {
    run(&[Exit::Setup]);
}

#[test]
fn wifi_test_returns_to_the_same_book_without_clock_sync_or_approval() {
    run(&[Exit::Wifi]);
}

#[test]
fn failed_clock_sync_cancelled_approval_and_retry_keep_one_session() {
    run(&[Exit::ClockFailure, Exit::Cancel, Exit::Result]);
}

#[test]
fn sleeping_during_approval_restores_the_saved_passage() {
    run(&[Exit::Sleep]);
}
