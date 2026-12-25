//! Exercise the same mounted root shelf and presentation boundary as X4.
mod restore_sync;

#[allow(dead_code)]
mod card {
    use crate as sinopia_esp32;
    use std::format;
    include!("../../tests/support/card.rs");
}

use super::{Session, three_button_labels};
use crate::{
    checksum,
    waveshare::Button::{self, HoldMiddle, Middle, Page},
    x4::{App, SHELF_LABELS},
};
use card::{Card, EPUB, another_epub};
use sinopia_core::{Display, Frame, Input};
use sinopia_reader::Limits;
use sinopia_storage::record;
use std::{format, fs, io, path::Path, string::ToString};

const NEXT: Button = Page(Input::Next);

#[derive(Default)]
struct Panel {
    reject: bool,
    crc: u32,
}

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        if self.reject {
            return Err(io::Error::other("refresh rejected"));
        }
        self.crc = checksum(frame);
        Ok(())
    }
}

fn fixture() -> (Card, Frame, Panel) {
    let card = Card::new();
    fs::write(card.0.join("clock.epub"), EPUB).unwrap();
    (
        card,
        Limits::embedded().frame(480, 800).unwrap(),
        Panel::default(),
    )
}

fn shelf<'a>(root: &'a Path, frame: &mut Frame, panel: &mut Panel) -> Session<'a> {
    let mut session = Session::mounted(root, frame, three_button_labels).unwrap();
    assert!(session.path().is_none());
    session
        .present_library(frame, panel, &SHELF_LABELS)
        .unwrap();
    session
}

fn press(session: &mut Session<'_>, frame: &mut Frame, panel: &mut Panel, keys: &[Button]) {
    for &key in keys {
        session
            .press_with_shelf_labels(frame, panel, key, &SHELF_LABELS)
            .unwrap();
    }
}

#[test]
fn checkpoint_skips_empty_state_and_repairs_only_the_selected_identity() {
    let (card, mut frame, mut panel) = fixture();
    let state = card.0.join("Sinopia");
    let mut session = shelf(&card.0, &mut frame, &mut panel);
    session.suspend_reading();
    session.checkpoint().unwrap();
    assert!(!state.exists());
    session.resume_reading();

    // Block selection publication, then let the hint fail separately.
    fs::create_dir_all(state.join("last.new")).unwrap();
    press(&mut session, &mut frame, &mut panel, &[Middle]);
    let id = session.reader().book_id().to_string();
    session.suspend_reading();
    assert!(session.checkpoint().is_err());
    fs::remove_dir(state.join("last.new")).unwrap();
    fs::create_dir(state.join("last.txt")).unwrap();
    assert!(session.checkpoint().is_err());
    assert_eq!(fs::read_to_string(state.join("last.id")).unwrap(), id);
    fs::remove_dir(state.join("last.txt")).unwrap();
    session.checkpoint().unwrap();
    assert_eq!(
        fs::read_to_string(state.join("last.txt")).unwrap(),
        "clock.epub"
    );
    session.checkpoint().unwrap();
    assert!(!state.join("last.bak").exists());
    assert!(!state.join(format!("{id}.position")).exists());
    assert!(!state.join("sizes").exists());
    drop(session);

    // Cold restore alone is not a presentation.
    let mut cold = Session::mounted(&card.0, &frame, three_button_labels).unwrap();
    assert!(cold.path().is_some());
    fs::remove_file(state.join("last.id")).unwrap();
    cold.checkpoint().unwrap();
    assert!(!state.join("last.id").exists());
}

#[test]
fn partial_saves_retry_independently_without_rotating_good_records() {
    let (card, mut frame, mut panel) = fixture();
    let state = card.0.join("Sinopia");
    let mut session = shelf(&card.0, &mut frame, &mut panel);
    press(&mut session, &mut frame, &mut panel, &[Middle, NEXT]);
    let id = session.reader().book_id();
    let first = record::encode(session.displayed().unwrap());
    let position = state.join(format!("{id}.position"));
    let size = state.join(format!("sizes/{id}.txt"));
    let style = state.join(format!("typography/{id}.txt"));
    fs::create_dir(position.with_extension("new")).unwrap();
    fs::create_dir_all(style.with_extension("new")).unwrap();
    press(
        &mut session,
        &mut frame,
        &mut panel,
        &[NEXT, Middle, NEXT, Middle],
    );
    let anchor = session.displayed().unwrap();
    let page = panel.crc;
    assert_ne!(record::encode(anchor), first);
    assert_eq!(fs::read_to_string(&size).unwrap(), "25");
    assert!(!style.exists());
    assert_eq!(fs::read_to_string(&position).unwrap(), first);

    press(&mut session, &mut frame, &mut panel, &[HoldMiddle]);
    session.suspend_reading();
    assert!(session.checkpoint().is_err());
    fs::remove_dir(position.with_extension("new")).unwrap();
    assert!(session.checkpoint().is_err());
    assert_eq!(
        fs::read_to_string(&position).unwrap(),
        record::encode(anchor)
    );
    fs::remove_dir(style.with_extension("new")).unwrap();
    session.checkpoint().unwrap();
    assert!(style.is_file());
    session.checkpoint().unwrap();
    assert!(!size.with_extension("bak").exists());
    assert!(!style.with_extension("bak").exists());
    assert_eq!(
        fs::read_to_string(position.with_extension("bak")).unwrap(),
        first
    );
    drop(session);

    let mut app = App::open(&card.0, frame).unwrap();
    app.start(&mut panel).unwrap();
    assert_eq!(app.session().displayed(), Some(anchor));
    assert_eq!(app.session().screen().size(), 25);
    assert_eq!(panel.crc, page);
}

