use super::*;

const SAMPLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../examples/northern-reach.epub"
);

fn tap(reader: &TextReader<'_>, label: &str) -> Gesture {
    let target = reader.page_text().find(label).unwrap();
    for y in (0..800).step_by(8) {
        for x in (0..480).step_by(4) {
            if reader.page_byte_at(x, y) == Some(target) {
                return Gesture::Tap(x, y);
            }
        }
    }
    panic!("missing tap target {label}");
}

#[test]
fn map_note_history_and_two_headings_preserve_reading_state() {
    let mut frame = Frame::new(480, 800, 384_000).unwrap();
    let data = std::fs::read(SAMPLE).unwrap();
    let book = Publication::open(&data[..]).unwrap();
    let harbour = book.fragment_position(0, "harbour").unwrap();
    let sentence = book.fragment_position(0, "bell").unwrap();
    let ridge = book.fragment_position(0, "ridge").unwrap();
    let note = book.fragment_position(1, "tide").unwrap();
    let reader =
        TextReader::from_publication(book.into(), 0, DEFAULT_FONT, &frame, TextStyle::new(24))
            .unwrap();
    // Simulate reopening with a saved sentence in the middle of a page.
    let mut screen = ReaderScreen::new(reader, DEFAULT_FONT, 24);
    assert!(screen.restore(sentence).unwrap());
    let mut view = ReadingView::new(
        screen,
        Some(Writes::default()),
        false,
        None,
        TestSink::default(),
    )
    .unwrap()
    .with_progress_path(Path::new(SAMPLE));
    let origin = view.screen.anchor();
    assert_eq!(origin, sentence);
    assert!(origin.byte_offset > harbour.byte_offset);
    assert_eq!(origin.chapter, ridge.chapter);
    assert!(ridge.byte_offset > origin.byte_offset);
    view.lifecycle(Cause::Open);
    assert_eq!(view.shortcut(Shortcut::References, &frame), Change::Opened);
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    loop {
        view.advance();
        if !view.navigation.pending() {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    view.draw(&mut frame);
    assert_eq!(view.toc.chapter_count(), 3);
    assert_eq!(view.command(Command::Select, &frame), Change::Redraw);
    assert!(view.reader_tools().illustration);
    assert_eq!(view.command(Command::Back, &frame), Change::Closed);
    view.draw(&mut frame);
    let map = tap(view.screen.reader(), "Map of");
    assert_eq!(view.touch(map, &frame), Change::Opened);
    assert_eq!(view.shortcut(Shortcut::ZoomIn, &frame), Change::Redraw);
    view.command(Command::Right, &frame);
    view.draw(&mut frame);
    let mut color = vec![0u32; 384_000];
    view.paint_color(&frame, &mut color, 480, (0, 0, 480, 800));
    assert!(color.iter().any(|pixel| (pixel >> 16) & 255 != pixel & 255));
    assert_eq!(view.command(Command::Back, &frame), Change::Closed);
    assert_eq!(view.screen.anchor(), origin);
    assert!(view.store.as_ref().unwrap().0.is_empty());
    assert_eq!(
        view.events.log.iter().map(|e| e.cause).collect::<Vec<_>>(),
        [
            Cause::Open,
            Cause::Hidden,
            Cause::Shown,
            Cause::Hidden,
            Cause::Shown
        ]
    );

    let link = tap(view.screen.reader(), "tide table");
    assert_eq!(view.touch(link, &frame), Change::Opened);
    view.draw(&mut frame);
    assert_eq!(view.reader_tools().title, Some("Footnote"));
    assert_eq!(view.screen.anchor(), origin);
    assert_eq!(view.command(Command::Back, &frame), Change::Closed);
    assert_eq!(view.screen.anchor(), origin);
    assert!(view.store.as_ref().unwrap().0.is_empty());
    assert_eq!(view.events.log.last().unwrap().cause, Cause::Shown);
    assert_eq!(view.touch(link, &frame), Change::Opened);
    view.draw(&mut frame);
    assert_eq!(view.command(Command::Select, &frame), Change::Closed);
    assert_eq!(view.screen.anchor(), note);
    view.shortcut(
        Shortcut::Reader(ReaderAction::History(Input::Previous)),
        &frame,
    );
    assert_eq!(view.screen.anchor(), origin);
    for (direction, destination) in [(Command::Down, ridge), (Command::Up, harbour)] {
        assert_eq!(view.shortcut(Shortcut::Contents, &frame), Change::Opened);
        assert_eq!(view.toc.chapter_count(), 3);
        assert!(view.contents_title().unwrap().contains("Section"));
        assert_eq!(view.command(direction, &frame), Change::Redraw);
        assert_eq!(view.command(Command::Select, &frame), Change::Closed);
        assert_eq!(view.screen.anchor(), destination);
    }
    assert_eq!(
        view.store.as_ref().unwrap().0,
        [note, sentence, ridge, harbour]
    );
    assert!(!view.events.log.iter().any(|e| e.cause == Cause::Turn));
}

#[test]
fn indexing_rejects_cancelled_work_and_a_different_book_at_the_same_path() {
    use crate::library::reading::chapter_references;
    let data = std::fs::read(SAMPLE).unwrap();
    let book = Publication::open(&data[..]).unwrap();
    let id = book.book_id();
    let index = |path: &Path, cancelled| {
        chapter_references(path, id, 0, book.reference_limits(), || cancelled)
    };
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("sample.epub");
    std::fs::write(&path, data.as_slice()).unwrap();
    assert!(index(&path, true).is_none());
    assert_eq!(index(&path, false).unwrap().len(), 3);
    std::fs::write(
        &path,
        include_bytes!("../../../tests/fixtures/the-tide-clock.epub"),
    )
    .unwrap();
    assert!(index(&path, false).is_none());
}
