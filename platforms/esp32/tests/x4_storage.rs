//! Host filesystem with the X4 Pro's portrait frame and real SD reading session.
#![cfg(feature = "sdcard")]

#[path = "support/card.rs"]
mod card;

use card::{Card, EPUB, another_epub};
use sinopia_core::{Display, Frame, Input, controls::Change, touch::Gesture};
use sinopia_esp32::{
    checksum,
    sdcard::{Session, ShelfLabels},
    waveshare::{Button, render_screen},
};
use sinopia_reader::Limits;
use sinopia_storage::record;
use std::{fs, io, path::Path};

const BOOK: &str = "Books/Clock.epub";
const SAVE: &str = "Sinopia/9ad7e5a436520384.position";

fn fixture() -> (Card, Frame) {
    let card = Card::new();
    fs::create_dir(card.0.join("Books")).unwrap();
    fs::write(card.0.join(BOOK), EPUB).unwrap();
    (card, Limits::embedded().frame(480, 800).unwrap())
}

#[derive(Default)]
struct Panel(u32);

impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!(
            (frame.width(), frame.height(), frame.stride()),
            (480, 800, 60)
        );
        self.0 = checksum(frame);
        Ok(())
    }
}

fn boot<'a>(root: &'a Path, frame: &mut Frame, panel: &mut Panel) -> Session<'a> {
    frame.clear();
    let mut session = Session::open(Some(root), frame, |_| {}).unwrap();
    render_screen(session.screen(), frame).unwrap();
    panel.present(frame).unwrap();
    session.presented();
    session
}

fn turn(session: &mut Session<'_>, frame: &mut Frame, panel: &mut Panel) {
    let change = session
        .press(frame, panel, Button::Page(Input::Next))
        .unwrap();
    assert_eq!(change, Change::Turned);
}

// Snapshot only the three reserved progress slots. Propagate read errors
// instead of treating an inaccessible file as a missing one.
fn slots(card: &Card) -> [Option<Vec<u8>>; 3] {
    ["position", "bak", "new"].map(
        |ext| match fs::read(card.0.join(SAVE).with_extension(ext)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            result => Some(result.unwrap()),
        },
    )
}

#[test]
fn interrupted_publication_restores_only_the_last_committed_portrait_page() {
    let (card, mut frame) = fixture();
    let mut panel = Panel::default();
    // At 25 px the second chapter spans two portrait pages.
    fs::create_dir_all(card.0.join("Sinopia/sizes")).unwrap();
    fs::write(card.0.join("Sinopia/sizes/9ad7e5a436520384.txt"), "25").unwrap();
    let save = card.0.join(SAVE);
    let backup = save.with_extension("bak");
    let staged = save.with_extension("new");
    let mut session = boot(&card.0, &mut frame, &mut panel);
    let first = (session.screen().anchor(), panel.0);
    turn(&mut session, &mut frame, &mut panel);
    assert_eq!(
        session
            .touch(
                &mut frame,
                &mut panel,
                Gesture::Tap(450, 300),
                &ShelfLabels::BUTTONS
            )
            .unwrap(),
        Change::Turned
    );
    let current = (session.screen().anchor(), panel.0);
    assert!(session.reader().page_text().starts_with("seventy feet"));
    assert_eq!(
        fs::read_to_string(&save).unwrap(),
        record::encode(current.0)
    );
    assert_eq!(fs::read_to_string(&backup).unwrap(), "2:1:0");
    drop(session);

    // Stop after each directory change of an update to the next chapter.
    // Every restart must render the same pixels and leave all slots intact.
    let restart = |frame: &mut Frame, panel: &mut Panel| {
        let before = slots(&card);
        let session = boot(&card.0, frame, panel);
        assert_eq!(session.path(), Some(card.0.join(BOOK).as_path()));
        let page = (session.screen().anchor(), panel.0);
        drop(session);
        assert_eq!(slots(&card), before);
        page
    };
    fs::write(&staged, "2:2:").unwrap();
    assert_eq!(restart(&mut frame, &mut panel), current);
    fs::write(&staged, "2:2:0").unwrap();
    assert_eq!(restart(&mut frame, &mut panel), current);
    fs::remove_file(&backup).unwrap();
    assert_eq!(restart(&mut frame, &mut panel), current);
    fs::rename(&save, &backup).unwrap();
    assert_eq!(restart(&mut frame, &mut panel), current);
    fs::write(&save, [0xff; 65]).unwrap();
    assert_eq!(restart(&mut frame, &mut panel), current);

    // Retry after recovery, reusing staging without rotating damage over .bak.
    let mut session = boot(&card.0, &mut frame, &mut panel);
    turn(&mut session, &mut frame, &mut panel);
    let next = (session.screen().anchor(), panel.0);
    assert_ne!(next.1, current.1);
    assert!(session.reader().page_text().starts_with("The Other Key"));
    drop(session);
    assert_eq!(fs::read_to_string(&save).unwrap(), "2:2:0");
    assert_eq!(
        fs::read_to_string(&backup).unwrap(),
        record::encode(current.0)
    );
    assert!(!staged.exists());
    assert_eq!(restart(&mut frame, &mut panel), next);

    // First ever publication interrupted before rename. A complete .new
    // alone must not move the reader or be promoted during discovery.
    fs::remove_file(&backup).unwrap();
    fs::rename(&save, &staged).unwrap();
    assert_eq!(restart(&mut frame, &mut panel), first);
}