#[test]
fn rejected_frames_never_replace_pending_acknowledged_values() {
    for reject_type in [false, true] {
        let (card, mut frame, mut panel) = fixture();
        let state = card.0.join("Sinopia");
        let mut session = shelf(&card.0, &mut frame, &mut panel);
        press(&mut session, &mut frame, &mut panel, &[Middle]);
        let id = session.reader().book_id();
        let position = state.join(format!("{id}.position"));
        let size = state.join(format!("sizes/{id}.txt"));
        fs::create_dir(position.with_extension("new")).unwrap();
        fs::create_dir_all(size.with_extension("new")).unwrap();
        press(
            &mut session,
            &mut frame,
            &mut panel,
            &[NEXT, Middle, NEXT, Middle],
        );
        let anchor = session.displayed().unwrap();
        let reject = if reject_type {
            press(&mut session, &mut frame, &mut panel, &[Middle, NEXT]);
            Middle
        } else {
            NEXT
        };
        panel.reject = true;
        assert!(session.press(&mut frame, &mut panel, reject).is_err());
        if reject_type {
            assert_eq!(session.screen().size(), 26);
        } else {
            assert_ne!(session.screen().anchor(), anchor);
        }
        fs::remove_dir(position.with_extension("new")).unwrap();
        fs::remove_dir(size.with_extension("new")).unwrap();
        session.suspend_reading();
        session.checkpoint().unwrap();
        assert_eq!(fs::read_to_string(&size).unwrap(), "25");
        assert_eq!(
            fs::read_to_string(&position).unwrap(),
            record::encode(anchor)
        );
    }
}

#[test]
fn successful_book_switch_does_not_transfer_pending_saves() {
    let (card, mut frame, mut panel) = fixture();
    another_epub(&card.0.join("clock.epub"), &card.0.join("second.epub"));
    let mut session = shelf(&card.0, &mut frame, &mut panel);
    press(&mut session, &mut frame, &mut panel, &[Middle]);
    let id = session.reader().book_id();
    let state = card.0.join("Sinopia");
    fs::create_dir(state.join(format!("{id}.new"))).unwrap();
    fs::create_dir_all(state.join(format!("sizes/{id}.new"))).unwrap();
    press(
        &mut session,
        &mut frame,
        &mut panel,
        &[NEXT, Middle, NEXT, Middle, HoldMiddle, NEXT, Middle],
    );
    let other = session.reader().book_id();
    assert_ne!(other, id);
    session.suspend_reading();
    session.checkpoint().unwrap();
    assert_eq!(
        fs::read_to_string(state.join("last.id")).unwrap(),
        other.to_string()
    );
    assert!(!state.join(format!("{other}.position")).exists());
    assert!(!state.join(format!("sizes/{other}.txt")).exists());
}

#[cfg(unix)]
#[test]
fn checkpoint_rejects_a_redirected_state_tree() {
    let (card, mut frame, mut panel) = fixture();
    let mut session = shelf(&card.0, &mut frame, &mut panel);
    press(&mut session, &mut frame, &mut panel, &[Middle]);
    let state = card.0.join("Sinopia");
    let id = session.reader().book_id();
    fs::create_dir(state.join(format!("{id}.new"))).unwrap();
    press(&mut session, &mut frame, &mut panel, &[NEXT]);
    session.suspend_reading();
    let other = Card::new();
    fs::rename(&state, card.0.join("held")).unwrap();
    std::os::unix::fs::symlink(&other.0, &state).unwrap();
    assert!(session.checkpoint().is_err());
    assert_eq!(fs::read_dir(&other.0).unwrap().count(), 0);
    fs::remove_file(&state).unwrap();
}

#[test]
fn newer_successful_writes_supersede_failed_saves() {
    let (card, mut frame, mut panel) = fixture();
    let state = card.0.join("Sinopia");
    let mut session = shelf(&card.0, &mut frame, &mut panel);
    press(&mut session, &mut frame, &mut panel, &[Middle]);
    let id = session.reader().book_id();
    let position = state.join(format!("{id}.position"));
    let size = state.join(format!("sizes/{id}.txt"));
    let style = state.join(format!("typography/{id}.txt"));
    fs::create_dir(position.with_extension("new")).unwrap();
    fs::create_dir_all(size.with_extension("new")).unwrap();
    press(
        &mut session,
        &mut frame,
        &mut panel,
        &[NEXT, Middle, NEXT, Middle],
    );
    fs::remove_dir(position.with_extension("new")).unwrap();
    fs::remove_dir(size.with_extension("new")).unwrap();
    press(
        &mut session,
        &mut frame,
        &mut panel,
        &[NEXT, Middle, NEXT, Middle],
    );
    let saved = record::encode(session.displayed().unwrap());

    // If checkpoint attempts even an identical write it will fail on staging.
    for path in [&position, &size, &style, &state.join("last.id")] {
        fs::create_dir(path.with_extension("new")).unwrap();
    }
    session.suspend_reading();
    session.checkpoint().unwrap();
    assert_eq!(fs::read_to_string(position).unwrap(), saved);
    assert_eq!(fs::read_to_string(size).unwrap(), "26");
}
