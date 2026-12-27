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
    use crate::library::reading::{ReferenceRequest, chapter_references};
    let data = std::fs::read(SAMPLE).unwrap();
    let book = Publication::open(&data[..]).unwrap();
    let id = book.book_id();
    let index = |path: &Path, cancelled| {
        chapter_references(
            path,
            id,
            ReferenceRequest {
                chapter: 0,
                skip: 0,
                from_byte: 0,
            },
            book.reference_limits(),
            || cancelled,
        )
    };
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("sample.epub");
    std::fs::write(&path, data.as_slice()).unwrap();
    assert!(index(&path, true).is_none());
    assert_eq!(index(&path, false).unwrap().items.len(), 3);
    std::fs::write(
        &path,
        include_bytes!("../../../tests/fixtures/the-tide-clock.epub"),
    )
    .unwrap();
    assert!(index(&path, false).is_none());
}

#[test]
fn list_and_direct_tap_follow_reference_513_and_return_to_the_exact_anchor() {
    let path = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../crates/sinopia-core/tests/fixtures/late-note.epub"
    ));
    let data = std::fs::read(path).unwrap();
    let book = Publication::open(&data[..]).unwrap();
    let origin = book.fragment_position(0, "first").unwrap();
    let late = book.fragment_position(0, "late").unwrap();
    let target = book.fragment_position(1, "target").unwrap();
    let mut frame = Frame::new(480, 800, 384000).unwrap();
    let reader =
        TextReader::from_publication(book.into(), 0, DEFAULT_FONT, &frame, TextStyle::new(24))
            .unwrap();
    let mut view = ReadingView::new(
        ReaderScreen::new(reader, DEFAULT_FONT, 24),
        Some(Writes::default()),
        false,
        None,
        TestSink::default(),
    )
    .unwrap()
    .with_progress_path(path);
    view.lifecycle(Cause::Open);
    fn settle(view: &mut ReadingView<'_, Writes, TestSink>) {
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let changed = view.advance();
            if !changed && !view.navigation.pending() {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    assert_eq!(view.shortcut(Shortcut::References, &frame), Change::Opened);
    settle(&mut view);
    assert_eq!(view.toc.chapter_count(), 513);
    for _ in 0..64 {
        view.command(Command::Right, &frame);
        view.advance();
    }
    settle(&mut view);
    view.draw(&mut frame);
    assert_eq!(view.toc.selected_chapter(), Some(512));
    view.command(Command::Select, &frame);
    assert_eq!(view.reader_tools().title, Some("Footnote"));
    assert_eq!(view.screen.anchor(), origin);
    assert!(view.store.as_ref().unwrap().0.is_empty());
    view.command(Command::Select, &frame);
    assert_eq!(view.screen.anchor(), target);
    let back = || Shortcut::Reader(ReaderAction::History(Input::Previous));
    view.shortcut(back(), &frame);
    assert_eq!(view.screen.anchor(), origin);
    // Reopen the first window and tap before the new page can be indexed.
    settle(&mut view);
    assert!(view.screen.restore(late).unwrap());
    let marker = tap(view.screen.reader(), "Last note");
    assert_eq!(view.touch(marker, &frame), Change::Opened);
    assert_eq!(view.reader_tools().title, Some("Footnote"));
    assert_eq!(view.screen.anchor(), late);
    assert_eq!(view.command(Command::Select, &frame), Change::Closed);
    assert_eq!(view.screen.anchor(), target);
    view.shortcut(back(), &frame);
    assert_eq!(view.screen.anchor(), late);
    assert!(view.screen.restore(origin).unwrap());
    settle(&mut view);
    assert!(view.screen.restore(late).unwrap());
    // Opening immediately after a jump focuses the page's late marker.
    assert_eq!(view.shortcut(Shortcut::References, &frame), Change::Opened);
    settle(&mut view);
    assert_eq!(view.toc.selected_chapter(), Some(512));
    view.command(Command::Select, &frame);
    assert_eq!(view.reader_tools().title, Some("Footnote"));
    view.command(Command::Back, &frame);
    assert_eq!(view.screen.anchor(), late);
    assert_eq!(
        view.store.as_ref().unwrap().0,
        [target, origin, target, late]
    );
    assert!(!view.events.log.iter().any(|e| e.cause == Cause::Turn));
}

#[test]
fn inline_diagram_preserves_legacy_text_and_transferred_anchor_across_cache_and_zoom() {
    use sinopia_storage::FileCache;
    let mut frame = Frame::new(480, 800, 384000).unwrap();
    let data = std::fs::read(SAMPLE).unwrap();
    let legacy = Publication::open(&data[..]).unwrap();
    let id = legacy.book_id();
    let anchor = legacy.fragment_position(0, "bell").unwrap();
    let counts = sinopia_core::location::counts(&legacy, anchor).unwrap();
    let chapter = legacy.open_chapter(0).unwrap().unwrap();
    let root = tempfile::tempdir().unwrap();
    let cache = || FileCache::open(root.path().join("cache")).unwrap();
    // Prime a text-only cache as it might exist before a Desktop update.
    let mut other = TextReader::from_publication(
        legacy.with_cache(cache()).into(),
        0,
        DEFAULT_FONT,
        &frame,
        TextStyle::new(24),
    )
    .unwrap();
    assert!(other.figures().is_empty());
    for _ in 0..2 {
        let book = Publication::open(&data[..])
            .unwrap()
            .with_illustrations()
            .with_cache(cache());
        assert_eq!(id, book.book_id());
        assert_eq!(
            book.open_chapter(0).unwrap().unwrap().text(),
            chapter.text()
        );
        assert_eq!(sinopia_core::location::counts(&book, anchor), Some(counts));
        let reader =
            TextReader::from_publication(book.into(), 0, DEFAULT_FONT, &frame, TextStyle::new(24))
                .unwrap();
        let mut view = ReadingView::new(
            ReaderScreen::new(reader, DEFAULT_FONT, 24),
            Some(Writes::default()),
            false,
            Some(anchor),
            TestSink::default(),
        )
        .unwrap();
        assert_eq!(view.screen.anchor(), anchor);
        view.lifecycle(Cause::Open);
        let reader = view.screen.reader();
        assert_eq!(reader.figures().len(), 1);
        let (x, y, w, h) = reader.figures()[0].bounds;
        assert!(y > 70 && h > 100);
        let center = ((x + w / 2) as u16, (y + h / 2) as u16);
        assert_eq!(reader.page_byte_at(center.0, center.1), None);
        view.draw(&mut frame);
        let mut pixels = vec![0u32; 384000];
        view.paint_color(&frame, &mut pixels, 480, (0, 0, 480, 800));
        assert!(pixels.iter().any(|v| (v >> 16) & 255 != v & 255));
        let repaint = allocation_counter::measure(|| {
            view.previews.draw(view.screen.reader(), &mut frame);
            view.previews.paint_color(
                view.screen.reader(),
                &frame,
                &mut pixels,
                480,
                (0, 0, 480, 800),
            );
        });
        assert_eq!(repaint.bytes_max, 0);
        assert_eq!(
            view.touch(Gesture::Tap(center.0, center.1), &frame),
            Change::Opened
        );
        assert!(view.reader_tools().illustration);
        view.shortcut(Shortcut::ZoomIn, &frame);
        assert_eq!(view.command(Command::Back, &frame), Change::Closed);
        assert_eq!(view.screen.anchor(), anchor);
        assert!(view.store.as_ref().unwrap().0.is_empty());
        assert_eq!(
            view.events.log.iter().map(|e| e.cause).collect::<Vec<_>>(),
            [Cause::Open, Cause::Hidden, Cause::Shown]
        );
        assert_eq!(view.command(Command::Right, &frame), Change::Turned);
        let saved = *view.store.as_ref().unwrap().0.last().unwrap();
        let pointer = sinopia_core::xpointer::encode(&data, saved)
            .expect("illustrated turn must map to source text");
        assert_eq!(
            sinopia_core::xpointer::resolve(&data, &pointer),
            Some(saved)
        );
        assert!(other.try_restore_position(saved).unwrap());
        assert!(other.page_range().contains(&(saved.byte_offset as usize)));
        assert!(view.screen.restore(anchor).unwrap());
        view.shortcut(Shortcut::ZoomIn, &frame);
        assert_eq!(view.screen.anchor(), anchor);
        assert!(view.screen.reader().page_text().contains("At half tide"));
    }
}

#[test]
fn image_only_chapters_zoom_jump_resume_and_stay_out_of_normalized_text() {
    // Generated by epub_fidelity.book(path, [DIAGRAM, ASSET]).
    let data = &include_bytes!("../../../tests/fixtures/plates.epub")[..];
    let frame = Frame::new(480, 800, 384000).unwrap();
    let make = |mut store: Writes| {
        let book = Publication::open(data).unwrap().with_illustrations();
        assert!(book.open_chapter(0).unwrap().is_none());
        let resume = resume_epub(&book, &mut store);
        let chapter = resume.and_then(|p| p.chapter).unwrap_or(0) as usize;
        let reader = TextReader::from_publication(
            book.into(),
            chapter,
            DEFAULT_FONT,
            &frame,
            TextStyle::new(24),
        )
        .unwrap();
        let mut view = ReadingView::new(
            ReaderScreen::new(reader, DEFAULT_FONT, 24),
            Some(store),
            false,
            resume,
            TestSink::default(),
        )
        .unwrap();
        view.lifecycle(Cause::Open);
        view
    };
    let mut view = make(Writes::default());
    let origin = view.screen.anchor();
    assert_eq!(
        origin,
        ReadingPosition {
            chapter: Some(0),
            byte_offset: 0
        }
    );
    assert_eq!(view.screen.reader().figures().len(), 1);
    #[cfg(target_os = "macos")]
    assert_eq!(view.accessible_page(&frame).items, ["Diagram"]);
    assert_eq!(view.shortcut(Shortcut::References, &frame), Change::Opened);
    assert!(view.reader_tools().illustration);
    view.command(Command::Back, &frame);
    assert_eq!(view.screen.anchor(), origin);
    assert!(view.store.as_ref().unwrap().0.is_empty());
    view.shortcut(Shortcut::GoTo, &frame);
    view.paste_text("2", &frame);
    view.command(Command::Select, &frame);
    while view.advance() {}
    let saved = ReadingPosition {
        chapter: Some(1),
        byte_offset: 0,
    };
    assert_eq!(view.screen.anchor(), saved);
    assert_eq!(view.store.as_ref().unwrap().0, [saved]);
    let mut resumed = make(view.store.take().unwrap());
    assert_eq!(resumed.screen.anchor(), saved);
    assert_eq!(resumed.screen.reader().figures().len(), 1);
    assert_eq!(resumed.command(Command::Left, &frame), Change::Turned);
    assert_eq!(resumed.screen.anchor(), origin);
}
