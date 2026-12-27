use super::*;
use crate::DEFAULT_FONT;
use sinopia_core::{
    Frame, Publication, TextStyle, View,
    controls::{Change, Command},
};
use sinopia_device::annotations::Marks;
use std::fs;

fn frame(w: u16, h: u16) -> Frame {
    Frame::new(w, h, usize::from(w) * usize::from(h)).unwrap()
}

fn plain<'a>(text: &'a str, frame: &Frame) -> ReaderScreen<'a> {
    let reader = TextReader::new(text, DEFAULT_FONT, frame, TextStyle::new(24)).unwrap();
    ReaderScreen::new(reader, DEFAULT_FONT, 24)
}

fn point(reader: &TextReader<'_>, byte: usize) -> (u16, u16) {
    (30..470)
        .map(|x| (x, 36))
        .find(|&(x, y)| reader.page_byte_at(x, y) == Some(byte))
        .unwrap()
}

#[test]
fn reversed_drag_copy_keyboard_and_cancel_do_not_move_or_write() {
    let root = tempfile::tempdir().unwrap();
    let text = "At café, déjà vu.\nTwo lines.";
    let mut screen = plain(text, &frame(480, 800));
    let reader = screen.reader();
    let mut marks = Annotations::new(Some(root.path()), reader.book_id());
    let initial = screen.anchor();
    let cafe = point(reader, text.find("café").unwrap());
    let deja = point(reader, text.find("déjà").unwrap());
    assert!(marks.drag(screen.reader(), deja, cafe));
    assert_eq!(marks.selected(screen.reader()), Some("café, déjà"));
    assert_eq!(marks.ranges(screen.reader())[0].0.byte_offset, 3);
    assert!(!marks.drag(screen.reader(), deja, (0, 0)));
    assert_eq!(marks.selected(screen.reader()), Some("café, déjà"));
    assert!(marks.step(&mut screen, Input::Previous, true).unwrap());
    assert_eq!(marks.selected(screen.reader()), Some("At café, déjà"));
    assert!(marks.step(&mut screen, Input::Next, false).unwrap());
    assert_eq!(marks.selected(screen.reader()), Some("café"));
    assert!(marks.drag(screen.reader(), cafe, deja));
    assert!(marks.step(&mut screen, Input::Next, true).unwrap());
    assert!(marks.step(&mut screen, Input::Next, true).unwrap());
    assert_eq!(marks.selected(screen.reader()), Some("café, déjà vu.\nTwo"));
    marks.clear();
    assert!(marks.selected(screen.reader()).is_none());
    assert_eq!(marks.highlight(screen.reader()), Err(OFF_PAGE));
    assert!(marks.ranges(screen.reader()).is_empty());
    assert_eq!(screen.anchor(), initial);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn anchor_and_highlights_survive_stream_reflow_restart_and_device_roundtrip() {
    let root = tempfile::tempdir().unwrap();
    let bytes = &include_bytes!("../../../tests/fixtures/the-tide-clock.epub")[..];
    let open = |frame: &Frame, chapter| {
        let book = Publication::open(bytes).unwrap();
        let reader = TextReader::from_publication(
            book.into(),
            chapter,
            DEFAULT_FONT,
            frame,
            TextStyle::new(24),
        )
        .unwrap();
        ReaderScreen::new(reader, DEFAULT_FONT, 24)
    };
    let mut small = frame(300, 260);
    let mut screen = open(&small, 1);
    assert_eq!(
        screen.handle(Command::Right, &small).unwrap(),
        Change::Turned
    );
    let reader = screen.reader();
    let id = reader.book_id();
    let mut marks = Annotations::new(Some(root.path()), id);
    assert!(marks.error().is_none());
    assert!(marks.begin(screen.reader()));
    assert!(marks.step(&mut screen, Input::Next, false).unwrap());
    assert!(marks.step(&mut screen, Input::Next, true).unwrap());
    let quote = marks.selected(screen.reader()).unwrap().to_owned();
    let (start, end) = marks.ranges(screen.reader())[0];
    assert_eq!(start.chapter, Some(1));
    assert!(start.byte_offset > screen.reader().position().byte_offset);
    assert_eq!(end - start.byte_offset, quote.len() as u64);
    marks.highlight(screen.reader()).unwrap();
    assert!(marks.selected(screen.reader()).is_none());
    assert!(screen.restore(start).unwrap());
    assert!(marks.toggle_bookmark(&screen).unwrap());
    assert!(marks.anchored(start));
    assert!(
        marks.entries()[0]
            .mark
            .excerpt
            .starts_with(&excerpt(&quote).unwrap())
    );
    assert_eq!(marks.entries()[1].mark.excerpt, excerpt(&quote).unwrap());
    assert_eq!(
        marks
            .entries()
            .iter()
            .map(|r| r.mark.clone())
            .collect::<Vec<_>>(),
        Marks::load(root.path(), id).unwrap().entries()
    );
    let wide = frame(720, 720);
    assert!(screen.resize(&wide, 100).unwrap());
    assert_eq!(screen.anchor(), start);
    assert!(screen.reader().position().byte_offset < start.byte_offset);
    drop(screen);
    drop(marks);

    let mut reopened = open(&small, 0);
    let mut marks = Annotations::new(Some(root.path()), id);
    assert!(reopened.restore(marks.entries()[0].mark.start).unwrap());
    assert_eq!(reopened.anchor(), start);
    assert_eq!(marks.ranges(reopened.reader()), [(start, end)]);
    reopened.set_highlights(marks.ranges(reopened.reader()));
    reopened.reader().render(&mut small);
    let before = small.pixels().to_vec();
    reopened.render(&mut small, DEFAULT_FONT).unwrap();
    assert_ne!(small.pixels(), before);
    assert!(!marks.toggle_bookmark(&reopened).unwrap());
    assert!(!marks.anchored(start));
    assert_eq!(marks.entries().len(), 1);
    marks.remove(0).unwrap();
    assert!(Annotations::new(Some(root.path()), id).entries().is_empty());
}

#[test]
fn stale_corrupt_and_unavailable_storage_leave_selection_usable() {
    let root = tempfile::tempdir().unwrap();
    let frame = frame(480, 800);
    let screen = plain("First chapter.", &frame);
    let reader = screen.reader();
    let id = reader.book_id();
    let mut early = Annotations::new(Some(root.path()), id);
    let mut stale = Annotations::new(Some(root.path()), id);
    early.toggle_bookmark(&screen).unwrap();
    assert!(stale.begin(reader));
    assert!(stale.highlight(reader).is_err());
    assert_eq!(stale.selected(reader), Some("First"));
    assert_eq!(
        Annotations::new(Some(root.path()), id).entries(),
        early.entries()
    );
    let file = root.path().join("annotations").join(format!("{id}.marks"));
    fs::write(&file, b"damaged").unwrap();
    for mut marks in [
        Annotations::new(Some(root.path()), id),
        Annotations::new(None, id),
    ] {
        assert!(marks.error().is_some());
        assert!(marks.toggle_bookmark(&screen).is_err());
        assert!(marks.begin(screen.reader()));
        assert!(marks.highlight(screen.reader()).is_err());
        assert_eq!(marks.selected(screen.reader()), Some("First"));
    }
    assert_eq!(fs::read(file).unwrap(), b"damaged");
}

#[test]
fn saved_excerpt_is_bounded_without_splitting_utf8_or_truncating_the_selection() {
    let root = tempfile::tempdir().unwrap();
    let text = "école ".repeat(350);
    let frame = frame(480, 800);
    let mut screen = plain(&text, &frame);
    let reader = screen.reader();
    let mut marks = Annotations::new(Some(root.path()), reader.book_id());
    assert!(marks.begin(screen.reader()));
    for _ in 0..20 {
        assert!(marks.step(&mut screen, Input::Next, true).unwrap());
    }
    let len = marks.selected(screen.reader()).unwrap().len();
    assert!(len > MAX_EXCERPT_BYTES);
    marks.highlight(screen.reader()).unwrap();
    let mark = &marks.entries()[0].mark;
    assert_eq!(mark.end, Some(len as u64));
    assert!(mark.excerpt.len() <= MAX_EXCERPT_BYTES && text.starts_with(&mark.excerpt));
    assert_eq!(excerpt(&format!("{}海", "A".repeat(95))).unwrap().len(), 95);
    assert_eq!(excerpt("  foo\t bar\n\0 baz ").unwrap(), "foo bar baz");
    assert!(marks.begin(screen.reader()));
    assert_eq!(
        screen.handle(Command::Right, &frame).unwrap(),
        Change::Turned
    );
    assert!(marks.selected(screen.reader()).is_none());
    assert!(marks.highlight(screen.reader()).is_err());
    let other = plain("Different book", &frame);
    assert!(marks.ranges(other.reader()).is_empty());
    assert!(marks.toggle_bookmark(&other).is_err());
}

#[test]
fn duplicate_refused_and_overflow_remains_local_without_losing_shared_entries() {
    let root = tempfile::tempdir().unwrap();
    let screen = plain("One two three", &frame(480, 800));
    let reader = screen.reader();
    let id = reader.book_id();
    let mut marks = Annotations::new(Some(root.path()), id);
    assert!(marks.begin(screen.reader()));
    marks.highlight(screen.reader()).unwrap();
    assert!(marks.begin(screen.reader()));
    assert!(marks.highlight(screen.reader()).is_err());
    assert_eq!(marks.entries().len(), 1);
    assert_eq!(marks.selected(screen.reader()), Some("One"));
    let text = "a ".repeat(MAX_MARKS + 1);
    let mut screen = plain(&text, &frame(480, 800));
    let reader = screen.reader();
    let id = reader.book_id();
    let mut marks = Annotations::new(Some(root.path()), id);
    assert!(marks.begin(screen.reader()));
    for _ in 1..MAX_MARKS {
        assert!(marks.step(&mut screen, Input::Next, true).unwrap());
        // Exercise the same storage path with a growing range.
        let (start, end) = marks.span(screen.reader()).unwrap();
        let row = marks
            .row(start, Some(end), marks.selected(screen.reader()).unwrap())
            .unwrap();
        marks.insert(row).unwrap();
    }
    marks.toggle_bookmark(&screen).unwrap();
    assert!(marks.step(&mut screen, Input::Next, true).unwrap());
    marks.highlight(screen.reader()).unwrap();
    assert_eq!(marks.ranges(screen.reader()).len(), MAX_MARKS);
    assert_eq!(marks.entries().len(), MAX_MARKS + 1);
    assert_eq!(marks.shared_count(), MAX_MARKS);
    assert_eq!(
        Marks::load(root.path(), id).unwrap().entries().len(),
        MAX_MARKS
    );
    assert_eq!(
        marks.entries(),
        Annotations::new(Some(root.path()), id).entries()
    );
}
