//! Saved passages, highlight rendering and chapter shortcuts on a virtual X4.
#![cfg(all(feature = "sdcard", not(target_os = "espidf")))]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use sinopia_core::{Display, Frame, Input as Page, touch::Gesture};
use sinopia_esp32::{
    checksum,
    waveshare::Button,
    x4::{
        Event,
        daily::{Host, Input, Reader},
    },
};
use std::{fs, io, path::Path};

struct Offline;

impl Host for Offline {
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }

    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}

#[derive(Default)]
struct Panel(u32, bool);

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        if core::mem::take(&mut self.1) {
            return Err(io::Error::other("refresh rejected"));
        }
        self.0 = checksum(frame);
        Ok(())
    }
}

const SELECT: Input = Input::Reader(Event::Button(Button::Middle));
const NEXT: Input = Input::Reader(Event::Button(Button::Page(Page::Next)));
fn tap(x: u16, y: u16) -> Input {
    Input::Reader(Event::Touch(Gesture::Tap(x, y)))
}

fn boot<'a>(root: &'a Path, panel: &mut Panel) -> Reader<'a> {
    let mut reader = Reader::open(root, &mut Offline).unwrap();
    reader.start(panel).unwrap();
    reader
}

fn send(reader: &mut Reader<'_>, panel: &mut Panel, input: Input) {
    assert!(!reader.step(panel, input, &mut Offline).unwrap());
}

use sinopia_device::annotations::Marks;

fn run(r: &mut Reader<'_>, p: &mut Panel, seq: &[Input]) {
    for &e in seq {
        send(r, p, e);
    }
}
fn stored(root: &Path, r: &Reader<'_>) -> Marks {
    Marks::load(&root.join("Sinopia"), r.app().session().reader().book_id()).unwrap()
}

#[test]
fn bookmark_highlight_reflow_restart_jump_and_remove() {
    let card = card::Card::new();
    let root = &card.0;
    fs::write(root.join("clock.epub"), card::EPUB).unwrap();
    let mut panel = Panel::default();
    let mut r = boot(root, &mut panel);
    run(&mut r, &mut panel, &[SELECT, SELECT, NEXT]);
    assert!(r.reading());
    let before = panel.0;
    let pos = r.app().session().displayed().unwrap();
    let turns = r.app().session().tools().totals().turns;
    // Page keys alone reach Bookmarks and can extend the selection.
    run(&mut r, &mut panel, &[SELECT, NEXT, SELECT, SELECT]);
    assert_eq!(stored(root, &r).entries()[0].start, pos);
    assert_eq!(before, panel.0);
    run(
        &mut r,
        &mut panel,
        &[SELECT, NEXT, SELECT, NEXT, SELECT, SELECT, NEXT, SELECT],
    );
    assert!(r.reading());
    let ink = panel.0;
    assert_ne!(before, ink);
    let saved = stored(root, &r);
    assert_eq!(saved.entries().len(), 2);
    let highlight = saved.entries().iter().find(|m| m.end.is_some()).unwrap();
    assert!(highlight.excerpt.split_whitespace().count() >= 2);
    assert_eq!(r.app().session().tools().totals().turns, turns);
    assert!(r.step(&mut panel, Input::Sleep, &mut Offline).unwrap());
    drop(r);
    let mut r = boot(root, &mut panel);
    assert_eq!(panel.0, ink);
    // Reflow and turn away before jumping back through the saved list.
    run(
        &mut r,
        &mut panel,
        &[SELECT, tap(388, 475), tap(420, 224), tap(340, 748), NEXT],
    );
    let count = r.app().session().tools().totals().turns;
    let marks = tap(240, 475);
    let list = tap(383, 218); // Highlights only
    let first = tap(240, 307);

    run(
        &mut r,
        &mut panel,
        &[SELECT, marks, list, first, tap(240, 404)],
    );
    assert!(r.reading());
    assert_eq!(r.app().session().displayed(), Some(highlight.start));
    assert_eq!(r.app().session().tools().totals().turns, count);
    let highlighted = panel.0;
    let remove = tap(240, 491);
    run(
        &mut r,
        &mut panel,
        &[SELECT, marks, list, first, remove, SELECT],
    );
    assert_eq!(stored(root, &r).entries().len(), 2, "default is Cancel");
    send(&mut r, &mut panel, remove);
    panel.1 = true;
    assert!(r.step(&mut panel, remove, &mut Offline).is_err());
    assert_eq!(stored(root, &r).entries().len(), 1);
    send(&mut r, &mut panel, remove); // retry on the stale screen is harmless
    send(&mut r, &mut panel, SELECT);
    assert!(r.reading());
    assert_ne!(panel.0, highlighted);
    assert_eq!(stored(root, &r).entries().len(), 1);
    run(
        &mut r,
        &mut panel,
        &[SELECT, marks, tap(240, 218), first, tap(240, 404)],
    );
    assert_eq!(r.app().session().displayed(), Some(pos));
    assert_eq!(r.app().session().tools().totals().turns, count);
}

