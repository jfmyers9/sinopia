#![cfg(feature = "sdcard")]

#[path = "support/card.rs"]
mod card;

use card::{Card, EPUB, another_epub as write_other_book};
use sinopia_core::{Display, Frame, Input, controls::Change};
use sinopia_esp32::{
    checksum,
    sdcard::Session,
    waveshare::{
        Button,
        Button::{HoldMiddle, Middle},
        Buttons, framebuffer, render_screen,
    },
};
use std::{fs, io, path::PathBuf};

const UP: Button = Button::Page(Input::Previous);
const DOWN: Button = Button::Page(Input::Next);

impl Card {
    fn size_path(&self, session: &Session<'_>) -> PathBuf {
        self.0
            .join(format!("Sinopia/sizes/{}.txt", session.reader().book_id()))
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
fn suspended_shelf_tools_and_aa_ignore_buttons_and_touch_before_dispatch() {
    use sinopia_core::touch::{Direction, Gesture::*};
    use sinopia_esp32::sdcard::ShelfLabels;
    use sinopia_reader::Limits;

    let card = Card::new();
    fs::write(card.0.join("book.epub"), EPUB).unwrap();
    let mut frame = Limits::embedded().frame(480, 800).unwrap();
    let mut panel = Panel::default();
    let mut session = card.open(&frame);
    let labels = &ShelfLabels::BUTTONS;
    assert_eq!(
        session.press(&mut frame, &mut panel, DOWN).unwrap(),
        Change::Turned
    );
    let anchor = session.displayed();
    let page = checksum(&frame);
    for (open, button, gesture, awake) in [
        (HoldMiddle, HoldMiddle, Tap(240, 90), Change::Closed),
        (
            Button::Tools,
            HoldMiddle,
            Swipe(Direction::Right),
            Change::Closed,
        ),
        (Middle, Button::Tools, Tap(320, 352), Change::Redraw),
    ] {
        assert_eq!(
            session.press(&mut frame, &mut panel, open).unwrap(),
            Change::Opened
        );
        session.suspend_reading();
        let before = panel.updates;
        let pixels = checksum(&frame);
        let draft = session.screen().menu_draft();
        let totals = session.tools().totals();
        assert_eq!(
            session.press(&mut frame, &mut panel, button).unwrap(),
            Change::None
        );
        assert_eq!(
            session
                .touch(&mut frame, &mut panel, gesture, labels)
                .unwrap(),
            Change::None
        );
        assert_eq!(panel.updates, before);
        assert_eq!(checksum(&frame), pixels);
        assert_eq!(session.library_open(), open == HoldMiddle);
        assert_eq!(session.tools().active(), open == Button::Tools);
        assert_eq!(session.screen().menu_draft(), draft);
        assert_eq!(session.tools().totals(), totals);
        assert_eq!(session.displayed(), anchor);

        panel.present(&frame).unwrap();
        session.resume_reading();
        assert_eq!(
            session
                .touch(&mut frame, &mut panel, gesture, labels)
                .unwrap(),
            awake
        );
        if open == Middle {
            assert_eq!(
                session.press(&mut frame, &mut panel, HoldMiddle).unwrap(),
                Change::Closed
            );
        }
        assert_eq!(checksum(&frame), page);
        assert_eq!(session.displayed(), anchor);
        assert_eq!(session.tools().totals().turns, 1);
    }
}

#[test]
fn suspended_dictionary_poll_keeps_the_pending_result_until_resume() {
    let card = Card::new();
    fs::write(card.0.join("book.epub"), EPUB).unwrap();
    let mut frame = framebuffer().unwrap();
    let mut panel = Panel::default();
    let mut session = card.open(&frame);
    render_screen(session.screen(), &mut frame).unwrap();
    panel.present(&frame).unwrap();
    session.presented();
    // A missing dictionary produces setup guidance on the first poll.
    for button in [Button::Tools, DOWN, Middle] {
        session.press(&mut frame, &mut panel, button).unwrap();
    }
    assert!(session.tools().loading());
    session.suspend_reading();
    let before = panel.updates;
    assert_eq!(
        session.poll_tools(&mut frame, &mut panel).unwrap(),
        Change::None
    );
    assert!(session.tools().loading());
    assert_eq!(panel.updates, before);
    panel.present(&frame).unwrap();
    session.resume_reading();
    assert_eq!(
        session.poll_tools(&mut frame, &mut panel).unwrap(),
        Change::Redraw
    );
    assert!(!session.tools().loading());
    assert_eq!(panel.updates, before + 2);
}

#[test]
fn touch_opens_an_unfocused_book_only_after_the_display_accepts_it() {
    use sinopia_core::touch::{Direction, Gesture::*};
    use sinopia_esp32::sdcard::ShelfLabels;
    use sinopia_reader::Limits;

    let card = Card::new();
    let books = card.0.join("Books");
    let state = card.0.join("Sinopia");
    fs::create_dir(&books).unwrap();
    fs::write(books.join("first.epub"), EPUB).unwrap();
    write_other_book(&books.join("first.epub"), &books.join("other.epub"));
    for (w, h) in [(480, 800), (800, 480)] {
        let mut frame = Limits::embedded().frame(w, h).unwrap();
        let mut panel = Panel::default();
        let mut session = card.open(&frame);
        render_screen(session.screen(), &mut frame).unwrap();
        panel.present(&frame).unwrap();
        session.presented();
        let original = session.path().unwrap().to_owned();
        let last = state.join("last.txt");
        let previous = fs::read(&last).unwrap();
        let labels = &ShelfLabels::BUTTONS;
        let open = Tap(w / 2, h - 1);
        assert_eq!(
            session.touch(&mut frame, &mut panel, open, labels).unwrap(),
            Change::Opened
        );
        let shelf = session.shelf().unwrap();
        let focus = shelf.focus();
        let row = 1 - focus;
        let target = shelf.books()[row].locations[0].clone();
        let next = if row == 1 {
            Direction::Up
        } else {
            Direction::Down
        };
        let back = if row == 1 {
            Direction::Down
        } else {
            Direction::Up
        };
        for (direction, expected) in [(next, row), (back, focus)] {
            assert_eq!(
                session
                    .touch(&mut frame, &mut panel, Swipe(direction), labels)
                    .unwrap(),
                Change::Redraw
            );
            assert_eq!(session.shelf().unwrap().focus(), expected);
            assert_eq!(session.path(), Some(original.as_path()));
        }
        let select = Tap(w / 2, 90 + 72 * row as u16);
        panel.fail = true;
        assert!(
            session
                .touch(&mut frame, &mut panel, select, labels)
                .is_err()
        );
        assert_eq!(session.shelf().unwrap().focus(), focus);
        assert_eq!(session.path(), Some(original.as_path()));
        assert_eq!(fs::read(&last).unwrap(), previous);
        assert_eq!(session.tools().totals().turns, 0);
        drop(session);

        let mut retry = card.open(&frame);
        panel.fail = false;
        retry.touch(&mut frame, &mut panel, open, labels).unwrap();
        assert_eq!(retry.shelf().unwrap().focus(), focus);
        let before = panel.updates;
        assert_eq!(
            retry.touch(&mut frame, &mut panel, select, labels).unwrap(),
            Change::Closed
        );
        assert_eq!(panel.updates, before + 1);
        assert_eq!(retry.path(), Some(target.as_path()));
        assert_eq!(retry.tools().totals().turns, 0);
        drop(retry);
        assert_eq!(card.open(&frame).path(), Some(target.as_path()));
    }
}

#[test]
fn same_path_and_title_with_new_content_opens_only_after_presentation() {
    use sinopia_core::touch::Gesture::Tap;
    use sinopia_esp32::sdcard::ShelfLabels;
    use sinopia_reader::Limits;

    for (w, h) in [(480, 800), (800, 480)] {
        let card = Card::new();
        let path = card.0.join("clock.epub");
        let last = card.0.join("Sinopia/last.id");
        fs::write(&path, EPUB).unwrap();
        let mut frame = Limits::embedded().frame(w, h).unwrap();
        let mut panel = Panel::default();
        let mut session = card.open(&frame);
        render_screen(session.screen(), &mut frame).unwrap();
        panel.present(&frame).unwrap();
        session.presented();
        session.press(&mut frame, &mut panel, DOWN).unwrap();
        let old_id = session.reader().book_id();
        let old_anchor = session.displayed();
        let old_page = checksum(&frame);
        let save = card.0.join(format!("Sinopia/{old_id}.position"));
        let saved = fs::read(&save).unwrap();

        // Leave the reader's file handle intact and reuse its filename.
        let original = card.0.join("clock.old");
        fs::rename(&path, &original).unwrap();
        card::rewrite_epub(&original, &path, "At half past six", "At half past five");
        let labels = &ShelfLabels::BUTTONS;
        let shelf = Tap(w / 2, h - 1);
        panel.fail = true;
        assert!(
            session
                .touch(&mut frame, &mut panel, shelf, labels)
                .is_err()
        );
        assert!(!session.library_open());
        assert_eq!(session.displayed(), old_anchor);
        panel.fail = false;
        session
            .touch(&mut frame, &mut panel, shelf, labels)
            .unwrap();
        let entry = session.shelf().unwrap().selected().unwrap();
        let next_id = entry.id.unwrap();
        assert_eq!(entry.title, "The Tide Clock");
        assert_ne!(next_id, old_id);
        panel.fail = true;
        assert!(session.press(&mut frame, &mut panel, Middle).is_err());
        assert!(session.library_open());
        assert_eq!(session.reader().book_id(), old_id);
        assert_eq!(fs::read_to_string(&last).unwrap(), old_id.to_string());
        assert_eq!(session.displayed(), old_anchor);
        panel.fail = false;
        // Back still returns to the live reader, even with a different row selected.
        assert_eq!(
            session.press(&mut frame, &mut panel, HoldMiddle).unwrap(),
            Change::Closed
        );
        assert_eq!(checksum(&frame), old_page);
        session.press(&mut frame, &mut panel, HoldMiddle).unwrap();
        assert_eq!(
            session
                .touch(&mut frame, &mut panel, Tap(w / 2, 90), labels)
                .unwrap(),
            Change::Closed
        );
        assert_eq!(session.reader().book_id(), next_id);
        assert!(session.reader().is_first());
        assert_eq!(session.tools().totals().turns, 0);
        assert_eq!(fs::read_to_string(&last).unwrap(), next_id.to_string());
        assert_eq!(fs::read(&save).unwrap(), saved);
    }
}

#[test]
fn missing_row_and_modal_actions_keep_the_acknowledged_reader() {
    use sinopia_core::touch::Gesture::{Hold, Tap};
    use sinopia_esp32::sdcard::ShelfLabels;
    use sinopia_reader::Limits;

    for (w, h) in [(480, 800), (800, 480)] {
        let card = Card::new();
        let mut frame = Limits::embedded().frame(w, h).unwrap();
        let mut panel = Panel::default();
        let path = card.0.join("first.epub");
        let other = card.0.join("other.epub");
        fs::write(&path, EPUB).unwrap();
        let mut session = card.open(&frame);
        render_screen(session.screen(), &mut frame).unwrap();
        panel.present(&frame).unwrap();
        session.presented();
        session.press(&mut frame, &mut panel, DOWN).unwrap();
        let page = checksum(&frame);
        let id = session.reader().book_id();
        let anchor = session.displayed();
        let save = card.0.join(format!("Sinopia/{id}.position"));
        let saved = fs::read(&save).unwrap();
        write_other_book(&path, &other);
        session.press(&mut frame, &mut panel, HoldMiddle).unwrap();
        let totals = session.tools().totals();
        let retained = session.shelf().unwrap().focus();
        let y = |row: usize| 90 + 72 * row as u16;
        let missing = Tap(w / 2, y(1 - retained));
        let labels = &ShelfLabels::BUTTONS;
        fs::remove_file(&other).unwrap();
        panel.fail = true;
        assert!(
            session
                .touch(&mut frame, &mut panel, missing, labels)
                .is_err()
        );
        assert_eq!(session.shelf().unwrap().focus(), retained);
        panel.fail = false;
        assert_eq!(
            session
                .touch(&mut frame, &mut panel, missing, labels)
                .unwrap(),
            Change::Redraw
        );
        assert_eq!(session.shelf().unwrap().focus(), 1 - retained);
        let updates = panel.updates;
        // A replacement at the stale location must not silently open either.
        fs::write(&other, EPUB).unwrap();
        assert_eq!(
            session.press(&mut frame, &mut panel, Middle).unwrap(),
            Change::None
        );
        assert_eq!(panel.updates, updates);
        let actions = Hold(w / 2, y(retained));
        assert_eq!(
            session
                .touch(&mut frame, &mut panel, actions, labels)
                .unwrap(),
            Change::Redraw
        );
        assert_eq!(
            session.press(&mut frame, &mut panel, HoldMiddle).unwrap(),
            Change::Redraw
        );
        assert!(session.library_open());
        panel.fail = true;
        assert!(session.press(&mut frame, &mut panel, HoldMiddle).is_err());
        assert!(session.library_open());
        assert_eq!(session.displayed(), anchor);
        assert_eq!(session.tools().totals(), totals);
        panel.fail = false;
        // Retained selection uses the existing open session without reopening
        // a now-missing file or reloading progress from disk.
        fs::remove_file(&path).unwrap();
        let resume = Tap(w / 2, y(retained));
        assert_eq!(
            session
                .touch(&mut frame, &mut panel, resume, labels)
                .unwrap(),
            Change::Closed
        );
        assert!(!session.library_open());
        assert_eq!(session.path(), Some(path.as_path()));
        assert_eq!(session.reader().book_id(), id);
        assert_eq!(session.displayed(), anchor);
        assert_eq!(session.tools().totals().turns, 1);
        assert_eq!(checksum(&frame), page);
        assert_eq!(fs::read(&save).unwrap(), saved);
        assert!(!save.with_extension("bak").exists());
    }
}

#[test]
fn exact_open_does_not_replace_the_last_book_until_presented() {
    use sinopia_core::{ProgressStore, Publication, ReadingPosition};
    use sinopia_storage::{FileProgressStore, library::EpubFiles};

    let card = Card::new();
    let books = card.0.join("Books");
    let state = card.0.join("Sinopia");
    fs::create_dir(&books).unwrap();
    for i in 0..7 {
        fs::write(books.join(format!("{i}.epub")), b"unreadable").unwrap();
    }
    let files = EpubFiles::open(&books)
        .unwrap()
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    let (previous, selected) = (&files[0], &files[6]);
    fs::write(previous, EPUB).unwrap();
    write_other_book(previous, selected);
    let mut frame = framebuffer().unwrap();
    let mut display = Panel::default();
    let mut original = card.open(&frame);
    assert_eq!(original.path(), Some(previous.as_path()));
    render_screen(original.screen(), &mut frame).unwrap();
    display.present(&frame).unwrap();
    original.presented();
    let old_id = original.reader().book_id();
    drop(original);

    let id = Publication::open(fs::read(selected).unwrap().as_slice())
        .unwrap()
        .book_id();
    assert_ne!(id, old_id);
    let reviewed = ReadingPosition {
        chapter: Some(1),
        byte_offset: 439,
    };
    let mut progress = FileProgressStore::on_fat(&state);
    progress.save(id, reviewed).unwrap();
    let target = selected.canonicalize().unwrap();
    let session = Session::open_book(&card.0, &target, &frame).unwrap();
    assert_eq!(session.path(), Some(selected.as_path()));
    assert_eq!(session.screen().anchor(), reviewed);
    render_screen(session.screen(), &mut frame).unwrap();
    display.fail = true;
    assert!(display.present(&frame).is_err());
    drop(session);
    assert_eq!(
        fs::read_to_string(state.join("last.id")).unwrap(),
        old_id.to_string()
    );
    assert_eq!(
        fs::read_to_string(state.join("last.txt")).unwrap(),
        previous.file_name().unwrap().to_str().unwrap()
    );
    assert!(!state.join("last.bak").exists());
    assert!(!state.join(format!("statistics/{id}.txt")).exists());

    let mut session = Session::open_book(&card.0, &target, &frame).unwrap();
    display.fail = false;
    render_screen(session.screen(), &mut frame).unwrap();
    display.present(&frame).unwrap();
    session.presented();
    assert_eq!(
        fs::read_to_string(state.join("last.id")).unwrap(),
        id.to_string()
    );
    session.press(&mut frame, &mut display, HoldMiddle).unwrap();
    let shelf = session.shelf().unwrap();
    assert_eq!((shelf.page_number(), shelf.focus()), (2, 1));
    assert_eq!(shelf.selected().unwrap().id, Some(id));
    drop(session);
    let reopened = card.open(&frame);
    assert_eq!(reopened.path(), Some(selected.as_path()));
    assert_eq!(reopened.screen().anchor(), reviewed);
    assert_eq!(progress.load(id).unwrap(), Some(reviewed));
}

#[test]
fn failed_panel_never_opens_a_session_or_counts_an_unseen_turn() {
    let card = Card::new();
    fs::write(card.0.join("book.epub"), EPUB).unwrap();
    let mut frame = framebuffer().unwrap();
    let mut session = card.open(&frame);
    let mut panel = Panel {
        fail: true,
        ..Panel::default()
    };
    assert!(
        session
            .press(&mut frame, &mut panel, Button::Tools)
            .is_err()
    );
    assert_eq!(session.tools().totals().sessions, 0);
    drop(session);

    let mut session = card.open(&frame);
    panel.fail = false;
    session.press(&mut frame, &mut panel, DOWN).unwrap();
    let before = session.tools().totals();
    assert_eq!(before.turns, 1);
    panel.fail = true;
    assert!(session.press(&mut frame, &mut panel, DOWN).is_err());
    assert_eq!(session.tools().totals(), before);
}

#[test]
fn panel_acknowledges_each_change_before_its_first_sd_write() {
    struct BeforeSave {
        record: PathBuf,
        updates: usize,
    }

    impl Display for BeforeSave {
        type Error = io::Error;

        fn present(&mut self, frame: &Frame) -> io::Result<()> {
            assert!(!self.record.exists());
            assert!(!self.record.with_extension("new").exists());
            assert_eq!(frame.pixels().len(), 48_000);
            self.updates += 1;
            Ok(())
        }
    }

    let card = Card::new();
    fs::write(card.0.join("book.epub"), EPUB).unwrap();
    let mut frame = framebuffer().unwrap();
    let mut session = card.open(&frame);
    let position = card
        .0
        .join(format!("Sinopia/{}.position", session.reader().book_id()));
    let mut panel = BeforeSave {
        record: position.clone(),
        updates: 0,
    };
    // An edge press must not even render into the initially blank frame.
    let blank = checksum(&frame);
    assert_eq!(
        session.press(&mut frame, &mut panel, UP).unwrap(),
        Change::None
    );
    assert_eq!(checksum(&frame), blank);
    assert_eq!(panel.updates, 0);
    assert_eq!(
        session.press(&mut frame, &mut panel, DOWN).unwrap(),
        Change::Turned
    );
    assert_eq!(panel.updates, 1);
    let anchor = session.screen().anchor();
    let saved = fs::read(&position).unwrap();
    panel.record = card.size_path(&session);
    for (key, expected) in [
        (Middle, Change::Opened),
        (DOWN, Change::Redraw),
        (Middle, Change::Reflow),
    ] {
        assert_eq!(
            session.press(&mut frame, &mut panel, key).unwrap(),
            expected
        );
        assert_eq!(session.screen().anchor(), anchor);
    }
    assert_eq!(panel.updates, 4);
    assert_eq!(fs::read_to_string(panel.record).unwrap(), "25");
    assert_eq!(fs::read(&position).unwrap(), saved);
    assert!(!position.with_extension("bak").exists());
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
    assert_eq!(
        session.press(&mut frame, &mut display, UP).unwrap(),
        Change::None
    );
    assert_eq!(display.updates, 0);
    assert!(!path.exists());
    for _ in 0..3 {
        assert_eq!(
            session.press(&mut frame, &mut display, DOWN).unwrap(),
            Change::Turned
        );
    }
    let saved = session.reader().position();
    assert_eq!(saved.chapter, Some(1));
    assert_eq!(checksum(&frame), 0xa10f_631e);
    drop(session);
    fs::rename(file, card.0.join("renamed.epub")).unwrap();
    let mut session = card.open(&frame);
    assert_eq!(session.reader().position(), saved);
    render_screen(session.screen(), &mut frame).unwrap();
    assert_eq!(checksum(&frame), 0xa10f_631e);
    display.fail = true;
    assert!(session.press(&mut frame, &mut display, DOWN).is_err());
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
    session.press(&mut frame, &mut display, UP).unwrap();
    assert_eq!(
        card.open(&frame).reader().position(),
        session.reader().position()
    );
    fs::write(&path, "truncated").unwrap();
    assert_eq!(card.open(&frame).reader().position(), saved);
    fs::write(&path, "2:999:1").unwrap();
    assert!(card.open(&frame).reader().is_first());
}

// Directory order varies by filesystem. These targets are in one window.
fn focus_file(session: &mut Session<'_>, frame: &mut Frame, display: &mut Panel, name: &str) {
    let shelf = session.shelf().unwrap();
    let target = shelf
        .books()
        .iter()
        .position(|b| b.locations[0].ends_with(name))
        .unwrap();
    let key = if target < shelf.focus() { UP } else { DOWN };
    for _ in 0..target.abs_diff(shelf.focus()) {
        assert_eq!(session.press(frame, display, key).unwrap(), Change::Redraw);
    }
    assert_eq!(session.shelf().unwrap().focus(), target);
}

#[test]
fn renamed_book_wins_over_a_reused_filename_and_restores_its_own_passage() {
    let card = Card::new();
    let dir = card.0.join("Books");
    fs::create_dir(&dir).unwrap();
    let old = dir.join("original.epub");
    let new = dir.join("Marée nouvelle.epub");
    fs::write(&old, EPUB).unwrap();
    let mut frame = framebuffer().unwrap();
    let mut panel = Panel::default();
    let mut session = card.open(&frame);
    let id = session.reader().book_id().to_string();
    let record = card.0.join("Sinopia/last.id");
    let hint = card.0.join("Sinopia/last.txt");
    assert!(!record.exists());
    session.remember_book();
    assert_eq!(fs::read_to_string(&record).unwrap(), id);
    for key in [DOWN, DOWN, DOWN, Middle, DOWN, Middle] {
        session.press(&mut frame, &mut panel, key).unwrap();
    }
    let saved = session.screen().anchor();
    let page = checksum(&frame);
    drop(session);

    fs::rename(&old, &new).unwrap();
    write_other_book(&new, &old);
    let resumed = card.open(&frame);
    assert_eq!(resumed.path(), Some(new.as_path()));
    assert_eq!(resumed.screen().anchor(), saved);
    assert_eq!(resumed.screen().size(), 25);
    render_screen(resumed.screen(), &mut frame).unwrap();
    assert_eq!(checksum(&frame), page);
    assert_eq!(fs::read_to_string(&hint).unwrap(), "original.epub");
    resumed.remember_book();
    assert_eq!(fs::read_to_string(&hint).unwrap(), "Marée nouvelle.epub");
    assert!(!record.with_extension("bak").exists());
    drop(resumed);

    // A missing publication must not lend its position or size to its replacement.
    fs::remove_file(new).unwrap();
    let other = card.open(&frame);
    assert_eq!(other.path(), Some(old.as_path()));
    assert!(other.reader().is_first());
    assert_eq!(other.screen().size(), 24);
    other.remember_book();
    assert_eq!(
        fs::read_to_string(record.with_extension("bak")).unwrap(),
        id
    );
    assert_eq!(
        fs::read_to_string(record).unwrap(),
        other.reader().book_id().to_string()
    );
}

#[test]
fn boot_validates_legacy_hints_and_recovers_a_rotated_identity_across_windows() {
    let card = Card::new();
    let dir = card.0.join("Books");
    fs::create_dir(&dir).unwrap();
    for i in 0..12 {
        fs::write(dir.join(format!("{i}.epub")), b"broken").unwrap();
    }
    let files = sinopia_storage::library::EpubFiles::open(&dir)
        .unwrap()
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    fs::write(&files[11], EPUB).unwrap();
    write_other_book(&files[11], &files[0]);
    let frame = framebuffer().unwrap();
    let state = card.0.join("Sinopia");
    fs::create_dir(&state).unwrap();
    let hint = state.join("last.txt");
    let record = state.join("last.id");
    fs::write(&hint, files[11].file_name().unwrap().as_encoded_bytes()).unwrap();
    let legacy = card.open(&frame);
    assert_eq!(legacy.path(), Some(files[11].as_path()));
    assert!(!record.exists());
    legacy.remember_book();
    drop(legacy);
    fs::rename(&record, record.with_extension("bak")).unwrap();
    fs::write(record.with_extension("new"), "0000000000000000").unwrap();
    fs::write(&record, b"torn").unwrap();
    fs::write(&hint, files[0].file_name().unwrap().as_encoded_bytes()).unwrap();
    assert_eq!(card.open(&frame).path(), Some(files[11].as_path()));
    fs::remove_file(&hint).unwrap();
    assert_eq!(card.open(&frame).path(), Some(files[11].as_path()));

    // Neither a filename nor an ID from the card is a source of paths.
    fs::rename(&files[11], card.0.join("outside.epub")).unwrap();
    fs::write(&hint, "../outside.epub").unwrap();
    assert_eq!(card.open(&frame).path(), Some(files[0].as_path()));
    fs::write(record.with_extension("bak"), "../outside.epub").unwrap();
    assert_eq!(card.open(&frame).path(), Some(files[0].as_path()));
}

#[test]
fn library_opens_the_selected_book_and_restores_the_other_after_restart() {
    let card = Card::new();
    let dir = card.0.join("Books");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("invalid.epub"), b"not a zip").unwrap();
    fs::write(dir.join("._metadata.epub"), EPUB).unwrap();
    fs::write(dir.join("notes.txt"), "ignore").unwrap();
    fs::create_dir(dir.join("folder.epub")).unwrap();
    fs::write(dir.join("A.epub"), EPUB).unwrap();
    write_other_book(&dir.join("A.epub"), &dir.join("B.epub"));
    fs::create_dir(card.0.join("Sinopia")).unwrap();
    let hint = card.0.join("Sinopia/last.txt");
    fs::write(&hint, "A.epub").unwrap();
    let mut frame = framebuffer().unwrap();
    let mut display = Panel::default();
    let mut session = card.open(&frame);
    assert_eq!(session.path().unwrap(), dir.join("A.epub"));
    let first_id = session.reader().book_id();
    let record = card.0.join("Sinopia/last.id");
    session.remember_book();
    session.press(&mut frame, &mut display, DOWN).unwrap();
    let first_pos = session.reader().position();
    for key in [Middle, DOWN, Middle] {
        session.press(&mut frame, &mut display, key).unwrap();
    }
    let pixels = frame.pixels().as_ptr();
    let page = checksum(&frame);
    assert_eq!(
        session.press(&mut frame, &mut display, HoldMiddle).unwrap(),
        Change::Opened
    );
    assert_ne!(checksum(&frame), page);
    let shelf = session.shelf().unwrap();
    assert_eq!(shelf.books().len(), 3);
    assert_eq!(shelf.selected().unwrap().id, Some(first_id));
    assert_eq!(shelf.selected().unwrap().title, "The Tide Clock");
    assert_eq!(shelf.selected().unwrap().author, "Sinopia");
    focus_file(&mut session, &mut frame, &mut display, "invalid.epub");
    assert!(session.shelf().unwrap().selected().unwrap().id.is_none());
    let hidden = session.tools().totals();
    for key in [Button::Tools, Middle, HoldMiddle] {
        assert_eq!(
            session.press(&mut frame, &mut display, key).unwrap(),
            Change::Redraw
        );
        assert!(session.library_open());
        assert_eq!(session.tools().totals(), hidden);
        assert_eq!(session.screen().anchor(), first_pos);
    }
    assert_eq!(
        session.press(&mut frame, &mut display, Middle).unwrap(),
        Change::Redraw
    );
    assert!(session.library_open());
    assert_eq!(session.screen().anchor(), first_pos);
    assert_eq!(
        session.press(&mut frame, &mut display, HoldMiddle).unwrap(),
        Change::Closed
    );
    assert_eq!(checksum(&frame), page);
    session.press(&mut frame, &mut display, HoldMiddle).unwrap();
    focus_file(&mut session, &mut frame, &mut display, "B.epub");
    let first_totals = session.tools().totals();
    assert_eq!(first_totals.turns, 1);
    display.fail = true;
    assert!(session.press(&mut frame, &mut display, Middle).is_err());
    assert_eq!(session.tools().totals(), first_totals);
    assert_eq!(session.path().unwrap(), dir.join("A.epub"));
    assert_eq!(fs::read_to_string(&hint).unwrap(), "A.epub");
    assert_eq!(fs::read_to_string(&record).unwrap(), first_id.to_string());
    assert!(!record.with_extension("bak").exists());
    display.fail = false;
    assert_eq!(
        session.press(&mut frame, &mut display, Middle).unwrap(),
        Change::Closed
    );
    assert!(!session.library_open());
    assert_eq!(session.path().unwrap(), dir.join("B.epub"));
    assert_ne!(first_id, session.reader().book_id());
    assert_eq!(session.tools().totals().turns, 0);
    // A fresh book needs reading time or a turn to earn a session.
    assert_eq!(session.tools().totals().sessions, 0);
    assert_eq!(
        fs::read_to_string(&record).unwrap(),
        session.reader().book_id().to_string()
    );
    assert!(session.reader().is_first());
    assert_eq!(session.screen().size(), 24);
    assert!(!card.size_path(&session).exists());
    for key in [Middle, UP, Middle, DOWN] {
        session.press(&mut frame, &mut display, key).unwrap();
    }
    let second_pos = session.screen().anchor();
    assert_eq!(session.tools().totals().sessions, 1);
    assert_eq!(session.tools().totals().turns, 1);
    let second_page = checksum(&frame);
    assert_eq!(session.screen().size(), 23);
    assert_eq!(frame.pixels().as_ptr(), pixels);
    drop(session);
    let mut session = card.open(&frame);
    assert_eq!(session.path().unwrap(), dir.join("B.epub"));
    assert_eq!(session.screen().size(), 23);
    assert_eq!(session.screen().anchor(), second_pos);
    render_screen(session.screen(), &mut frame).unwrap();
    assert_eq!(checksum(&frame), second_page);
    session.press(&mut frame, &mut display, HoldMiddle).unwrap();
    assert_eq!(
        session.shelf().unwrap().selected().unwrap().id,
        Some(session.reader().book_id())
    );
    focus_file(&mut session, &mut frame, &mut display, "A.epub");
    session.press(&mut frame, &mut display, Middle).unwrap();
    assert_eq!(session.screen().size(), 25);
    assert_eq!(session.screen().anchor(), first_pos);
    assert_eq!(session.path().unwrap(), dir.join("A.epub"));
    assert_eq!(checksum(&frame), page);

    session.press(&mut frame, &mut display, HoldMiddle).unwrap();
    focus_file(&mut session, &mut frame, &mut display, "B.epub");
    session.press(&mut frame, &mut display, Middle).unwrap();
    assert_eq!(session.screen().size(), 23);
    assert_eq!(session.screen().anchor(), second_pos);
    assert_eq!(checksum(&frame), second_page);
}

#[test]
fn missing_books_and_unwritable_storage_do_not_disrupt_reading() {
    let card = Card::new();
    let mut frame = framebuffer().unwrap();
    let mut panel = Panel::default();
    fs::write(card.0.join("bad.epub"), b"bad").unwrap();
    let mut fallback = card.open(&frame);
    assert!(fallback.path().is_none());
    assert_eq!(
        fallback.press(&mut frame, &mut panel, DOWN).unwrap(),
        Change::Turned
    );
    for button in [Middle, DOWN, Middle] {
        fallback.press(&mut frame, &mut panel, button).unwrap();
    }
    assert_eq!(fallback.screen().size(), 25);
    assert!(!card.0.join("Sinopia").exists());

    fs::write(card.0.join("Sinopia"), b"unrelated file").unwrap();
    fs::write(card.0.join("readable.epub"), EPUB).unwrap();
    let mut book = card.open(&frame);
    assert!(book.path().is_some());
    book.remember_book();
    assert_eq!(
        book.press(&mut frame, &mut panel, DOWN).unwrap(),
        Change::Turned
    );
    for button in [Middle, UP, Middle] {
        book.press(&mut frame, &mut panel, button).unwrap();
    }
    assert_eq!(book.screen().size(), 23);
    assert_eq!(fs::read(card.0.join("Sinopia")).unwrap(), b"unrelated file");
}

#[test]
fn middle_key_distinguishes_taps_holds_and_chords() {
    let mut keys = Buttons::default();
    let mut sample = |middle, down, count| {
        (0..count)
            .filter_map(|_| keys.sample(false, middle, down))
            .collect::<Vec<_>>()
    };
    assert!(sample(true, false, 100).is_empty()); // Held at boot
    assert!(sample(false, false, 4).is_empty());
    assert!(sample(true, false, 3).is_empty());
    assert!(sample(false, false, 4).is_empty());
    assert!(sample(true, false, 10).is_empty());
    assert!(sample(false, false, 3).is_empty()); // Release bounce
    assert!(sample(true, false, 5).is_empty());
    assert_eq!(sample(false, false, 4), [Middle]);
    assert_eq!(sample(true, false, 300), [HoldMiddle]);
    assert!(sample(false, false, 4).is_empty()); // No trailing tap
    assert!(sample(true, false, 10).is_empty());
    assert!(sample(true, true, 8).is_empty());
    assert!(sample(true, false, 100).is_empty());
    assert!(sample(false, false, 4).is_empty());
}

#[test]
fn reflow_and_restart_keep_the_exact_anchor_until_the_next_turn() {
    let card = Card::new();
    fs::write(card.0.join("book.epub"), EPUB).unwrap();
    let mut frame = framebuffer().unwrap();
    let pixels = frame.pixels().as_ptr();
    let mut panel = Panel::default();
    let mut session = card.open(&frame);
    for _ in 0..3 {
        session.press(&mut frame, &mut panel, DOWN).unwrap();
    }
    let anchor = session.screen().anchor();
    assert_eq!(anchor.chapter, Some(1));
    assert!(anchor.byte_offset > 0);
    let page = checksum(&frame);
    let path = card
        .0
        .join(format!("Sinopia/{}.position", session.reader().book_id()));
    let saved = fs::read(&path).unwrap();
    let backup = path.with_extension("bak");
    let saved_backup = fs::read(&backup).unwrap();
    let size = card.size_path(&session);

    for (key, expected) in [
        (Middle, Change::Opened),
        (UP, Change::Redraw),
        (HoldMiddle, Change::Closed),
    ] {
        assert_eq!(
            session.press(&mut frame, &mut panel, key).unwrap(),
            expected
        );
        assert_eq!(session.screen().anchor(), anchor);
        assert_eq!(checksum(&frame) == page, expected == Change::Closed);
    }
    assert!(!size.exists());
    assert_eq!(session.screen().size(), 24);
    assert_eq!(
        session.press(&mut frame, &mut panel, Middle).unwrap(),
        Change::Opened
    );
    for size in 25..=28 {
        assert_eq!(
            session.press(&mut frame, &mut panel, DOWN).unwrap(),
            Change::Redraw
        );
        assert_eq!(session.screen().menu_size(), Some(size));
        assert_eq!(session.screen().size(), 24);
    }
    assert!(!size.exists());
    assert_eq!(
        session.press(&mut frame, &mut panel, Middle).unwrap(),
        Change::Reflow
    );
    assert_eq!(panel.updates, 12);
    assert_eq!(frame.pixels().as_ptr(), pixels);
    assert_eq!(fs::read(&path).unwrap(), saved);
    assert_eq!(fs::read(&backup).unwrap(), saved_backup);
    assert_eq!(session.screen().size(), 28);
    assert_eq!(session.screen().anchor(), anchor);
    assert_ne!(session.reader().position(), anchor);
    let reflowed = checksum(&frame);
    // Desktop export of The Tide Clock at 28 px, whole-book page 4.
    assert_eq!(reflowed, 0x3448_703c);
    drop(session);

    let renamed = card.0.join("renamed.epub");
    fs::rename(card.0.join("book.epub"), &renamed).unwrap();
    let mut resumed = card.open(&frame);
    assert_eq!(resumed.path(), Some(renamed.as_path()));
    assert_eq!(resumed.screen().size(), 28);
    assert_eq!(resumed.screen().anchor(), anchor);
    assert!(
        resumed
            .reader()
            .page_range()
            .contains(&(anchor.byte_offset as usize))
    );
    render_screen(resumed.screen(), &mut frame).unwrap();
    assert_eq!(checksum(&frame), reflowed);
    for button in [Middle, UP, UP, UP, UP, Middle] {
        resumed.press(&mut frame, &mut panel, button).unwrap();
    }
    assert_eq!(checksum(&frame), page);
    assert_eq!(resumed.screen().anchor(), anchor);
    assert_eq!(
        resumed.press(&mut frame, &mut panel, DOWN).unwrap(),
        Change::Turned
    );
    let next = resumed.screen().anchor();
    assert_ne!(next, anchor);
    drop(resumed);
    assert_eq!(card.open(&frame).screen().anchor(), next);
}

#[test]
fn per_book_size_recovers_via_backup_then_legacy_then_default() {
    let card = Card::new();
    fs::write(card.0.join("book.epub"), EPUB).unwrap();
    fs::create_dir(card.0.join("Sinopia")).unwrap();
    let legacy = card.0.join("Sinopia/size.txt");
    let mut frame = framebuffer().unwrap();
    let mut panel = Panel::default();
    let size = card.size_path(&card.open(&frame));
    fs::write(&legacy, "32").unwrap();
    assert_eq!(card.open(&frame).screen().size(), 32);
    assert!(!size.exists());
    fs::create_dir_all(size.parent().unwrap()).unwrap();
    fs::write(&size, "65535").unwrap();
    assert_eq!(card.open(&frame).screen().size(), 32);
    for (bound, key) in [(12, UP), (64, DOWN)] {
        fs::write(&size, bound.to_string()).unwrap();
        let mut session = card.open(&frame);
        assert_eq!(session.screen().size(), bound);
        session.press(&mut frame, &mut panel, Middle).unwrap();
        let updates = panel.updates;
        assert_eq!(
            session.press(&mut frame, &mut panel, key).unwrap(),
            Change::None
        );
        assert_eq!(panel.updates, updates);
        for row in 1..=3 {
            assert_eq!(
                session
                    .press(&mut frame, &mut panel, Button::Tools)
                    .unwrap(),
                Change::Redraw
            );
            assert_eq!(
                session.press(&mut frame, &mut panel, key).unwrap(),
                Change::Redraw
            );
            let (draft, focus) = session.screen().menu_draft().unwrap();
            assert_eq!(focus, row);
            assert_eq!(draft.style.font_size, bound);
        }
        assert_eq!(
            session.press(&mut frame, &mut panel, HoldMiddle).unwrap(),
            Change::Closed
        );
        assert_eq!(fs::read_to_string(&size).unwrap(), bound.to_string());
    }
    let mut session = card.open(&frame);
    for button in [Middle, UP, Middle] {
        session.press(&mut frame, &mut panel, button).unwrap();
    }
    assert_eq!(card.open(&frame).screen().size(), 63);
    let applied = session.screen().settings();
    for key in [Middle, UP, Button::Tools, DOWN, Button::Tools, DOWN] {
        session.press(&mut frame, &mut panel, key).unwrap();
    }
    assert_eq!(session.screen().menu_draft().unwrap().0.font, 1);
    panel.fail = true;
    assert!(session.press(&mut frame, &mut panel, Middle).is_err());
    drop(session);
    assert_eq!(card.open(&frame).screen().settings(), applied);
    let backup = size.with_extension("bak");
    assert_eq!(fs::read_to_string(&backup).unwrap(), "64");
    // Simulate a reset after the FAT rotation and before publishing the new size.
    fs::write(size.with_extension("new"), "62").unwrap();
    fs::remove_file(&backup).unwrap();
    fs::rename(&size, &backup).unwrap();
    assert_eq!(card.open(&frame).screen().size(), 63);
    fs::write(&size, "truncated").unwrap();
    assert_eq!(card.open(&frame).screen().size(), 63);
    fs::write(&backup, [0xff]).unwrap();
    assert_eq!(card.open(&frame).screen().size(), 32);
    assert_eq!(fs::read_to_string(&legacy).unwrap(), "32");
    fs::write(&legacy, "0").unwrap();
    assert_eq!(card.open(&frame).screen().size(), 24);
}

#[test]
fn resume_and_marks_follow_the_visible_window_and_stay_cached_during_redraws() {
    use sinopia_storage::library::marks::{self, Marks};

    let card = Card::new();
    for i in 0..7 {
        fs::write(card.0.join(format!("{i}.epub")), b"invalid").unwrap();
    }
    let files = sinopia_storage::library::EpubFiles::open(&card.0)
        .unwrap()
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    fs::write(&files[5], EPUB).unwrap();
    write_other_book(&files[5], &files[0]);
    let mut frame = framebuffer().unwrap();
    let pixels = frame.pixels().as_ptr();
    let mut panel = Panel::default();
    let mut session = card.open(&frame);
    assert_eq!(session.path(), Some(files[0].as_path()));
    for key in [HoldMiddle, DOWN, DOWN, DOWN, DOWN, DOWN] {
        session.press(&mut frame, &mut panel, key).unwrap();
    }
    let shelf = session.shelf().unwrap();
    assert_eq!((shelf.page_number(), shelf.focus()), (2, 0));
    let id = shelf.selected().unwrap().id.unwrap();
    let unmarked = checksum(&frame);
    let position = card.0.join(format!("Sinopia/{id}.position"));
    let backup = position.with_extension("bak");
    fs::create_dir_all(card.0.join("Sinopia")).unwrap();
    fs::write(&position, "broken").unwrap();
    session.press(&mut frame, &mut panel, UP).unwrap();
    assert_eq!(session.shelf().unwrap().page_number(), 1);

    // Only entering the second window should notice the recovered record.
    fs::write(&backup, "2:1:42").unwrap();
    session.press(&mut frame, &mut panel, DOWN).unwrap();
    let marked = checksum(&frame);
    assert_ne!(marked, unmarked);
    fs::remove_file(&backup).unwrap();
    for key in [DOWN, UP] {
        session.press(&mut frame, &mut panel, key).unwrap();
    }
    assert_eq!(checksum(&frame), marked);
    for key in [UP, DOWN] {
        session.press(&mut frame, &mut panel, key).unwrap();
    }
    assert_eq!(checksum(&frame), unmarked);
    marks::save(
        &card.0.join("Sinopia"),
        id,
        Marks {
            favourite: true,
            finished: false,
        },
    )
    .unwrap();
    for key in [DOWN, UP] {
        session.press(&mut frame, &mut panel, key).unwrap();
    }
    assert_eq!(checksum(&frame), unmarked);
    for key in [UP, DOWN] {
        session.press(&mut frame, &mut panel, key).unwrap();
    }
    assert_ne!(checksum(&frame), unmarked);
    assert_ne!(checksum(&frame), marked);
    assert_eq!(frame.pixels().as_ptr(), pixels);
    assert_eq!(fs::read_to_string(&position).unwrap(), "broken");
    assert!(!card.0.join("Sinopia/last.id").exists());
}

#[test]
fn library_window_boundaries_and_back_never_advance_the_book() {
    let card = Card::new();
    for i in 0..12 {
        fs::write(card.0.join(format!("{i}.epub")), b"invalid").unwrap();
    }
    // Set the first and last entries to valid EPUBs without changing directory order.
    let files = sinopia_storage::library::EpubFiles::open(&card.0)
        .unwrap()
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    fs::write(&files[0], EPUB).unwrap();
    fs::write(&files[11], EPUB).unwrap();
    let mut frame = framebuffer().unwrap();
    let mut panel = Panel::default();
    let mut session = card.open(&frame);
    for key in [Middle, DOWN, Middle] {
        session.press(&mut frame, &mut panel, key).unwrap();
    }
    session.press(&mut frame, &mut panel, DOWN).unwrap();
    let page = checksum(&frame);
    let saved = session.screen().anchor();
    session.press(&mut frame, &mut panel, HoldMiddle).unwrap();
    let updates = panel.updates;
    assert_eq!(
        session.press(&mut frame, &mut panel, UP).unwrap(),
        Change::None
    );
    assert_eq!(panel.updates, updates);
    for i in 1..12 {
        assert_eq!(
            session.press(&mut frame, &mut panel, DOWN).unwrap(),
            Change::Redraw
        );
        let shelf = session.shelf().unwrap();
        assert_eq!((shelf.page_number(), shelf.focus()), (i / 5 + 1, i % 5));
        assert!(shelf.books().len() <= 5);
    }
    assert_eq!(
        session.press(&mut frame, &mut panel, DOWN).unwrap(),
        Change::None
    );
    assert_eq!(panel.updates, updates + 11);
    for _ in 0..2 {
        session.press(&mut frame, &mut panel, UP).unwrap();
    }
    assert_eq!(session.shelf().unwrap().page_number(), 2);
    assert_eq!(session.shelf().unwrap().focus(), 4);
    session.press(&mut frame, &mut panel, HoldMiddle).unwrap();
    assert_eq!(checksum(&frame), page);
    assert_eq!(session.screen().anchor(), saved);
    session.press(&mut frame, &mut panel, HoldMiddle).unwrap();
    for _ in 0..11 {
        session.press(&mut frame, &mut panel, DOWN).unwrap();
    }
    session.press(&mut frame, &mut panel, Middle).unwrap();
    assert_eq!(session.path().unwrap(), files[11]);
    assert_eq!(session.screen().size(), 25);
    assert_eq!(session.screen().anchor(), saved);
    assert_eq!(checksum(&frame), page);
    drop(session);
    let mut resumed = card.open(&frame);
    resumed.press(&mut frame, &mut panel, HoldMiddle).unwrap();
    assert_eq!(resumed.shelf().unwrap().page_number(), 3);
    assert_eq!(resumed.shelf().unwrap().focus(), 1);
}

#[test]
fn empty_library_and_no_card_return_to_the_sample() {
    let card = Card::new();
    let mut frame = framebuffer().unwrap();
    let mut display = Panel::default();
    for root in [None, Some(card.0.as_path())] {
        let mut session = Session::open(root, &frame, |_| {}).unwrap();
        session.press(&mut frame, &mut display, DOWN).unwrap();
        let page = checksum(&frame);
        session.press(&mut frame, &mut display, HoldMiddle).unwrap();
        assert!(session.library_open());
        assert_ne!(checksum(&frame), page);
        for key in [UP, DOWN, Middle, Button::Tools] {
            assert_eq!(
                session.press(&mut frame, &mut display, key).unwrap(),
                Change::None
            );
        }
        session.press(&mut frame, &mut display, HoldMiddle).unwrap();
        assert_eq!(checksum(&frame), page);
        assert!(!session.library_open());
        for key in [Button::Tools, DOWN, DOWN, Middle] {
            session.press(&mut frame, &mut display, key).unwrap();
        }
        assert!(!session.tools().active());
        assert_eq!(session.tools().totals().turns, 1);
        assert_eq!(checksum(&frame), page);
    }
    assert!(!card.0.join("Sinopia").exists());
}
