//! Exercise the daily reader on a disposable card with a scripted BookOrbit
//! worker. A pending review really holds an EPUB handle, but has no transport.
#![cfg(feature = "sdcard")]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

#[path = "x4_review_lookup/transfer.rs"]
mod transfer;

use sinopia_core::{
    BookId, Display, Frame, Input, ReadingPosition,
    controls::Command,
    dictionary::DictionaryOverlay,
    touch::Gesture::{Hold, Tap},
};
use sinopia_esp32::{
    checksum,
    waveshare::Button,
    x4::{
        Event, connect,
        daily::{self, Check, Outcome, Reviewer, Transfer},
    },
};
use sinopia_fonts::SERIF;
use sinopia_reader::Limits;
use std::{
    cell::Cell,
    fs::{self, File},
    io,
    path::Path,
};
use transfer::Exit;

const NEXT: Event = Event::Button(Button::Page(Input::Next));
const PREVIOUS: Event = Event::Button(Button::Page(Input::Previous));
const GREEN: Event = Event::Touch(Hold(110, 50));
const DISMISS: Event = tap(240, 448);
const MENU: Event = tap(240, 400);
const DONE: Event = tap(384, 640);
const BACK: Event = Event::Button(Button::HoldMiddle);

const fn field(index: u16) -> Event {
    tap(190, 138 + 90 * index)
}

const fn tap(x: u16, y: u16) -> Event {
    Event::Touch(Tap(x, y))
}

#[derive(Default)]
struct Worker {
    frames_left: Cell<usize>,
    native: bool,
    scanning: bool,
    testing_wifi: bool,
    book: Option<File>,
    requested: Option<ReadingPosition>,
    plan: Option<(BookId, Transfer, Outcome)>,
    held_form: Option<Box<connect::Form>>,
    confirmed: Option<Outcome>,
    polls: usize,
    cancelled: usize,
}

impl Reviewer for Worker {
    fn tailnet(&self) -> bool {
        self.native
    }

    fn discovery(&self) -> bool {
        true
    }

    fn start_scan(&mut self) -> Result<(), Outcome> {
        assert!(!self.scanning && !self.testing_wifi && self.book.is_none());
        self.scanning = true;
        Ok(())
    }

    fn begin(
        &mut self,
        check: Check,
        form: Box<connect::Form>,
        path: &Path,
        position: ReadingPosition,
    ) -> Result<(), Outcome> {
        assert!(!self.scanning && !self.testing_wifi && self.book.is_none());
        let (ssid, wifi, origin, user, password) = form.fields();
        assert!(ssid == "x" && wifi == "11111112");
        if check == Check::Wifi {
            assert!(origin.is_empty() && user.is_empty() && password.is_empty());
            self.testing_wifi = true;
            return Ok(());
        }
        let expected = if self.native {
            "https://buoy"
        } else {
            "https://a.test"
        };
        assert!(origin == expected && user == "a" && password == "2");
        if self.plan.is_some() {
            assert!(self.held_form.replace(form).is_none());
        }
        self.book = Some(File::open(path).unwrap());
        self.requested = Some(position);
        self.polls = 0;
        Ok(())
    }

    fn upload(&self) -> Option<Transfer> {
        // Only an exact, completed comparison offers the Send action.
        (self.held_form.is_some() && self.book.is_none()).then_some(Transfer::Publish)
    }

    fn confirm(
        &mut self,
        action: Transfer,
        path: &Path,
        book: BookId,
        position: ReadingPosition,
    ) -> Result<(), Outcome> {
        assert_eq!(self.upload(), Some(Transfer::Publish));
        let (id, expected, outcome) = self.plan.take().unwrap();
        assert_eq!((book, action), (id, expected));
        assert_eq!(self.requested.take(), Some(position));
        self.held_form = None;
        assert!(path.ends_with("Books/clock.epub"));
        self.book = Some(File::open(path).unwrap());
        self.confirmed = Some(outcome);
        self.polls = 0;
        Ok(())
    }

