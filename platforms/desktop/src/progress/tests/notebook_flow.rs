use super::*;
use crate::{
    notebook::{Color, Notebook},
    notebook_export,
    window::{handle_key, handle_key_with_modifiers},
};
use sinopia_device::annotations::Marks;
use winit::keyboard::{Key, ModifiersState, NamedKey};

#[test]
fn cross_page_note_color_and_markdown_survive_restart_without_leaking_to_device() {
    let root = tempfile::tempdir().unwrap();
    let mut frame = Frame::new(320, 280, 320 * 280).unwrap();
    let bytes = include_bytes!("../../../../../examples/northern-reach.epub");
    let book = Publication::open(&bytes[..]).unwrap();
    let id = book.book_id();
    let chapter = book.open_chapter(0).unwrap().unwrap();
    let reader =
        TextReader::from_publication(book.into(), 0, DEFAULT_FONT, &frame, TextStyle::new(22))
            .unwrap();
    let first_page = reader.page_range();
    let mut view = ReadingView::new(
        ReaderScreen::new(reader, DEFAULT_FONT, 22),
        Some(Writes::default()),
        false,
        None,
        TestSink::default(),
    )
    .unwrap();
    view.tools = tools::Tools::new(Some(root.path()), &view.screen);
    view.lifecycle(Cause::Open);
    let key = |s: &str| Key::Character(s.into());
    handle_key(&mut view, &key("v"), &frame);
    for _ in 0..48 {
        handle_key_with_modifiers(
            &mut view,
            &Key::Named(NamedKey::ArrowRight),
            ModifiersState::SHIFT,
            &frame,
        );
    }
    assert!(view.screen.reader().page_range().start >= first_page.end);
    let anchor = view.screen.anchor();
    let before = view.store.as_ref().unwrap().0.clone();
    assert_eq!(before.last(), Some(&anchor));
    assert_eq!(handle_key(&mut view, &key("n"), &frame), Change::Opened);
    assert!(view.search_focused());
    assert_eq!(
        view.paste_text(
            "The bell marks half tide.  Check the map for the lighthouse.",
            &frame
        ),
        Change::Redraw
    );
    for input in [NamedKey::ArrowDown, NamedKey::ArrowDown, NamedKey::Tab] {
        handle_key(&mut view, &Key::Named(input), &frame);
    }
    assert!(!view.prepare_leave(Departure::Quit));
    handle_key(&mut view, &Key::Named(NamedKey::Backspace), &frame);
    handle_key(&mut view, &key("."), &frame);
    view.draw(&mut frame);
    assert_eq!(
        handle_key(&mut view, &Key::Named(NamedKey::Enter), &frame),
        Change::Closed
    );
    assert_eq!(view.screen.anchor(), anchor);
    assert!(!view.reader_tools().selection);
    let saved = Notebook::load(root.path(), id).unwrap();
    let row = &saved.entries()[0];
    assert_eq!(row.color, Color::Blue);
    assert_eq!(
        row.note,
        "The bell marks half tide.  Check the map for the lighthouse."
    );
    assert!(!row.shared);
    let end = row.mark.end.unwrap() as usize;
    assert!(end > first_page.end && end > 96);
    assert_eq!(row.quote, &chapter.text()[..end]);
    assert!(Marks::load(root.path(), id).unwrap().entries().is_empty());
    view.draw(&mut frame);
    let mut pixels = vec![0xffffff; 320 * 280];
    view.paint_color(&frame, &mut pixels, 320, (0, 0, 320, 280));
    assert!(pixels.iter().any(|&p| p & 255 > p >> 16));

    view.tools = tools::Tools::new(Some(root.path()), &view.screen);
    assert_eq!(handle_key(&mut view, &key("m"), &frame), Change::Opened);
    assert!(view.notebook_open());
    let path = root.path().join("Notes.md");
    assert_eq!(notebook_export::save(&view, &path).unwrap(), 1);
    let md = std::fs::read_to_string(&path).unwrap();
    assert!(md.contains("Northern Reach") && md.contains("Chapter 1") && md.contains("Byte 0"));
    assert!(md.contains(&row.note) && md.contains(&row.quote.replace('\n', "\n> ")));
    assert_eq!(handle_key(&mut view, &key("n"), &frame), Change::Redraw);
    handle_key(&mut view, &Key::Named(NamedKey::Tab), &frame);
    assert_eq!(
        handle_key(&mut view, &Key::Named(NamedKey::Enter), &frame),
        Change::Redraw
    );
    let shared = Marks::load(root.path(), id).unwrap();
    assert_eq!(shared.entries(), std::slice::from_ref(&row.mark));
    assert!(!shared.entries()[0].excerpt.contains("Check the map"));
    view.command(Command::Back, &frame);
    assert_eq!(view.store.as_ref().unwrap().0, before);
    assert!(
        view.events
            .log
            .iter()
            .all(|event| event.cause != Cause::Turn)
    );
}

