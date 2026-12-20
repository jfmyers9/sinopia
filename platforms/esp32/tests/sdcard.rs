#![cfg(feature = "sdcard")]

use sinopia_core::{Display, Frame, Input, View};
use sinopia_esp32::{
    checksum,
    sdcard::Session,
    waveshare::{Button, Buttons, framebuffer},
};
use std::{
    fs, io,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const EPUB: &[u8] = include_bytes!("../../../examples/the-tide-clock.epub");

struct Card(PathBuf);

impl Card {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "sinopia-card-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn open(&self, frame: &Frame) -> Session<'_> {
        Session::open(Some(&self.0), frame, |_| {}).unwrap()
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[derive(Default)]
struct Panel {
    fail: bool,
    updates: usize,
}

impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, _: &Frame) -> io::Result<()> {
        if self.fail {
            return Err(io::Error::other("display failed"));
        }
        self.updates += 1;
        Ok(())
    }
}

#[test]
fn progress_follows_the_book_across_reboots_and_renames() {
    let card = Card::new();
    let file = card.0.join("L'été and the tide.EPUB");
    fs::write(&file, EPUB).unwrap();
    let mut frame = framebuffer().unwrap();
    let mut display = Panel::default();
    let mut session = card.open(&frame);
    assert_eq!(session.path(), Some(file.as_path()));
    let path = card
        .0
        .join(format!("Sinopia/{}.position", session.reader().book_id()));
    assert!(
        !session
            .turn(&mut frame, &mut display, Input::Previous)
            .unwrap()
    );
    assert!(!session.next_book(&mut frame, &mut display).unwrap());
    assert_eq!(display.updates, 0);
    assert!(!path.exists());
    for _ in 0..3 {
        assert!(session.turn(&mut frame, &mut display, Input::Next).unwrap());
    }
    let saved = session.reader().position();
    assert_eq!(saved.chapter, Some(1));
    assert_eq!(checksum(&frame), 0xa10f_631e);
    drop(session);
    fs::rename(file, card.0.join("renamed.epub")).unwrap();
    let mut session = card.open(&frame);
    assert_eq!(session.reader().position(), saved);
    session.reader().render(&mut frame);
    assert_eq!(checksum(&frame), 0xa10f_631e);
    display.fail = true;
    assert!(session.turn(&mut frame, &mut display, Input::Next).is_err());
    drop(session);
    assert_eq!(card.open(&frame).reader().position(), saved);

    // Emulate a reset between rotating the current record and publishing
    // the new one. A stale staging file must not be mistaken for a save.
    fs::remove_file(path.with_extension("bak")).unwrap();
    fs::rename(&path, path.with_extension("bak")).unwrap();
    fs::write(path.with_extension("new"), "2:2:0").unwrap();
    let mut session = card.open(&frame);
    assert_eq!(session.reader().position(), saved);
    display.fail = false;
    session
        .turn(&mut frame, &mut display, Input::Previous)
        .unwrap();
    assert_eq!(
        card.open(&frame).reader().position(),
        session.reader().position()
    );
    fs::write(&path, "truncated").unwrap();
    assert_eq!(card.open(&frame).reader().position(), saved);
    fs::write(&path, "2:999:1").unwrap();
    assert!(card.open(&frame).reader().is_first());
}

#[test]
fn cycle_skips_bad_files_wraps_and_reopens_the_selected_book() {
    let card = Card::new();
    let dir = card.0.join("Books");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("invalid.epub"), b"not a zip").unwrap();
    fs::write(dir.join("._metadata.epub"), EPUB).unwrap();
    fs::write(dir.join("notes.txt"), "ignore").unwrap();
    fs::create_dir(dir.join("folder.epub")).unwrap();
    fs::write(dir.join("A.epub"), EPUB).unwrap();
    // Make a second publication with a different content identity.
    let status = std::process::Command::new("python3")
        .args([
            "-c",
            r#"
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as src, zipfile.ZipFile(sys.argv[2], "w") as out:
    for entry in src.infolist():
        data = src.read(entry)
        out.writestr(entry, data.replace(b"The Tide Clock", b"Another Tide Clock"))
"#,
        ])
        .arg(dir.join("A.epub"))
        .arg(dir.join("B.epub"))
        .status()
        .unwrap();
    assert!(status.success());
    fs::create_dir(card.0.join("Sinopia")).unwrap();
    let hint = card.0.join("Sinopia/last.txt");
    fs::write(&hint, "A.epub").unwrap();
    let mut frame = framebuffer().unwrap();
    let mut display = Panel::default();
    let mut session = card.open(&frame);
    assert_eq!(session.path().unwrap(), dir.join("A.epub"));
    let first_id = session.reader().book_id();
    session.turn(&mut frame, &mut display, Input::Next).unwrap();
    let first_pos = session.reader().position();
    assert!(session.next_book(&mut frame, &mut display).unwrap());
    assert_eq!(session.path().unwrap(), dir.join("B.epub"));
    assert_ne!(first_id, session.reader().book_id());
    assert!(session.reader().is_first());
    assert_eq!(display.updates, 2);
    drop(session);
    let mut session = card.open(&frame);
    assert_eq!(session.path().unwrap(), dir.join("B.epub"));
    assert!(session.next_book(&mut frame, &mut display).unwrap());
    assert_eq!(session.reader().position(), first_pos);
    assert_eq!(session.path().unwrap(), dir.join("A.epub"));
    assert_eq!(checksum(&frame), 0x4a40_6388);
}

#[test]
fn missing_books_and_unwritable_storage_do_not_disrupt_reading() {
    let card = Card::new();
    let mut frame = framebuffer().unwrap();
    let mut panel = Panel::default();
    fs::write(card.0.join("bad.epub"), b"bad").unwrap();
    let mut fallback = card.open(&frame);
    assert!(fallback.path().is_none());
    assert!(fallback.turn(&mut frame, &mut panel, Input::Next).unwrap());
    assert!(!card.0.join("Sinopia").exists());

    fs::write(card.0.join("Sinopia"), b"unrelated file").unwrap();
    fs::write(card.0.join("readable.epub"), EPUB).unwrap();
    let mut book = card.open(&frame);
    assert!(book.path().is_some());
    book.remember_book();
    assert!(book.turn(&mut frame, &mut panel, Input::Next).unwrap());
    assert_eq!(fs::read(card.0.join("Sinopia")).unwrap(), b"unrelated file");
}

#[test]
fn middle_key_debounces_and_rejects_chords() {
    let mut keys = Buttons::default();
    for _ in 0..4 {
        assert_eq!(keys.sample(false, false, false), None);
    }
    let presses: Vec<_> = (0..100)
        .filter_map(|_| keys.sample(false, true, false))
        .collect();
    assert_eq!(presses, [Button::NextBook]);
    for _ in 0..4 {
        assert_eq!(keys.sample(false, false, false), None);
    }
    for _ in 0..8 {
        assert_eq!(keys.sample(false, true, true), None);
    }
    for _ in 0..8 {
        assert_eq!(keys.sample(false, true, false), None);
    }
}