    fn poll(&mut self) -> Option<Outcome> {
        if std::mem::take(&mut self.testing_wifi) {
            return Some(Outcome::WifiOk);
        }
        assert!(self.book.is_some());
        self.polls += 1;
        // Both jobs retain a real file until the third poll or cancellation.
        if self.polls < 3 {
            return None;
        }
        self.book = None;
        Some(self.confirmed.take().unwrap_or(Outcome::Ahead))
    }

    fn cancel(&mut self) {
        if std::mem::take(&mut self.scanning) {
            return;
        }
        let held = self.held_form.take();
        assert!(self.book.take().is_some() || held.is_some());
        self.requested = None;
        self.plan = None;
        self.confirmed = None;
        self.cancelled += 1;
    }
}

impl daily::Host for Worker {
    // Admit one reader and one Home frame at boot. Subsequent menu visits
    // get one overlay each, shared through editing, scanning and review.
    fn check_frame(&self, pixels: &[u8]) -> io::Result<()> {
        assert_eq!(pixels.len(), 48_000);
        let remaining = self
            .frames_left
            .get()
            .checked_sub(1)
            .ok_or(io::ErrorKind::OutOfMemory)?;
        self.frames_left.set(remaining);
        Ok(())
    }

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

#[derive(Default)]
struct Panel {
    updates: usize,
    last: u32,
}

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!(frame.pixels().len(), 48_000);
        self.updates += 1;
        self.last = checksum(frame);
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Attempt {
    NoFrame,
    CancelEdit,
    Wifi,
    CancelReview,
    Retry,
    Sync { exit: Exit, native: bool },
}

struct Rig<'a> {
    reader: daily::Reader<'a>,
    panel: Panel,
    worker: Worker,
}

