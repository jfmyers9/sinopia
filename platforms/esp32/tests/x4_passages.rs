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
    fs::write(state.join("dictionary.ifo"),"StarDict's dict ifo file\nversion=3.0.0\nbookname=Marine\nwordcount=2\nidxfilesize=33\nsametypesequence=m\n").unwrap();
    fs::write(
        state.join("dictionary.idx"),
        b"green\0\0\0\0\0\0\0\0\x05green buoy\0\0\0\0\x05\0\0\0\x06",
    )
    .unwrap();
    fs::write(state.join("dictionary.dict"), b"ColorMarker").unwrap();
    let mut p = Panel::default();
    let mut r = boot(root, &mut p);
    run(&mut r, &mut p, &[SELECT, SELECT, NEXT]);
    let anchor = r.app().session().displayed();
    let pixels = p.0;
    let lookup = Input::Reader(Event::Touch(Gesture::Hold(110, 50)));
    for done in [tap(350, 120), tap(200, 120)] {
        run(&mut r, &mut p, &[lookup, tap(75, 120), tap(240, 750), done]);
        assert!(r.reading());
        assert_eq!(r.app().session().displayed(), anchor);
        assert_eq!(r.app().session().tools().totals().turns, 1);
        if done == tap(350, 120) {
            assert_eq!(p.0, pixels);
            assert!(stored(root, &r).entries().is_empty());
        }
    }
    assert_eq!(stored(root, &r).entries()[0].excerpt, "Green");
    assert_ne!(p.0, pixels);
    // Multiword lookup must carry the full phrase back to the toolbar.
    run(&mut r, &mut p, &[lookup, NEXT, tap(75, 120), tap(240, 750)]);
    assert!(r.selecting());
    send(&mut r, &mut p, tap(200, 120));
    assert!(r.reading());
    assert!(
        stored(root, &r)
            .entries()
            .iter()
            .any(|m| m.excerpt == "Green Buoy")
    );
    assert_eq!(r.app().session().displayed(), anchor);
}

#[test]
fn floating_toolbar_both_handles_keys_cancel_rejected_refresh_and_save() {
    let card = card::Card::new();
    let root = &card.0;
    fs::write(root.join("clock.epub"), card::EPUB).unwrap();
    let mut panel = Panel::default();
    let mut r = boot(root, &mut panel);
    run(&mut r, &mut panel, &[SELECT, SELECT, NEXT]);
    let page = panel.0;
    let anchor = r.app().session().displayed();
    let hold = Input::Reader(Event::Touch(Gesture::Hold(110, 50)));
    let previous = Input::Reader(Event::Button(Button::Page(Page::Previous)));
    let drag = |a, b| Input::Reader(Event::Drag(a, b));
    panel.1 = true;
    assert!(r.step(&mut panel, hold, &mut Offline).is_err());
    assert!(r.reading());
    send(&mut r, &mut panel, hold);
    assert!(r.selecting());
    let word = panel.0;
    assert_ne!(word, page);
    assert!(!r.is_page_turn(NEXT));
    // A diagonal motion away from the handles never turns the page.
    send(&mut r, &mut panel, drag((330, 320), (55, 550)));
    assert_eq!(panel.0, word);
    // A rejected redraw must not move either the hit targets or the selection.
    panel.1 = true;
    assert!(
        r.step(&mut panel, drag((170, 65), (184, 185)), &mut Offline)
            .is_err()
    );
    assert_eq!(panel.0, word);
    send(&mut r, &mut panel, tap(350, 120));
    assert!(r.reading());
    assert_eq!(panel.0, page);
    assert!(stored(root, &r).entries().is_empty());
    // Select The Green Buoy, contract the start and the end independently.
    run(
        &mut r,
        &mut panel,
        &[
            hold,
            drag((170, 65), (225, 50)),
            drag((86, 30), (45, 50)),
            NEXT,
            tap(248, 65),
            previous,
        ],
    );
    assert_eq!(panel.0, word);
    run(&mut r, &mut panel, &[NEXT, tap(216, 120)]);
    let marks = stored(root, &r);
    assert_eq!(marks.entries().len(), 1);
    let mark = &marks.entries()[0];
    assert_eq!(mark.excerpt, "Green Buoy");
    assert_eq!(mark.start.byte_offset, anchor.unwrap().byte_offset + 4);
    assert_eq!(mark.end, Some(mark.start.byte_offset + 10));
    let saved_page = panel.0;
    assert_ne!(saved_page, page);
    // Drag across lines. The toolbar follows the far edge below the range.
    run(
        &mut r,
        &mut panel,
        &[hold, drag((170, 65), (184, 185)), tap(350, 245)],
    );
    assert_eq!(panel.0, saved_page);
    assert_eq!(stored(root, &r).entries().len(), 1);
    assert_eq!(r.app().session().displayed(), anchor);
    assert_eq!(r.app().session().tools().totals().turns, 1);
    assert!(r.reading());
    drop(r);
    let r = boot(root, &mut panel);
    assert_eq!(panel.0, saved_page);
    assert_eq!(r.app().session().displayed(), anchor);
}

