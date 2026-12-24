//! Daily Find over mounted, disposable host cards. Exercise the same touch
//! and page-key paths as the reader, including Home over a pending scan.
#![cfg(feature = "sdcard")]
#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use card::{Card, EPUB, another_epub, rewrite_epub};
use sinopia_core::{
    Display, Frame, Input,
    touch::Gesture::{Hold, Tap},
};
use sinopia_esp32::{
    checksum,
    waveshare::Button::{HoldMiddle, Middle, Page, Tools},
    x4::{
        Event::{Button, Touch},
        daily::{
            Host, Input as Action,
            Input::{Home, Reader as EventInput},
            Reader,
        },
    },
};
use std::{fs, io, path::PathBuf};

struct Board;
impl Host for Board {
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}

#[derive(Default)]
struct Panel {
    visible: u32,
    reject: bool,
}
impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!(frame.pixels().len(), 48_000);
        if self.reject {
            return Err(io::Error::other("panel rejected"));
        }
        self.visible = checksum(frame);
        Ok(())
    }
}

const fn tap(x: u16, y: u16) -> Action {
    EventInput(Touch(Tap(x, y)))
}
const FIND: Action = tap(240, 764);
const NEXT: Action = EventInput(Button(Page(Input::Next)));
const SELECT: Action = EventInput(Button(Middle));
const CHORD: Action = EventInput(Button(Tools));
const BACK: Action = EventInput(Button(HoldMiddle));
const LIBRARY: Action = tap(80, 640);
const PAGE: Action = tap(400, 764);

impl Panel {
    fn boot<'a>(&mut self, card: &'a Card) -> Reader<'a> {
        let mut reader = Reader::open(&card.0, &mut Board).unwrap();
        reader.start(self).unwrap();
        reader
    }
    fn press(&mut self, reader: &mut Reader<'_>, actions: &[Action]) {
        for &event in actions {
            assert!(!reader.step(self, event, &mut Board).unwrap());
        }
    }
}

fn selected(reader: &Reader<'_>) -> PathBuf {
    reader
        .app()
        .session()
        .shelf()
        .unwrap()
        .selected()
        .unwrap()
        .locations[0]
        .clone()
}

fn books() -> Card {
    let card = Card::new();
    fs::create_dir_all(card.0.join("Books/Author")).unwrap();
    let first = card.0.join("Books/start.epub");
    fs::write(&first, EPUB).unwrap();
    for i in 1..6 {
        rewrite_epub(
            &first,
            &card.0.join(format!("Books/{i}.epub")),
            "The Tide Clock",
            &format!("Book {i}"),
        );
    }
    another_epub(&first, &card.0.join("Books/Author/start.epub"));
    card
}

#[test]
fn marked_book_across_windows_and_folders_cancel_wrap_and_resume() {
    let card = books();
    let mut panel = Panel::default();
    let mut r = panel.boot(&card);
    panel.press(&mut r, &[LIBRARY, NEXT]);
    let first = selected(&r);
    panel.press(&mut r, &[PAGE, PAGE]);
    let target = selected(&r);
    assert_eq!(target, card.0.join("Books/Author/start.epub"));
    // A held row still opens its existing nine book actions directly.
    panel.press(&mut r, &[EventInput(Touch(Hold(200, 120))), tap(240, 208)]);
    assert!(!r.app().session().shelf_actions_open());
    panel.press(&mut r, &[tap(80, 764), tap(80, 764)]);
    assert_ne!(selected(&r), first);
    // Returning from an adjacent folder selects the last row, so explicitly
    // focus the second book by opening and returning to it.
    panel.press(&mut r, &[tap(240, 250), NEXT, Home, LIBRARY]);
    assert_eq!(selected(&r), first);
    let saved = r.app().session().displayed().unwrap();
    let shelf = panel.visible;
    panel.press(&mut r, &[FIND, tap(240, 304)]);
    assert!(r.app().session().shelf_actions_open());
    let scan = panel.visible;
    panel.press(&mut r, &[PAGE, tap(20, 20), NEXT]);
    assert_eq!(panel.visible, scan);
    assert_eq!(selected(&r), first);
    panel.press(&mut r, &[tap(240, 472)]);
    assert_eq!(panel.visible, shelf);
    panel.press(&mut r, &[CHORD, SELECT, SELECT]);
    assert!(!r.app().session().shelf_actions_open());
    assert_eq!(selected(&r), target);
    assert_eq!(r.app().session().path(), Some(first.as_path()));
    assert_eq!(r.app().session().displayed(), Some(saved));
    // Across the end of the folder list, the current book is a recent hit.
    panel.press(&mut r, &[FIND, tap(240, 448)]);
    assert_eq!(selected(&r), first);
    panel.press(&mut r, &[FIND, tap(240, 304), Home, SELECT]);
    assert!(r.reading());
    assert_eq!(r.app().session().displayed(), Some(saved));
    assert_eq!(r.app().session().tools().totals().turns, 1);
}