impl Rig<'_> {
    fn send(&mut self, event: Event, updates: usize) {
        let before = self.panel.updates;
        let input = daily::Input::Reader(event);
        let sleep = self
            .reader
            .step(&mut self.panel, input, &mut self.worker)
            .unwrap();
        assert!(!sleep);
        assert_eq!(self.panel.updates, before + updates, "{event:?}");
    }

    fn define_green(&mut self) {
        // Admit exactly one temporary selection frame. Define must
        // release it and present the dictionary in the original buffer.
        assert_eq!(self.worker.frames_left.replace(1), 0);
        self.send(GREEN, 1);
        assert!(self.reader.selecting());
        assert_eq!(self.worker.frames_left.get(), 0);
        self.send(tap(75, 120), 1);
    }

    fn type_text(&mut self, text: &str) {
        let rows = ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm.-_"];
        for c in text.chars() {
            let (r, col) = rows
                .iter()
                .enumerate()
                .find_map(|(r, row)| row.find(c).map(|col| (r, col)))
                .unwrap();
            self.send(tap(33 + 46 * col as u16, 326 + 60 * r as u16), 1);
        }
    }

    fn manual_wifi(&mut self) {
        assert_eq!(self.worker.frames_left.replace(1), 0);
        self.send(MENU, 1);
        self.send(tap(240, 595), 1);
        self.send(field(0), 1);
        assert!(self.worker.scanning && self.reader.loading());
        self.send(tap(240, 650), 1); // Manual entry cancels discovery.
        assert!(!self.worker.scanning && !self.reader.loading());
        self.type_text("x");
        self.send(DONE, 1);
        self.send(field(1), 1);
        self.type_text("1111111");
        self.send(DONE, 1); // Too short. Correct the same draft.
        self.type_text("2");
        self.send(DONE, 1);
    }

    fn review(&mut self) {
        self.manual_wifi();
        let host = if self.worker.native { "buoy" } else { "a.test" };
        for (i, value) in [(2, host), (3, "a"), (4, "1")] {
            self.send(field(i), 1);
            self.type_text(value);
            self.send(DONE, 1);
        }
        self.send(field(4), 1);
        self.send(tap(412, 570), 1); // Delete the committed typo.
        self.type_text("2");
        self.send(DONE, 1);
        self.send(tap(364, 708), 1);
        assert!(
            self.reader.loading() && self.worker.book.is_some(),
            "the five setup fields must suffice for a progress check"
        );
    }

    fn attempt(&mut self, attempt: Attempt, book: &Path, progress: &Path, anchor: ReadingPosition) {
        match attempt {
            Attempt::Sync { exit, native } => {
                self.worker.native = native;
                self.transfer(exit, book, progress, anchor);
            }
            Attempt::NoFrame => {
                // The host cannot admit a second frame. No partial menu
                // should swallow the next hold or suspend the book.
                let updates = self.panel.updates;
                let error = self
                    .reader
                    .step(
                        &mut self.panel,
                        daily::Input::Reader(MENU),
                        &mut self.worker,
                    )
                    .unwrap_err();
                assert_eq!(
                    error.downcast_ref::<io::Error>().unwrap().kind(),
                    io::ErrorKind::OutOfMemory
                );
                assert_eq!(self.panel.updates, updates);
            }
            Attempt::CancelEdit => {
                self.manual_wifi();
                self.send(field(1), 1);
                self.type_text("3");
                self.send(BACK, 1); // Discard draft.
                self.send(BACK, 1); // Leave setup without submission.
            }
            Attempt::Wifi => {
                self.manual_wifi();
                self.send(tap(184, 710), 1);
                assert!(self.worker.testing_wifi && self.reader.loading());
                check_spare(book, 2);
                self.send(Event::Poll, 1);
                self.send(DISMISS, 1);
            }
            Attempt::CancelReview | Attempt::Retry => {
                self.review();
                assert_eq!(self.worker.requested.take(), Some(anchor));
                for event in [Event::Poll, GREEN, NEXT, Event::Poll] {
                    self.send(event, 0);
                    assert!(!self.reader.app().session().tools().active());
                    check_spare(book, 1);
                }
                assert_eq!(self.worker.polls, 2);
                if matches!(attempt, Attempt::Retry) {
                    self.send(Event::Poll, 1);
                    check_spare(book, 2);
                }
                self.send(DISMISS, 1);
                assert_eq!(self.worker.cancelled, 1);
            }
        }
    }

    fn definition(&self, body: &str) {
        // Compare with selection by button, independent of touch and card I/O.
        let text = self.reader.app().session().reader();
        let mut frame = Limits::embedded().frame(480, 800).unwrap();
        let mut overlay = DictionaryOverlay::default();
        overlay.enable_highlights();
        overlay.open(text);
        overlay.command(Command::Down, text, &frame, SERIF, |_| unreachable!());
        overlay.lookup_selected(text, |word| {
            assert_eq!(word, "Green");
            Ok(Some(body.to_owned()))
        });
        assert!(overlay.draw(text, &mut frame, SERIF).unwrap());
        assert!(self.reader.app().frame().pixels() == frame.pixels());
        assert_eq!(self.panel.last, checksum(&frame));
    }
}

fn install(state: &Path, padding: usize, body: &str) {
    let mut index = Vec::new();
    for key in (0..padding)
        .map(|i| format!("a{i:04}"))
        .chain(["green".into()])
    {
        index.extend(key.as_bytes());
        index.push(0);
        index.extend(0u32.to_be_bytes());
        index.extend((body.len() as u32).to_be_bytes());
    }
    let info = format!(
        "StarDict's dict ifo file\nversion=3.0.0\nbookname=Buoys\nwordcount={}\nidxfilesize={}\nsametypesequence=m\n",
        padding + 1,
        index.len()
    );
    fs::write(state.join("dictionary.ifo"), info).unwrap();
    fs::write(state.join("dictionary.idx"), index).unwrap();
    fs::write(state.join("dictionary.dict"), body).unwrap();
}