#[test]
fn touch_selection_and_footer_shortcuts_are_independent_of_page_turns() {
    let card = card::Card::new();
    let root = &card.0;
    fs::write(root.join("clock.epub"), card::EPUB).unwrap();
    let mut p = Panel::default();
    let mut r = boot(root, &mut p);
    run(&mut r, &mut p, &[SELECT, SELECT]);
    let text = r.app().session().reader();
    let mut hits = (0..740)
        .step_by(6)
        .flat_map(|y| (12..459).step_by(5).map(move |x| (x, y)))
        .filter_map(|(x, y)| {
            let i = text.page_byte_at(x, y)?;
            text.page_text()
                .get(i..)?
                .chars()
                .next()?
                .is_alphabetic()
                .then_some((i, tap(x, y)))
        });
    let (i, a) = hits.next().unwrap();
    let (_, b) = hits.find(|(j, _)| *j > i + 17).unwrap();
    drop(hits);
    let select = [SELECT, tap(240, 475), tap(350, 135), a, b];
    run(&mut r, &mut p, &select);
    send(&mut r, &mut p, tap(70, 775));
    send(&mut r, &mut p, tap(75, 44));
    assert!(stored(root, &r).entries().is_empty());
    run(&mut r, &mut p, &select);
    send(&mut r, &mut p, tap(360, 774)); // extend end
    send(&mut r, &mut p, tap(435, 774));
    assert!(r.reading());
    let m = stored(root, &r);
    assert!(m.entries()[0].excerpt.len() > 17);
    let footer = tap(45, 776);
    assert!(!r.is_page_turn(footer));
    let initial = r.app().session().reader().chapter_index().unwrap();
    run(&mut r, &mut p, &[footer, tap(240, 578)]);
    assert_eq!(
        r.app().session().reader().chapter_index(),
        Some(initial + 1)
    );
    run(&mut r, &mut p, &[footer, tap(240, 404)]);
    assert_eq!(r.app().session().reader().chapter_index(), Some(initial));
    assert_eq!(r.app().session().tools().totals().turns, 0);
}

#[test]
fn definition_to_highlight_cancel_and_save_preserves_word_and_anchor() {
    let card = card::Card::new();
    let root = &card.0;
    fs::write(root.join("clock.epub"), card::EPUB).unwrap();
    let state = root.join("Sinopia");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("dictionary.ifo"),"StarDict's dict ifo file\nversion=3.0.0\nbookname=Marine\nwordcount=1\nidxfilesize=14\nsametypesequence=m\n").unwrap();
    fs::write(state.join("dictionary.idx"), b"green\0\0\0\0\0\0\0\0\x05").unwrap();
    fs::write(state.join("dictionary.dict"), b"Color").unwrap();
    let mut p = Panel::default();
    let mut r = boot(root, &mut p);
    run(&mut r, &mut p, &[SELECT, SELECT, NEXT]);
    let anchor = r.app().session().displayed();
    let pixels = p.0;
    let lookup = Input::Reader(Event::Touch(Gesture::Hold(110, 50)));
    for done in [tap(40, 774), tap(433, 774)] {
        run(&mut r, &mut p, &[lookup, tap(240, 750), done]);
        assert!(r.reading());
        assert_eq!(r.app().session().displayed(), anchor);
        assert_eq!(r.app().session().tools().totals().turns, 1);
        if done == tap(40, 774) {
            assert_eq!(p.0, pixels);
            assert!(stored(root, &r).entries().is_empty());
        }
    }
    assert_eq!(stored(root, &r).entries()[0].excerpt, "Green");
    assert_ne!(p.0, pixels);
}