#[test]
fn only_acknowledged_selections_become_recent_and_identity_survives_moves() {
    let card = Card::new();
    let a = card.0.join("Books/clock.epub");
    let b = card.0.join("other.epub");
    fs::create_dir(card.0.join("Books")).unwrap();
    fs::write(&a, EPUB).unwrap();
    another_epub(&a, &b);
    let record = card.0.join("Sinopia/recent.ids");
    let mut panel = Panel::default();
    let mut r = panel.boot(&card);
    panel.press(&mut r, &[LIBRARY, FIND, tap(240, 448)]);
    assert!(!record.exists());
    panel.reject = true;
    assert!(r.step(&mut panel, SELECT, &mut Board).is_err());
    assert!(!record.exists());
    drop(r);
    panel.reject = false;
    let mut r = panel.boot(&card);
    panel.press(&mut r, &[LIBRARY, SELECT]);
    let first = r.app().session().reader().book_id();
    panel.press(&mut r, &[Home, LIBRARY, NEXT, SELECT, NEXT]);
    let second = r.app().session().reader().book_id();
    let saved = r.app().session().displayed();
    assert_ne!(first, second);
    assert_eq!(
        fs::read_to_string(&record).unwrap(),
        format!("{second}{first}")
    );
    drop(r);

    let moved = card.0.join("Library/Writer/renamed.epub");
    fs::create_dir_all(moved.parent().unwrap()).unwrap();
    fs::rename(&a, &moved).unwrap();
    let mut r = panel.boot(&card);
    assert_eq!(r.app().session().displayed(), saved);
    panel.press(&mut r, &[Home, LIBRARY, CHORD, NEXT, NEXT, NEXT, SELECT]);
    assert_eq!(selected(&r), moved);
    assert_eq!(
        fs::read_to_string(&record).unwrap(),
        format!("{second}{first}")
    );
    panel.press(&mut r, &[SELECT]);
    assert_eq!(
        fs::read_to_string(&record).unwrap(),
        format!("{first}{second}")
    );
    assert_eq!(
        fs::read_to_string(record.with_extension("bak")).unwrap(),
        format!("{second}{first}")
    );
}

#[test]
fn missing_folder_and_no_match_leave_focus_and_retained_window_usable() {
    let card = books();
    let mut panel = Panel::default();
    let mut r = panel.boot(&card);
    panel.press(&mut r, &[LIBRARY, PAGE]);
    let origin = selected(&r);
    // Search another folder and wrap through page one, never rechecking
    // page two or opening an unmarked book.
    panel.press(&mut r, &[CHORD, NEXT, SELECT, SELECT]);
    assert!(!r.app().session().shelf_actions_open());
    assert_eq!(selected(&r), origin);
    assert!(!card.0.join("Sinopia").exists());
    panel.press(&mut r, &[tap(80, 764), NEXT]);
    let second = selected(&r);
    let before = panel.visible;
    panel.press(&mut r, &[CHORD, SELECT]);
    fs::rename(card.0.join("Books"), card.0.join("away")).unwrap();
    panel.press(&mut r, &[BACK]);
    assert_eq!(panel.visible, before);
    panel.press(&mut r, &[CHORD, SELECT]);
    if r.app().session().shelf_actions_open() {
        panel.press(&mut r, &[SELECT]);
    }
    assert_eq!(selected(&r), second);
    assert!(!r.app().session().shelf_actions_open());
    assert!(!card.0.join("Sinopia").exists());
}

#[test]
fn recent_cap_and_backup_do_not_displace_the_current_passage() {
    let card = books();
    let mut panel = Panel::default();
    let mut r = panel.boot(&card);
    panel.press(&mut r, &[LIBRARY]);
    let ids: Vec<_> = r
        .app()
        .session()
        .shelf()
        .unwrap()
        .books()
        .iter()
        .map(|b| b.id.unwrap().to_string())
        .collect();
    for i in 0..5 {
        panel.press(&mut r, &[tap(240, 120 + i * 124), Home, LIBRARY]);
    }
    let path = card.0.join("Sinopia/recent.ids");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        ids[1..].iter().rev().cloned().collect::<String>()
    );
    // An interrupted rotation can leave a corrupt primary. Use the preceding
    // committed four plus the retained ID, without trusting staging.
    fs::write(&path, "bad").unwrap();
    fs::write(path.with_extension("new"), &ids[0]).unwrap();
    panel.press(&mut r, &[FIND, tap(240, 448), SELECT]);
    let session = r.app().session();
    assert_eq!(session.shelf().unwrap().focus(), 1);
    assert_eq!(session.reader().book_id().to_string(), ids[4]);
    assert_eq!(fs::read_to_string(path).unwrap(), "bad");
}