#[test]
fn cancelling_and_rejected_saves_retain_selection_and_existing_export() {
    let root = tempfile::tempdir().unwrap();
    let frame = Frame::new(480, 800, 384_000).unwrap();
    let mut view = trace_view(&frame, false);
    view.tools = tools::Tools::new(Some(root.path()), &view.screen);
    view.lifecycle(Cause::Open);
    view.shortcut(Shortcut::Filter, &frame);
    view.shortcut(Shortcut::Notebook, &frame);
    view.paste_text("Draft", &frame);
    view.command(Command::Back, &frame);
    assert!(view.reader_tools().selection);
    assert!(std::fs::read_dir(root.path()).unwrap().next().is_none());
    view.shortcut(Shortcut::Notebook, &frame);
    view.paste_text("Changed", &frame);
    std::fs::write(root.path().join("notebook-v1"), b"unrelated").unwrap();
    assert_eq!(view.command(Command::Select, &frame), Change::Redraw);
    assert!(view.search_focused());
    view.command(Command::Back, &frame);
    view.shortcut(Shortcut::Reader(ReaderAction::Marks), &frame);
    let target = root.path().join("prior.md");
    std::fs::write(&target, b"old").unwrap();
    assert!(notebook_export::save(&view, &target).is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"old");
    assert!(view.store.as_ref().unwrap().0.is_empty());
}

#[test]
fn note_selection_replacement_undo_and_redo_stay_in_the_draft() {
    let root = tempfile::tempdir().unwrap();
    let mut frame = Frame::new(480, 800, 384_000).unwrap();
    let mut view = trace_view(&frame, false);
    view.tools = tools::Tools::new(Some(root.path()), &view.screen);
    view.lifecycle(Cause::Open);
    let anchor = view.screen.anchor();
    view.shortcut(Shortcut::Notebook, &frame);
    let note = "Cafe\u{301}👩🏽‍🚀";
    view.paste_text(note, &frame);
    let cmd = ModifiersState::SUPER;
    let shift = ModifiersState::SHIFT;
    let key = |s: &str| Key::Character(s.into());
    for _ in 0..2 {
        handle_key_with_modifiers(&mut view, &Key::Named(NamedKey::ArrowLeft), shift, &frame);
    }
    assert_eq!(view.tools.note_draft().unwrap().1, 3..note.len());
    view.draw(&mut frame);
    assert!(frame.pixels().contains(&166));
    view.paste_text("é", &frame);
    assert_eq!(view.tools.note_draft().unwrap().0.note, "Café");
    handle_key_with_modifiers(&mut view, &key("z"), cmd, &frame);
    let (row, selection) = view.tools.note_draft().unwrap();
    assert_eq!(row.note, note);
    assert_eq!(selection, 3..note.len());
    handle_key_with_modifiers(&mut view, &key("Z"), cmd | shift, &frame);
    assert_eq!(view.tools.note_draft().unwrap().0.note, "Café");
    handle_key_with_modifiers(&mut view, &key("a"), cmd, &frame);
    view.paste_text(&"x".repeat(4097), &frame);
    let (row, selection) = view.tools.note_draft().unwrap();
    assert_eq!(row.note, "Café");
    assert_eq!(selection, 0.."Café".len());
    view.paste_text(&"x".repeat(4096), &frame);
    assert_eq!(view.tools.note_draft().unwrap().0.note.len(), 4096);
    handle_key_with_modifiers(&mut view, &key("z"), cmd, &frame);
    let before = view.tools.note_draft().unwrap().0.clone();
    for key in [NamedKey::Tab, NamedKey::ArrowDown] {
        handle_key(&mut view, &Key::Named(key), &frame);
    }
    let (row, _) = view.tools.note_draft().unwrap();
    assert_ne!(row.color, before.color);
    assert_ne!(row.shared, before.shared);
    for _ in 0..2 {
        handle_key_with_modifiers(&mut view, &key("z"), cmd, &frame);
    }
    assert_eq!(view.tools.note_draft().unwrap().0, &before);
    assert_eq!(view.screen.anchor(), anchor);
    assert!(view.store.as_ref().unwrap().0.is_empty());
    assert!(std::fs::read_dir(root.path()).unwrap().next().is_none());
}

