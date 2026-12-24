//! Drive the daily menu and one-use form on a disposable card. Only the
//! reviewer is scripted, so the reader owns suspension and the wake repaint.
#![cfg(feature = "sdcard")]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use sinopia_core::{Display, Frame, Input, ReadingPosition, touch::Gesture::Tap};
use sinopia_esp32::{
    checksum,
    waveshare::Button::{Middle, Page},
    x4::{
        Event::{Button, Poll, Touch},
        connect::Form,
        daily::{Check, Host, Input as Action, Outcome, Reader, Reviewer},
    },
};
use sinopia_storage::record;
use std::{fs, io, path::Path, thread, time::Duration};

const SELECT: Action = Action::Reader(Button(Middle));
const NEXT: Action = Action::Reader(Button(Page(Input::Next)));
const PENDING: usize = 16;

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
    polls: usize,
    cancelled: bool,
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
    fn begin(
        &mut self,
        check: Check,
        form: Box<Form>,
        path: &Path,
        position: ReadingPosition,
    ) -> Result<(), Outcome> {
        assert!(check == Check::Progress);
        assert_eq!(form.fields().2, "https://a.test");
        assert!(path.ends_with("Books/clock.epub"));
        assert!(self.pending.replace(position).is_none());
        Ok(())
    }

    fn poll(&mut self) -> Option<Outcome> {
        assert!(self.pending.is_some());
        self.polls += 1;
        if self.polls <= PENDING {
            return None; // Waiting for interactive approval.
        }
        self.pending = None;
        Some(Outcome::Ahead)
    }

    fn cancel(&mut self) {
        assert!(self.pending.take().is_some());
        self.cancelled = true;
    }
}

fn submit(reader: &mut Reader<'_>, panel: &mut Panel, host: &mut Script) {
    let mut press = |input| assert!(!reader.step(panel, input, host).unwrap());
    let tap = |x, y| Action::Reader(Touch(Tap(x, y)));
    press(tap(360, 720)); // BookOrbit
    let rows = ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm.-_"];
    for text in ["1", "11111111", "a.test", "a", "1", "202612241530"] {
        press(SELECT); // Done advances focus to the next field.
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
    press(tap(366, 704)); // Check
}

#[derive(Clone, Copy, PartialEq)]
enum Exit {
    Cancel,
    Result,
    Sleep,
}

#[test]
fn pending_approval_and_review_never_advance_the_local_book_or_clock() {
    for exit in [Exit::Cancel, Exit::Result, Exit::Sleep] {
        let card = card::Card::new();
        fs::create_dir(card.0.join("Books")).unwrap();
        fs::write(card.0.join("Books/clock.epub"), card::EPUB).unwrap();
        let mut panel = Panel::default();
        let mut host = Script::default();
        let mut reader = Reader::open(&card.0, &mut host).unwrap();
        reader.start(&mut panel).unwrap();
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

        assert!(!reader.step(&mut panel, SELECT, &mut host).unwrap());
        let paused = reader.app().session().tools().totals();
        assert_eq!((paused.sessions, paused.turns), (1, 1));
        assert_eq!(paused.active_ms, paused.undated_ms);
        assert_eq!(paused.today_ms, None);
        let published = fs::read(&history).unwrap();
        let backup = fs::read(history.with_extension("bak")).ok();
        submit(&mut reader, &mut panel, &mut host);
        assert_eq!(host.pending, Some(anchor));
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
        if exit == Exit::Result {
            assert!(
                !reader
                    .step(&mut panel, Action::Reader(Poll), &mut host)
                    .unwrap()
            );
            assert!(!reader.loading() && reader.app().sleeping());
        }
        if exit == Exit::Sleep {
            assert!(reader.step(&mut panel, Action::Sleep, &mut host).unwrap());
            assert!(host.pending.is_none());
            drop(reader);
            reader = Reader::open(&card.0, &mut host).unwrap();
            reader.start(&mut panel).unwrap();
        } else {
            assert!(!reader.step(&mut panel, SELECT, &mut host).unwrap());
        }
        assert_eq!(host.cancelled, exit != Exit::Result);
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

        assert!(!reader.step(&mut panel, NEXT, &mut host).unwrap());
        let session = reader.app().session();
        let next = session.displayed().unwrap();
        assert_ne!(next, anchor);
        assert_eq!(fs::read_to_string(&progress).unwrap(), record::encode(next));
        let after = session.tools().totals();
        assert_eq!(after.turns, 2);
        assert_eq!(after.sessions, 1 + u64::from(exit == Exit::Sleep));
    }
}