#[test]
fn fallback_never_creates_a_missing_mount_or_replaces_a_conflicting_file() {
    let card = Card::new();
    let mount = card.0.join("sdcard");
    let mut frame = Limits::embedded().frame(480, 800).unwrap();
    let mut panel = Panel::default();
    for existing in [None, Some(b"unrelated".as_slice())] {
        if let Some(bytes) = existing {
            fs::write(&mount, bytes).unwrap();
        }
        let mut sample = boot(&mount, &mut frame, &mut panel);
        assert!(sample.path().is_none());
        turn(&mut sample, &mut frame, &mut panel);
        drop(sample);
        match existing {
            Some(bytes) => assert_eq!(fs::read(&mount).unwrap(), bytes),
            None => assert!(!mount.try_exists().unwrap()),
        }
    }
}

#[test]
fn renamed_book_recovers_after_missing_or_damaged_media_without_sample_saves() {
    let (card, mut frame) = fixture();
    let mut panel = Panel::default();
    let mut session = boot(&card.0, &mut frame, &mut panel);
    turn(&mut session, &mut frame, &mut panel);
    let saved = (session.screen().anchor(), panel.0);
    let id = session.reader().book_id();
    drop(session);
    let state = card.0.join("Sinopia");
    let hint = state.join("last.txt");
    let identity = state.join("last.id");
    let old = card.0.join(BOOK);
    let renamed = card.0.join("Books/Marée.EPUB");
    let original = slots(&card);

    // The flash sample has the same ID. Turning twice in fallback mode
    // would overwrite the card's first turn if the sample used its store.
    let history = state.join(format!("statistics/{id}.txt"));
    let previous = fs::read(&history).unwrap();
    let removed = card.0.join("offline.epub");
    fs::rename(&old, &removed).unwrap();
    for replacement in [None, Some(&EPUB[..64])] {
        if let Some(bytes) = replacement {
            fs::write(&old, bytes).unwrap();
        }
        assert!(Session::open_book(&card.0, &old, &frame).is_err());
        let mut fallback = boot(&card.0, &mut frame, &mut panel);
        assert!(fallback.path().is_none());
        assert_eq!(fallback.reader().book_id(), id);
        assert!(fallback.reader().is_first());
        turn(&mut fallback, &mut frame, &mut panel);
        turn(&mut fallback, &mut frame, &mut panel);
        drop(fallback);
        assert_eq!(slots(&card), original);
        assert_eq!(fs::read(&history).unwrap(), previous);
        assert_eq!(fs::read_to_string(&identity).unwrap(), id.to_string());
        assert_eq!(fs::read_to_string(&hint).unwrap(), "Clock.epub");
    }

    // Restore the card book under a new name. Both the stale hint and
    // an unpublished identity now point at a different, readable EPUB.
    fs::rename(removed, &renamed).unwrap();
    another_epub(&renamed, &old);
    let other = Session::open_book(&card.0, &old, &frame).unwrap();
    let other_id = other.reader().book_id();
    assert_ne!(other_id, id);
    drop(other);
    fs::rename(&identity, identity.with_extension("bak")).unwrap();
    fs::write(identity.with_extension("new"), other_id.to_string()).unwrap();
    let mut resumed = card.open(&frame);
    assert_eq!(resumed.path(), Some(renamed.as_path()));
    assert_eq!(fs::read_to_string(&hint).unwrap(), "Clock.epub");
    render_screen(resumed.screen(), &mut frame).unwrap();
    panel.present(&frame).unwrap();
    assert_eq!((resumed.screen().anchor(), panel.0), saved);
    resumed.presented();
    drop(resumed);
    assert_eq!(fs::read_to_string(hint).unwrap(), "Marée.EPUB");
    assert_eq!(slots(&card), original);
    assert!(!state.join(format!("{other_id}.position")).exists());
}

#[cfg(unix)]
#[test]
fn a_link_in_the_staging_slot_must_not_truncate_the_only_committed_save() {
    use std::os::unix::fs::symlink;
    let (card, mut frame) = fixture();
    let mut panel = Panel::default();
    let save = card.0.join(SAVE);
    let backup = save.with_extension("bak");
    let staged = save.with_extension("new");
    let mut session = boot(&card.0, &mut frame, &mut panel);
    turn(&mut session, &mut frame, &mut panel);
    let committed = panel.0;
    drop(session);
    fs::rename(&save, &backup).unwrap();

    // Host-backed virtual cards can contain links even though FAT cannot.
    for link in [symlink::<&Path, &Path>, fs::hard_link::<&Path, &Path>] {
        link(&backup, &staged).unwrap();
        let mut session = boot(&card.0, &mut frame, &mut panel);
        assert_eq!(panel.0, committed);
        turn(&mut session, &mut frame, &mut panel);
        assert_ne!(panel.0, committed);
        drop(session);
        assert_eq!(fs::read_to_string(&backup).unwrap(), "2:1:0");
        assert!(!save.exists());
        fs::remove_file(&staged).unwrap();
    }
}
