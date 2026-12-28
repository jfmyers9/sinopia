use super::*;
use crate::window::handle_key;
use winit::keyboard::{Key, NamedKey};

type View = ReadingView<'static, Writes, TestSink>;

fn key(view: &mut View, text: &str, frame: &Frame) -> Change {
    handle_key(view, &Key::Character(text.into()), frame)
}

fn jump(view: &mut View, text: &str, frame: &Frame) {
    assert_eq!(key(view, "j", frame), Change::Opened);
    assert!(view.search_focused());
    view.paste_text(text, frame);
    handle_key(view, &Key::Named(NamedKey::Enter), frame);
    while view.advance() {}
}

#[test]
fn invalid_or_cancelled_jumps_preserve_passage_and_writes() {
    let frame = Frame::new(480, 800, 384000).unwrap();
    let mut view = trace_view(&frame, false);
    view.lifecycle(Cause::Open);
    let start = view.screen.anchor();
    for text in [
        "0",
        "101%",
        "-5",
        "3.5%",
        "1%2",
        "9999",
        "00000000000000000000001",
    ] {
        jump(&mut view, text, &frame);
        assert!(view.menu_open(), "{text}");
        assert!(!view.destination.as_ref().unwrap().busy());
        assert_eq!(
            handle_key(&mut view, &Key::Named(NamedKey::Escape), &frame),
            Change::Closed
        );
    }
    for text in ["2", "72%"] {
        key(&mut view, "j", &frame);
        key(&mut view, text, &frame);
        view.command(Command::Select, &frame);
        assert!(view.destination.as_ref().unwrap().busy());
        if text == "2" {
            let wider = Frame::new(640, 800, 512000).unwrap();
            assert!(view.resize(&wider, 100));
            assert!(!view.destination.as_ref().unwrap().busy());
        }
        view.command(Command::Back, &frame);
        while view.advance() {}
    }
    assert_eq!(view.screen.anchor(), start);
    assert!(view.store.unwrap().0.is_empty());
    assert!(
        view.events
            .log
            .iter()
            .all(|e| !matches!(e.cause, Cause::Jump | Cause::Turn))
    );
}

#[test]
fn page_matches_export_and_percentage_extremes_are_reachable() {
    let frame = Frame::new(480, 800, 384000).unwrap();
    let mut view = trace_view(&frame, false);
    let text = include_str!("../../../tests/fixtures/the-tide-clock.txt");
    let mut reference = TextReader::new(text, DEFAULT_FONT, &frame, TextStyle::new(24)).unwrap();
    reference.try_index_more(2).unwrap();
    assert!(reference.try_go_to_page(2).unwrap());
    view.lifecycle(Cause::Open);
    jump(&mut view, "2", &frame);
    assert_eq!(view.screen.anchor(), reference.position());
    assert_eq!(
        view.events.log.iter().map(|e| e.cause).collect::<Vec<_>>(),
        [Cause::Open, Cause::Hidden, Cause::Jump, Cause::Shown]
    );
    jump(&mut view, "2", &frame);
    assert_eq!(view.store.as_ref().unwrap().0, [reference.position()]);
    jump(&mut view, "100%", &frame);
    assert_eq!(
        view.screen.anchor().byte_offset,
        text.trim_end().char_indices().last().unwrap().0 as u64
    );
    jump(&mut view, "0%", &frame);
    assert_eq!(view.screen.anchor().byte_offset, 0);
    assert!(!view.menu_open());
}