#[cfg(unix)]
fn spare(book: &Path) -> Vec<File> {
    (0..16).map_while(|_| File::open(book).ok()).collect()
}

#[cfg(unix)]
fn check_spare(book: &Path, count: usize) {
    assert_eq!(spare(book).len(), count);
}

// Non-Unix runners still exercise the same events and visible results.
#[cfg(not(unix))]
fn check_spare(_: &Path, _: usize) {}

#[test]
fn setup_returns_directly_to_lookup() {
    exercise(
        "setup_returns_directly_to_lookup",
        [
            (Attempt::NoFrame, "No overlay memory"),
            (Attempt::CancelEdit, "Cancelled draft"),
            (Attempt::Wifi, "After Wi-Fi test"),
        ],
    );
}

#[test]
fn review_and_lookup_release_the_card_before_returning_to_reading() {
    exercise(
        "review_and_lookup_release_the_card_before_returning_to_reading",
        [
            (Attempt::CancelReview, "A buoy colour"),
            (Attempt::Retry, "A fresh definition"),
        ],
    );
}

#[test]
fn restore_then_lookup_on_the_confirmed_page() {
    exercise(
        "restore_then_lookup_on_the_confirmed_page",
        [(
            Attempt::Sync {
                exit: Exit::Restore,
                native: false,
            },
            "Restored passage",
        )],
    );
}

#[test]
fn repeated_sync_exits_return_to_lookup_on_the_local_page() {
    // One reader and one descriptor reservation throughout. Keep just the
    // current outcome, frame checksum and counters even on longer release runs.
    let passes = if cfg!(debug_assertions) { 2 } else { 6 };
    let visits = (0..passes).flat_map(|pass| {
        let native = pass % 2 == 1;
        [
            (Exit::CancelDecision, "Declined before sending"),
            (Exit::CancelSend, "Stopped during send"),
            (Exit::Unverified, "Delivery uncertain"),
            (Exit::Published, "Published and verified"),
        ]
        .map(|(exit, body)| (Attempt::Sync { exit, native }, body))
    });
    exercise(
        "repeated_sync_exits_return_to_lookup_on_the_local_page",
        visits,
    );
}