#[test]
fn clicking_and_dragging_share_wrapped_note_geometry_on_long_drafts() {
    let root = tempfile::tempdir().unwrap();
    let mut frame = Frame::new(480, 800, 384_000).unwrap();
    let mut view = trace_view(&frame, false);
    view.tools = tools::Tools::new(Some(root.path()), &view.screen);
    view.lifecycle(Cause::Open);
    view.shortcut(Shortcut::Notebook, &frame);
    let note = "abc\r\n".repeat(40);
    view.paste_text(&note, &frame);
    view.draw(&mut frame);
    // 19 visible rows at 24 px each, including the final blank line.
    let first = 22 * 5;
    for row in 0..3 {
        view.shortcut(
            Shortcut::Reader(ReaderAction::Drag((16, 178), (450, 178 + row * 24))),
            &frame,
        );
        let (_, range) = view.tools.note_draft().unwrap();
        assert_eq!(range, first..first + usize::from(row) * 5 + 3);
        view.draw(&mut frame);
    }
    view.touch(sinopia_core::touch::Gesture::Tap(16, 178), &frame);
    assert_eq!(view.tools.note_draft().unwrap().1, first..first);
    handle_key_with_modifiers(
        &mut view,
        &Key::Named(NamedKey::ArrowLeft),
        ModifiersState::SUPER,
        &frame,
    );
    view.draw(&mut frame);
    view.touch(sinopia_core::touch::Gesture::Tap(450, 178), &frame);
    assert_eq!(view.tools.note_draft().unwrap().1, 3..3);
}

#[cfg(target_os = "macos")]
#[test]
fn accessibility_selection_checks_clusters_and_deletes_only_selected_text() {
    use crate::window::NoteEdit;
    let root = tempfile::tempdir().unwrap();
    let frame = Frame::new(480, 800, 384_000).unwrap();
    let mut view = trace_view(&frame, false);
    view.tools = tools::Tools::new(Some(root.path()), &view.screen);
    view.lifecycle(Cause::Open);
    view.shortcut(Shortcut::Notebook, &frame);
    view.paste_text("ae\u{301}b", &frame);
    let edit = |op| Shortcut::Reader(ReaderAction::EditNote(op));
    for end in [2, 3, usize::MAX] {
        view.shortcut(edit(NoteEdit::SelectRange(1, end)), &frame);
        assert_eq!(view.tools.note_draft().unwrap().1, 5..5);
    }
    view.shortcut(edit(NoteEdit::SelectRange(1, 4)), &frame);
    for _ in 0..2 {
        view.shortcut(edit(NoteEdit::DeleteSelection), &frame);
        assert_eq!(view.tools.note_draft().unwrap().0.note, "ab");
    }
}

#[path = "../../../../../tests/conformance/passages.rs"]
mod passages;

#[test]
fn saved_passages_preview_edit_and_remove_use_the_filtered_store_index() {
    use crate::window::window_click;
    let dir = tempfile::tempdir().unwrap();
    let bytes = include_bytes!("../../../../../examples/the-tide-clock.epub");
    let mut expected = passages::install(dir.path(), bytes);
    let book = Publication::open(&bytes[..]).unwrap();
    let id = book.book_id();
    let mut notes = Notebook::load(dir.path(), id).unwrap();
    notes
        .update(
            2,
            "The first clue that something has changed in the harbour.",
            Color::Blue,
            true,
        )
        .unwrap();
    notes.update(4, "", Color::Green, true).unwrap();
    let frame = Frame::new(760, 664, 760 * 664).unwrap();
    let reader =
        TextReader::from_publication(book.into(), 0, DEFAULT_FONT, &frame, TextStyle::new(22))
            .unwrap();
    let mut view = ReadingView::new(
        ReaderScreen::new(reader, DEFAULT_FONT, 22),
        Some(Writes::default()),
        false,
        None,
        TestSink::default(),
    )
    .unwrap();
    view.tools = tools::Tools::new(Some(dir.path()), &view.screen);
    view.lifecycle(Cause::Open);
    let anchor = view.screen.anchor();
    assert_eq!(
        view.shortcut(Shortcut::Reader(ReaderAction::Marks), &frame),
        Change::Opened
    );
    let paint = |v: &dyn WindowView| {
        let mut pixels = vec![0u32; 1040 * 700];
        v.paint_shelf(&mut pixels, 1040, 0xfaf9f7, 0x22242a);
        pixels
    };
    let all = paint(&view);
    // All is entirely inside the left page gutter.
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 201, 108),
        Change::Redraw
    );
    assert_ne!(all, paint(&view));
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 79, 108),
        Change::Redraw
    );
    assert_eq!(all, paint(&view));
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 355, 108),
        Change::Redraw
    );
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 175, 260),
        Change::Redraw
    );
    let preview = paint(&view);
    assert_ne!(all, preview);
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 520, 660),
        Change::Redraw
    );
    assert_eq!(view.tools.note_draft().unwrap().0.mark, expected[2]);
    assert_eq!(view.command(Command::Back, &frame), Change::Redraw);
    assert_eq!(preview, paint(&view));
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 390, 657),
        Change::Redraw
    );
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 610, 660),
        Change::Redraw
    );
    let confirmation = paint(&view);
    assert_ne!(confirmation, preview);
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 610, 660),
        Change::None
    );
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 590, 450),
        Change::Redraw
    );
    assert_eq!(Marks::load(dir.path(), id).unwrap().entries(), expected);
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 610, 660),
        Change::Redraw
    );
    assert_eq!(confirmation, paint(&view));
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 740, 450),
        Change::Redraw
    );
    assert!(expected.pop().unwrap().end.is_some());
    assert_eq!(Marks::load(dir.path(), id).unwrap().entries(), expected);
    assert_eq!(view.screen.anchor(), anchor);
    assert!(view.store.as_ref().unwrap().0.is_empty());
    for _ in 0..2 {
        assert_eq!(
            handle_key(&mut view, &Key::Named(NamedKey::Tab), &frame),
            Change::Redraw
        );
    }
    assert_eq!(view.command(Command::Down, &frame), Change::Redraw);
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 965, 660),
        Change::Closed
    );
    assert_eq!(view.screen.anchor(), expected.last().unwrap().start);
    assert_eq!(view.store.unwrap().0, [view.screen.anchor()]);
    assert_eq!(
        view.events.log.iter().map(|e| e.cause).collect::<Vec<_>>(),
        [Cause::Open, Cause::Hidden, Cause::Jump, Cause::Shown]
    );
}

