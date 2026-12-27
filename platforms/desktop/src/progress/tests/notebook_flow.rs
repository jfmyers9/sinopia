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