fn exercise(_name: &str, attempts: impl IntoIterator<Item = (Attempt, &'static str)>) {
    // Give only this test process a low descriptor ceiling, independent of
    // the runner's inherited handles. Never lower the parent harness limit.
    #[cfg(unix)]
    if std::env::var_os("SINOPIA_REVIEW_LIMITED").is_none() {
        let mut child = std::process::Command::new("sh");
        // Unoptimized EPUB parsing uses larger stack frames in debug tests.
        if !cfg!(debug_assertions) {
            child.env("RUST_MIN_STACK", "98304");
        }
        let status = child
            .args(["-c", "ulimit -n 16 && exec \"$@\"", "review"])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", _name, "--nocapture"])
            .env("SINOPIA_REVIEW_LIMITED", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }

    let card = card::Card::new();
    let book = card.0.join("Books/clock.epub");
    let state = card.0.join("Sinopia");
    fs::create_dir(card.0.join("Books")).unwrap();
    fs::create_dir(&state).unwrap();
    fs::write(&book, card::EPUB).unwrap();
    install(&state, 128, "Interrupted source");
    let mut worker = Worker {
        frames_left: Cell::new(2),
        ..Worker::default()
    };
    let reader = daily::Reader::open(&card.0, &mut worker).unwrap();
    let mut rig = Rig {
        reader,
        panel: Panel::default(),
        worker,
    };
    rig.reader.start(&mut rig.panel).unwrap();
    for event in [tap(128, 646), Event::Button(Button::Middle), NEXT] {
        rig.send(event, 1);
    }
    let session = rig.reader.app().session();
    assert!(session.reader().page_text().starts_with("The Green Buoy"));
    let anchor = session.displayed().unwrap();
    let page = rig.panel.last;
    let progress = state.join(format!("{}.position", session.reader().book_id()));

    // Leave just enough space for the index and data alongside the reader.
    #[cfg(unix)]
    let _reserved = {
        let mut handles = spare(&book);
        assert!(handles.len() >= 2);
        handles.truncate(handles.len() - 2);
        handles
    };
    check_spare(&book, 2);
    rig.define_green();
    rig.send(Event::Poll, 0);
    assert!(rig.reader.loading());
    check_spare(&book, 0);
    rig.send(DISMISS, 1);
    check_spare(&book, 2);
    assert_eq!(rig.panel.last, page);

    let saved = fs::read(&progress).unwrap();
    let mut turns = 1;
    for (attempt, body) in attempts {
        let exit = match attempt {
            Attempt::Sync { exit, .. } => Some(exit),
            _ => None,
        };
        let restore = exit == Some(Exit::Restore);
        let batched = exit == Some(Exit::CancelSend);
        install(&state, if batched { 128 } else { 0 }, body);
        if restore {
            // Keep a known good target and definition hit point, then
            // start the comparison from a different acknowledged passage.
            rig.send(PREVIOUS, 1);
            turns += 1;
            assert_ne!(rig.panel.last, page);
            assert_ne!(fs::read(&progress).unwrap(), saved);
        }
        let before = rig.reader.app().frame().pixels().as_ptr();
        rig.attempt(attempt, &book, &progress, anchor);
        assert!(!rig.worker.scanning && !rig.worker.testing_wifi);
        assert!(rig.worker.book.is_none() && rig.worker.held_form.is_none());
        assert!(rig.worker.requested.is_none() && rig.worker.plan.is_none());
        assert!(rig.worker.confirmed.is_none());
        assert!(rig.reader.reading());
        assert_eq!(rig.worker.frames_left.get(), 0);
        assert_eq!(rig.panel.last, page);
        assert_eq!(rig.reader.app().session().displayed(), Some(anchor));
        assert_eq!(fs::read(&progress).unwrap(), saved);
        check_spare(&book, 2);
        let polls = rig.worker.polls;
        let pixels = rig.reader.app().frame().pixels().as_ptr();
        if !restore {
            assert_eq!(pixels, before);
        }

        // No idle poll between returning from review and the first lookup,
        // or between dismissing that definition and turning the page.
        rig.define_green();
        if batched {
            // Reuse both released slots across three validation batches,
            // without polling a stale transfer or disturbing the passage.
            for updates in [0, 0, 1] {
                assert!(rig.reader.loading());
                check_spare(&book, 0);
                rig.send(Event::Poll, updates);
            }
        }
        assert!(!rig.reader.loading());
        assert_eq!(rig.reader.app().frame().pixels().as_ptr(), pixels);
        check_spare(&book, 0);
        rig.definition(body);
        rig.send(tap(240, 400), 1);
        check_spare(&book, 2);
        assert_eq!(rig.panel.last, page);
        assert_eq!(rig.reader.app().session().displayed(), Some(anchor));
        assert_eq!(rig.reader.app().session().tools().totals().turns, turns);
        assert_eq!(fs::read(&progress).unwrap(), saved);
        rig.send(NEXT, 1);
        assert_ne!(rig.panel.last, page);
        assert_ne!(rig.reader.app().session().displayed().unwrap(), anchor);
        assert_eq!(rig.reader.app().session().tools().totals().turns, turns + 1);
        assert_eq!(rig.worker.polls, polls);
        rig.send(PREVIOUS, 1);
        turns += 2;
        assert_eq!(rig.panel.last, page);
        assert_eq!(rig.reader.app().session().displayed(), Some(anchor));
        assert_eq!(fs::read(&progress).unwrap(), saved);
        check_spare(&book, 2);
    }
}