#[test]
fn paging_full_passage_sets_borrows_the_original_entries_without_heap_allocations() {
    use sinopia_device::annotations::{Filter, MAX_MARKS, Mark, bookmark};
    // Measure filtering and row resolution only, after storage and before rendering.
    for size in [MAX_MARKS, 4096] {
        let entries: Vec<_> = (0..size)
            .map(|i| {
                let byte_offset = (i / 2) as u64;
                Mark {
                    start: ReadingPosition {
                        chapter: Some(0),
                        byte_offset,
                    },
                    end: (i % 2 == 1).then_some(byte_offset + 1),
                    excerpt: "x".repeat(96),
                }
            })
            .collect();
        let measured = allocation_counter::measure(|| {
            assert_eq!(Filter::counts(&entries), [size, size / 2, size / 2]);
            for rows in [4, 6, 10] {
                let page = (size / 2 - 1) / rows;
                let (i, highlight) = Filter::Highlights
                    .page(&entries, page, rows)
                    .last()
                    .unwrap();
                assert_eq!(i, size - 1);
                assert_eq!(bookmark(&entries, highlight.start), Some(size - 2));
            }
        });
        assert_eq!(measured.count_total, 0);
    }
}

#[test]
fn compact_click_and_wide_preview_then_enter_reach_the_same_passage() {
    use crate::window::window_click;
    let bytes = include_bytes!("../../../../../examples/the-tide-clock.epub");
    let dir = tempfile::tempdir().unwrap();
    let expected = passages::install(dir.path(), bytes);
    let book = Publication::open(&bytes[..]).unwrap();
    let frame = Frame::new(560, 664, 560 * 664).unwrap();
    let reader =
        TextReader::from_publication(book.into(), 0, DEFAULT_FONT, &frame, TextStyle::new(22))
            .unwrap();
    let mut view = ReadingView::new(
        ReaderScreen::new(reader, DEFAULT_FONT, 22),
        Some(Writes::default()),
        false,
        None,
        TestSink::default(),
    )
    .unwrap();
    view.tools = tools::Tools::new(Some(dir.path()), &view.screen);
    view.lifecycle(Cause::Open);
    let anchor = view.screen.anchor();
    let marks = || Shortcut::Reader(ReaderAction::Marks);
    assert_eq!(view.shortcut(marks(), &frame), Change::Opened);
    // A wider window previews the third row without moving or saving.
    assert_eq!(
        window_click(&mut view, &frame, (1040, 700), 180, 332),
        Change::Redraw
    );
    assert_eq!(view.screen.anchor(), anchor);
    assert!(view.store.as_ref().unwrap().0.is_empty());
    assert_eq!(
        handle_key(&mut view, &Key::Named(NamedKey::Enter), &frame),
        Change::Closed
    );
    assert_eq!(view.screen.anchor(), expected[2].start);
    assert_eq!(view.store.as_ref().unwrap().0, [expected[2].start]);

    // Narrowing the window leaves the same 560-point book frame but
    // switches back to the compact list. A gutter click must be ignored.
    assert_eq!(view.shortcut(marks(), &frame), Change::Opened);
    assert_eq!(
        window_click(&mut view, &frame, (700, 700), 40, 302),
        Change::None
    );
    assert_eq!(
        window_click(&mut view, &frame, (700, 700), 180, 302),
        Change::Closed
    );
    assert_eq!(view.screen.anchor(), expected[2].start);
    assert_eq!(view.store.unwrap().0, [expected[2].start]);
}
