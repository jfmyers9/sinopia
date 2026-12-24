//! Exercise the daily reader on a disposable card with a scripted BookOrbit
//! worker. A pending review really holds an EPUB handle, but has no transport.
#![cfg(feature = "sdcard")]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use sinopia_core::{
    Display, Frame, Input, ReadingPosition,
    controls::Command,
    dictionary::DictionaryOverlay,
    touch::Gesture::{Hold, Tap},
};
use sinopia_esp32::{
    checksum,
    waveshare::Button,
    x4::{
        Event, connect,
        daily::{self, Check, Outcome, Reviewer},
    },
};
use sinopia_fonts::SERIF;
use sinopia_reader::Limits;
use std::{
    fs::{self, File},
    io,
    path::Path,
};

const NEXT: Event = Event::Button(Button::Page(Input::Next));
const GREEN: Event = Event::Touch(Hold(110, 50));
const DISMISS: Event = tap(240, 448);

const fn tap(x: u16, y: u16) -> Event {
    Event::Touch(Tap(x, y))
}

#[derive(Default)]
struct Worker {
    book: Option<File>,
    requested: Option<ReadingPosition>,
    polls: usize,
    cancelled: usize,
}

impl Reviewer for Worker {
    fn begin(
        &mut self,
        check: Check,
        form: Box<connect::Form>,
        path: &Path,
        position: ReadingPosition,
    ) -> Result<(), Outcome> {
        assert!(check == Check::Progress);
        assert_eq!(form.fields().2, "https://a.test");
        assert!(self.book.is_none());
        self.book = Some(File::open(path).unwrap());
        self.requested = Some(position);
        self.polls = 0;
        Ok(())
    }

    fn poll(&mut self) -> Option<Outcome> {
        assert!(self.book.is_some());
        self.polls += 1;
        if self.polls < 3 {
            return None;
        }
        self.book = None;
        Some(Outcome::Ahead)
    }

    fn cancel(&mut self) {
        assert!(self.book.take().is_some());
        self.cancelled += 1;
    }
}

impl daily::Host for Worker {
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

    fn review(&mut self) {
        self.send(tap(240, 400), 1);
        self.send(tap(355, 718), 1);
        let rows = ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm.-_"];
        for (i, field) in ["x", "11111111", "a.test", "a", "1", "202612241530"]
            .iter()
            .enumerate()
        {
            self.send(tap(240, 142 + 92 * i as u16), 1);
            for c in field.chars() {
                let (r, col) = rows
                    .iter()
                    .enumerate()
                    .find_map(|(r, row)| row.find(c).map(|col| (r, col)))
                    .unwrap();
                self.send(tap(33 + 46 * col as u16, 326 + 60 * r as u16), 1);
            }
            self.send(tap(384, 662), 1);
        }
        self.send(tap(366, 704), 1);
        assert!(self.reader.loading() && self.worker.book.is_some());
    }

    fn definition(&self, body: &str) {
        // Compare with selection by button, independent of touch and card I/O.
        let text = self.reader.app().session().reader();
        let mut frame = Limits::embedded().frame(480, 800).unwrap();
        let mut overlay = DictionaryOverlay::default();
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
fn review_and_lookup_release_the_card_before_returning_to_reading() {
    // Give only this test process a low descriptor ceiling, independent of
    // the runner's inherited handles. Never lower the parent harness limit.
    #[cfg(unix)]
    if std::env::var_os("SINOPIA_REVIEW_LIMITED").is_none() {
        let status = std::process::Command::new("sh")
            .args(["-c", "ulimit -n 16 && exec \"$@\"", "review"])
            .arg(std::env::current_exe().unwrap())
            .arg("--nocapture")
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
    let mut worker = Worker::default();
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
    rig.send(GREEN, 1);
    rig.send(Event::Poll, 0);
    assert!(rig.reader.loading());
    check_spare(&book, 0);
    rig.send(DISMISS, 1);
    check_spare(&book, 2);
    assert_eq!(rig.panel.last, page);

    for (cancel, body, turns) in [(true, "A buoy colour", 1), (false, "A fresh definition", 3)] {
        install(&state, 0, body);
        let saved = fs::read(&progress).unwrap();
        rig.review();
        assert_eq!(rig.worker.requested.take(), Some(anchor));
        for event in [Event::Poll, GREEN, NEXT, Event::Poll] {
            rig.send(event, 0);
            assert!(!rig.reader.app().session().tools().active());
            check_spare(&book, 1);
        }
        assert_eq!(rig.worker.polls, 2);
        if !cancel {
            rig.send(Event::Poll, 1);
            check_spare(&book, 2);
        }
        rig.send(DISMISS, 1);
        assert_eq!(rig.worker.cancelled, 1);
        assert!(rig.worker.book.is_none() && rig.reader.reading());
        assert_eq!(rig.panel.last, page);
        check_spare(&book, 2);

        // No idle poll between returning from review and the first lookup,
        // or between dismissing that definition and turning the page.
        rig.send(GREEN, 1);
        assert!(!rig.reader.loading());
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
        assert_eq!(rig.worker.polls, if cancel { 2 } else { 3 });
        rig.send(Event::Button(Button::Page(Input::Previous)), 1);
        assert_eq!(rig.panel.last, page);
    }
}
