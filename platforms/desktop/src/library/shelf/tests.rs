use super::*;
use crate::library::tests::{EPUB, LibraryDir, TEXT};
use Command::*;
use std::{
    fs,
    time::{Duration, Instant},
};

fn settle(view: &mut dyn WindowView, frame: &Frame) {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let more = view.advance_with_frame(frame);
        if !more && !view.pending_work() {
            break;
        }
        assert!(Instant::now() < until);
        if !more {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn render(view: &dyn WindowView, frame: &Frame) -> Vec<u32> {
    let mut buffer = vec![0; frame.width() * frame.height()];
    view.paint_shelf(&mut buffer, frame.width(), 0xfefdfb, 0x101012);
    assert!(buffer.contains(&0x205ba5));
    buffer
}

#[test]
fn saved_progress_replaces_the_cached_preview_on_return_and_restart() {
    for (name, data) in [("sample.txt", TEXT), ("sample.epub", EPUB)] {
        let temp = LibraryDir::new();
        let path = temp.books().join(name);
        fs::write(&path, data).unwrap();
        let frame = Frame::new(640, 800, 512000).unwrap();
        let mut app = temp.browser();
        app.layout_shelf(&frame, 100);
        settle(&mut app, &frame);
        assert_eq!(app.shelf.cache.get(&path).unwrap().reading.percent, None);
        let first = render(&app, &frame);
        app.command(Select, &frame);
        assert_eq!(app.command(Right, &frame), Change::Turned);
        app.command(Back, &frame);
        assert!(app.shelf.cache.get(&path).is_none());
        app.lifecycle(sinopia_core::controls::Cause::Hidden);
        app.shortcut(Shortcut::Details, &frame);
        settle(&mut app, &frame);
        let preview = app.shelf.cache.get(&path).unwrap();
        let percentage = preview.reading.percent.unwrap();
        assert!((1..100).contains(&percentage));
        assert!(preview.reading.location.is_some());
        let details = render(&app, &frame);
        app.lifecycle(sinopia_core::controls::Cause::Shown);
        app.command(Back, &frame);
        let after = render(&app, &frame);
        assert_ne!(first, after);
        assert_ne!(after, details);
        drop(app);
        let mut resumed = temp.browser();
        resumed.layout_shelf(&frame, 100);
        settle(&mut resumed, &frame);
        assert_eq!(
            resumed.shelf.cache.get(&path).unwrap().reading.percent,
            Some(percentage)
        );
        resumed.shortcut(Shortcut::Continue, &frame);
        assert_eq!(resumed.catalog.len(), 1);
        resumed.shortcut(Shortcut::Finished, &frame);
        assert_eq!(resumed.catalog.len(), 0);
        resumed.command(Back, &frame);
        assert_eq!(resumed.catalog.len(), 1);
    }
}

#[test]
fn create_assign_filter_rename_and_confirm_delete_without_changing_books() {
    let temp = LibraryDir::new();
    let path = temp.books().join("story.epub");
    fs::write(&path, EPUB).unwrap();
    fs::write(temp.books().join("z.txt"), TEXT).unwrap();
    let frame = Frame::new(320, 400, 128000).unwrap();
    let mut app = temp.browser();
    app.layout_shelf(&frame, 100);
    settle(&mut app, &frame);
    app.shortcut(Shortcut::Details, &frame);
    app.command(Right, &frame);
    app.command(Select, &frame);
    app.command(Select, &frame);
    assert!(app.search_focused());
    app.search_key(&Key::Character("Été".into()), &frame);
    app.search_key(&Key::Named(NamedKey::Enter), &frame);
    assert!(
        app.catalog
            .in_collection(0, app.catalog.selected().unwrap())
    );
    app.command(Back, &frame);
    app.command(Back, &frame);
    drop(app);
    let mut app = temp.browser();
    app.layout_shelf(&frame, 100);
    settle(&mut app, &frame);
    app.shortcut(Shortcut::Collections, &frame);
    app.command(Down, &frame);
    app.command(Select, &frame);
    assert_eq!(app.catalog.len(), 1);
    assert_eq!(
        app.catalog.selected().unwrap().locations.as_slice(),
        std::slice::from_ref(&path)
    );
    app.shortcut(Shortcut::Collections, &frame);
    app.command(Down, &frame);
    app.command(Right, &frame);
    app.command(Down, &frame);
    app.command(Select, &frame);
    app.search_key(&Key::Named(NamedKey::Clear), &frame);
    app.search_key(&Key::Character("Winter".into()), &frame);
    app.search_key(&Key::Named(NamedKey::Enter), &frame);
    assert_eq!(app.catalog.collections()[0].name(), "Winter");
    app.command(Down, &frame);
    app.command(Right, &frame);
    app.command(Down, &frame);
    app.command(Down, &frame);
    app.command(Select, &frame);
    assert!(matches!(app.shelf.panel, Some(Panel::Delete(0))));
    app.command(Select, &frame); // Cancel by default.
    assert_eq!(app.catalog.collections().len(), 1);
    app.command(Down, &frame);
    app.command(Down, &frame);
    app.command(Select, &frame);
    app.command(Down, &frame);
    app.command(Select, &frame);
    assert!(app.catalog.collections().is_empty());
    assert_eq!(app.catalog.len(), 2);
    assert_eq!(fs::read(path).unwrap(), EPUB);
    assert!(app.reader.is_none());
}

#[test]
fn grid_list_reflow_pointer_and_background_navigation_agree_on_the_selected_book() {
    let temp = LibraryDir::new();
    for i in 0..41 {
        fs::write(
            temp.books().join(format!("Book {i:02}.txt")),
            format!("Story {i}"),
        )
        .unwrap();
    }
    let mut app = temp.browser();
    let frame = Frame::new(1280, 1600, 2048000).unwrap();
    app.layout_shelf(&frame, 200);
    while app.catalog.advance() {}
    assert_eq!(app.catalog.navigation().visible(), 0..6);
    app.advance();
    app.command(Turn(Input::Next), &frame);
    settle(&mut app, &frame);
    app.command(Down, &frame);
    app.command(Right, &frame);
    assert_eq!(app.catalog.navigation().selected(), Some(10));
    let grid = render(&app, &frame);
    let tap = |s: &Shelf, hit| {
        let rect = s
            .hits
            .borrow()
            .iter()
            .find(|(_, target)| *target == hit)
            .unwrap()
            .0;
        Gesture::Tap((rect.0 * 2 + rect.2) as u16, (rect.1 * 2 + rect.3) as u16)
    };
    app.touch(tap(&app.shelf, Hit::Grid(false)), &frame);
    assert!(app.shelf.list);
    assert_eq!(app.catalog.navigation().selected(), Some(10));
    let list = render(&app, &frame);
    assert_ne!(list, grid);
    app.touch(tap(&app.shelf, Hit::Info(1)), &frame);
    assert!(app.reader.is_none() && app.shelf.modal());
    assert_eq!(app.catalog.navigation().focus_in_page(), Some(1));
    app.command(Back, &frame);
    render(&app, &frame);
    app.touch(tap(&app.shelf, Hit::Open(0)), &frame);
    assert!(app.reader.is_some());
    app.command(Back, &frame);
    drop(app);
    let mut app = temp.browser();
    for (w, h, scale) in [(320, 400, 100), (801, 600, 125), (1440, 900, 100)] {
        let frame = Frame::new(w, h, 2048000).unwrap();
        app.layout_shelf(&frame, scale);
        assert!(app.shelf.list);
        settle(&mut app, &frame);
        render(&app, &frame);
        app.shortcut(Shortcut::Grid, &frame);
        settle(&mut app, &frame);
        render(&app, &frame);
        app.shortcut(Shortcut::List, &frame);
    }
}

#[test]
fn opening_a_file_before_choosing_a_folder_and_dropping_a_second_both_feed_continue() {
    let temp = LibraryDir::new();
    let path = temp.books().join("sample.txt");
    let other = temp.books().join("other.epub");
    fs::write(&path, TEXT).unwrap();
    fs::write(&other, EPUB).unwrap();
    let frame = Frame::new(640, 800, 512000).unwrap();
    let mut app = temp.browser();
    let id = sinopia_core::BookId::for_text(std::str::from_utf8(TEXT).unwrap());
    super::super::remember_open(app.state.as_deref(), &path, id);
    drop(app);
    app = temp.browser();
    app.layout_shelf(&frame, 100);
    settle(&mut app, &frame);
    app.shortcut(Shortcut::Continue, &frame);
    assert_eq!(app.catalog.len(), 1);
    assert_eq!(app.catalog.selected().unwrap().locations, [path]);
    app.open_path(other.clone(), &frame);
    app.command(Back, &frame);
    assert_eq!(app.catalog.len(), 2);
    assert_eq!(app.catalog.selected().unwrap().locations, [other]);
}

#[test]
fn unavailable_progress_is_distinct_from_a_verified_empty_store() {
    let temp = LibraryDir::new();
    let path = temp.books().join("sample.epub");
    fs::write(&path, EPUB).unwrap();
    let frame = Frame::new(640, 800, 512000).unwrap();
    let mut app = temp.browser();
    app.layout_shelf(&frame, 100);
    for expected in ["Not started", "Progress unavailable"] {
        settle(&mut app, &frame);
        let preview = app.shelf.cache.get(&path).unwrap();
        let book = app.catalog.selected().unwrap();
        assert_eq!(
            paint::progress(&app.catalog, book, Some(preview)),
            (expected.into(), None)
        );
        // A regular file cannot be used as the progress directory.
        app.shelf.cache.progress = Some(path.clone());
        app.shelf.cache.clear();
    }
}