#[test]
fn final_chapter_match_survives_percentage_jump_reflow_history_and_lookup() {
    let mut frame = Frame::new(480, 800, 384000).unwrap();
    // 260 numbered paragraphs in the first chapter, 40 in the last.
    let book =
        Publication::open(&include_bytes!("../../../tests/fixtures/navigation.epub")[..]).unwrap();
    let first = book.open_chapter(0).unwrap().unwrap();
    let last = book.open_chapter(1).unwrap().unwrap();
    let hit = ReadingPosition {
        chapter: Some(1),
        byte_offset: last.text().find("Needle 300").unwrap() as u64,
    };
    let count = (first.text().chars().count() + last.text().chars().count()) * 72 / 100;
    let expected = first
        .text()
        .char_indices()
        .skip(count)
        .find(|(_, c)| !c.is_whitespace())
        .unwrap()
        .0;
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
    .unwrap();
    view.lifecycle(Cause::Open);
    view.shortcut(Shortcut::Search, &frame);
    key(&mut view, "needle", &frame);
    while view.advance() {}
    for _ in 1..300 {
        view.command(Command::Down, &frame);
        while view.advance() {}
    }
    view.command(Command::Select, &frame);
    assert_eq!(view.screen.anchor(), hit);
    jump(&mut view, "72%", &frame);
    let target = ReadingPosition {
        chapter: Some(0),
        byte_offset: expected as u64,
    };
    assert_eq!(view.screen.anchor(), target);
    assert_ne!(view.shortcut(Shortcut::ZoomIn, &frame), Change::None);
    key(&mut view, "[", &frame);
    assert_eq!(view.screen.anchor(), hit);
    view.draw(&mut frame);
    let highlighted = frame.pixels().to_vec();
    assert_eq!(view.command(Command::Back, &frame), Change::Redraw);
    view.draw(&mut frame);
    assert!(frame.pixels() != highlighted);
    assert_eq!(view.screen.anchor(), hit);
    let fixture = DictionaryFixture::new();
    view.dictionary =
        Some(open_dictionary(&fixture.write("Test", &[("north", b"Direction.")])).unwrap());
    let reader = view.screen.reader();
    let offset = reader.page_text().rfind("north").unwrap();
    let point = (0..800)
        .step_by(8)
        .find_map(|y| {
            (0..480)
                .step_by(4)
                .find_map(|x| (reader.page_byte_at(x, y) == Some(offset)).then_some((x, y)))
        })
        .unwrap();
    view.shortcut(Shortcut::Reader(ReaderAction::Drag(point, point)), &frame);
    assert_eq!(
        view.tools.marks.selected(view.screen.reader()),
        Some("north")
    );
    assert_eq!(key(&mut view, "d", &frame), Change::Opened);
    assert_eq!(
        view.overlay.selected_word(view.screen.reader()),
        Some("north")
    );
    settle_lookup(&mut view);
    assert!(view.dictionary_title().unwrap().contains("1/1 Test"));
    view.command(Command::Back, &frame);
    assert_eq!(view.screen.anchor(), hit);
    assert_eq!(view.store.unwrap().0, [hit, target, hit]);
}

#[test]
fn chapter_numbers_round_trip_in_the_fifth_chapter_after_reflow() {
    let frame = Frame::new(370, 500, 185000).unwrap();
    let book =
        Publication::open(&include_bytes!("../../../tests/fixtures/chapters.epub")[..]).unwrap();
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
    .unwrap();
    view.lifecycle(Cause::Open);
    jump(&mut view, "5:3", &frame);
    let status = view.reading_status().unwrap();
    assert_eq!((status.chapter_number, status.page), (Some(5), 3));
    let anchor = view.screen.anchor();
    assert_ne!(anchor.byte_offset, 0);
    jump(&mut view, "c1", &frame);
    assert_eq!(
        view.screen.anchor(),
        ReadingPosition {
            chapter: Some(4),
            byte_offset: 0
        }
    );
    jump(&mut view, "C3", &frame);
    assert_eq!(view.screen.anchor(), anchor);

    for input in ["0:2", "7:1", "5:0", "c0", "5:99", "c2%", "5:3:1"] {
        jump(&mut view, input, &frame);
        assert!(view.menu_open(), "{input}");
        view.command(Command::Back, &frame);
        assert_eq!(view.screen.anchor(), anchor);
    }
    assert_eq!(view.store.as_ref().unwrap().0.len(), 3);

    let wide = Frame::new(540, 740, 399600).unwrap();
    key(&mut view, "j", &frame);
    view.paste_text("c2", &frame);
    view.command(Command::Select, &frame);
    assert!(view.resize(&wide, 100));
    assert!(!view.destination.as_ref().unwrap().busy());
    view.command(Command::Back, &wide);
    let page = view.reading_status().unwrap().page;
    let writes = view.store.as_ref().unwrap().0.len();
    assert_eq!(view.screen.anchor(), anchor);
    jump(&mut view, &format!("c{page}"), &wide);
    // A reflow can place the saved word partway through the page.
    assert_eq!(view.screen.anchor(), anchor);
    assert_eq!(view.store.as_ref().unwrap().0.len(), writes);
    jump(&mut view, "1", &wide);
    assert_eq!(view.screen.anchor().chapter, Some(0));
    jump(&mut view, &format!("5:{page}"), &wide);
    let status = view.reading_status().unwrap();
    assert_eq!((status.chapter_number, status.page), (Some(5), page));
    assert!(!view.events.log.iter().any(|e| e.cause == Cause::Turn));
}