#[path = "../../../tests/conformance/passages.rs"]
mod passages;

#[test]
fn swipe_and_hold_remove_only_the_filtered_highlight() {
    use sinopia_core::touch::Direction;
    let card = card::Card::new();
    let root = &card.0;
    fs::write(root.join("clock.epub"), card::EPUB).unwrap();
    let mut panel = Panel::default();
    let mut r = boot(root, &mut panel);
    run(&mut r, &mut panel, &[SELECT, SELECT]);
    let anchor = r.app().session().displayed();
    let mut expected = passages::install(&root.join("Sinopia"), card::EPUB);
    run(&mut r, &mut panel, &[SELECT, tap(240, 475), tap(383, 218)]);
    let swipe = |direction| Input::Reader(Event::Touch(Gesture::Swipe(direction)));
    let first = panel.0;
    send(&mut r, &mut panel, swipe(Direction::Left));
    let second = panel.0;
    assert_ne!(first, second);
    send(&mut r, &mut panel, swipe(Direction::Left));
    assert_eq!(panel.0, second);
    let hold = Input::Reader(Event::Touch(Gesture::Hold(200, 515)));
    send(&mut r, &mut panel, hold);
    assert_ne!(panel.0, second);
    assert_eq!(stored(root, &r).entries(), expected);
    send(&mut r, &mut panel, tap(240, 491));
    assert!(r.reading());
    assert!(expected.pop().unwrap().end.is_some());
    assert_eq!(stored(root, &r).entries(), expected);
    assert_eq!(r.app().session().displayed(), anchor);
    assert_eq!(r.app().session().tools().totals().turns, 0);
}

#[test]
fn buttons_filter_page_cancel_and_remove_only_the_last_highlight() {
    let card = card::Card::new();
    let root = &card.0;
    fs::write(root.join("clock.epub"), card::EPUB).unwrap();
    let mut panel = Panel::default();
    let mut reader = boot(root, &mut panel);
    run(&mut reader, &mut panel, &[SELECT, SELECT]);
    let anchor = reader.app().session().displayed();
    let mut expected = passages::install(&root.join("Sinopia"), card::EPUB);

    // Reader menu → saved passages → Highlights. The first page has four
    // rows. Prev is disabled, so the fifth step reaches Next.
    run(&mut reader, &mut panel, &[SELECT, NEXT, SELECT]);
    run(&mut reader, &mut panel, &[NEXT, NEXT, NEXT, NEXT, SELECT]);
    run(
        &mut reader,
        &mut panel,
        &[NEXT, NEXT, NEXT, NEXT, NEXT, SELECT],
    );
    // Next focuses the first row. The third is the last highlight, which
    // shares its anchor with a bookmark. Removing defaults to Cancel.
    run(&mut reader, &mut panel, &[NEXT, NEXT, SELECT, NEXT, SELECT]);
    let confirmation = panel.0;
    send(&mut reader, &mut panel, SELECT);
    assert_ne!(panel.0, confirmation);
    assert_eq!(stored(root, &reader).entries(), expected);
    send(&mut reader, &mut panel, SELECT);
    assert_eq!(panel.0, confirmation);
    run(&mut reader, &mut panel, &[NEXT, SELECT]);
    assert!(reader.reading());
    let removed = expected.pop().unwrap();
    assert!(removed.end.is_some());
    assert!(
        expected
            .iter()
            .any(|m| m.start == removed.start && m.end.is_none())
    );
    assert_eq!(stored(root, &reader).entries(), expected);
    assert_eq!(reader.app().session().displayed(), anchor);
    assert_eq!(reader.app().session().tools().totals().turns, 0);
}

#[test]
fn long_chapter_heading_fits_detail_and_hold_cancel_restores_the_list() {
    let card = card::Card::new();
    let source = card.0.join("source.zip");
    fs::write(&source, card::EPUB).unwrap();
    card::rewrite_epub(
        &source,
        &card.0.join("long.epub"),
        "The Harbour Bell",
        "The Harbour Bell and a very long chapter heading with many words that overflow the display",
    );
    let mut panel = Panel::default();
    let mut reader = boot(&card.0, &mut panel);
    run(
        &mut reader,
        &mut panel,
        &[SELECT, SELECT, SELECT, NEXT, SELECT, SELECT],
    );
    assert!(
        reader
            .app()
            .session()
            .reader()
            .chapter_label(0)
            .unwrap()
            .len()
            > 60
    );
    let anchor = reader.app().session().displayed();
    let back = Input::Reader(Event::Button(Button::HoldMiddle));
    run(
        &mut reader,
        &mut panel,
        &[SELECT, NEXT, SELECT, tap(240, 307), back],
    );
    let list = panel.0;
    send(
        &mut reader,
        &mut panel,
        Input::Reader(Event::Touch(Gesture::Hold(240, 307))),
    );
    assert_ne!(list, panel.0);
    send(&mut reader, &mut panel, SELECT);
    assert_eq!(list, panel.0);
    assert_eq!(stored(&card.0, &reader).entries().len(), 1);
    assert_eq!(reader.app().session().displayed(), anchor);
}
