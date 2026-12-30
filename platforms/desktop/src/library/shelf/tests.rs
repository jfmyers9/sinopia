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

#[test]
fn watched_shelf_defers_refresh_while_reading_then_restores_and_forgets_only_paths() {
    use crate::library::sources::Edit;
    let temp = LibraryDir::new();
    let root = temp.books();
    let extra = temp.books().with_file_name("External");
    let nested = extra.join("Fiction");
    fs::create_dir_all(&nested).unwrap();
    let extra = extra.canonicalize().unwrap();
    let novel = nested.join("novel.epub");
    fs::write(&novel, EPUB).unwrap();
    fs::write(root.join("one.txt"), TEXT).unwrap();
    let frame = Frame::new(640, 800, 512000).unwrap();
    let mut app = temp.browser();
    app.layout_shelf(&frame, 100);
    app.edit_sources(Edit::Watch(extra.clone())).unwrap();
    settle(&mut app, &frame);
    assert_eq!(app.catalog.len(), 1);
    app.shelf.show(Some(Panel::Folders));
    let before = render(&app, &frame);
    app.command(Down, &frame);
    app.command(Select, &frame);
    assert_ne!(before, render(&app, &frame));
    assert!(app.catalog.sources.recursive);
    app.command(Back, &frame);
    app.command(Back, &frame);
    settle(&mut app, &frame);
    assert_eq!(app.catalog.len(), 2);
    app.command(Select, &frame);
    assert_eq!(app.command(Right, &frame), Change::Turned);
    let passage = app.reading_status().unwrap().book_permille;
    let now = Instant::now() + Duration::from_secs(1);
    fs::write(extra.join("another.txt"), "other book").unwrap();
    assert!(app.watch_library(now).is_none());
    assert_eq!(app.reading_status().unwrap().book_permille, passage);
    app.command(Back, &frame);
    assert_eq!(app.watch_library(now), Some(now));
    settle(&mut app, &frame);
    assert_eq!(app.catalog.len(), 3);
    assert!(app.catalog.is_recent(app.catalog.selected().unwrap()));
    drop(app);

    let mut app = temp.browser();
    app.layout_shelf(&frame, 100);
    settle(&mut app, &frame);
    assert_eq!(app.catalog.len(), 3);
    assert!(app.catalog.sources.recursive);
    let later = now + Duration::from_secs(1);
    assert!(app.watch_library(later).unwrap() > later);
    app.edit_sources(Edit::Remove(extra)).unwrap();
    settle(&mut app, &frame);
    assert_eq!(app.catalog.len(), 1);
    assert_eq!(fs::read(&novel).unwrap(), EPUB);
    let mut reopened = temp.browser();
    settle(&mut reopened, &frame);
    assert_eq!(reopened.catalog.len(), 1);
}

#[cfg(target_os = "macos")]
#[test]
fn external_recent_reopens_saved_page_and_library_copy_survives_removing_original() {
    for (name, bytes) in [("outside.epub", EPUB), ("outside.txt", TEXT)] {
        let temp = LibraryDir::new();
        let downloads = temp.books().with_file_name("Downloads");
        fs::create_dir(&downloads).unwrap();
        let source = downloads.join(name);
        fs::write(&source, bytes).unwrap();
        let mut frame = Frame::new(480, 800, 384_000).unwrap();
        let mut app = temp.browser();
        settle(&mut app, &frame);
        assert_eq!(app.open_path(source.clone(), &frame), Change::Redraw);
        let id = app.current_book().unwrap().1;
        assert_eq!(app.command(Right, &frame), Change::Turned);
        app.draw(&mut frame);
        let passage = frame.pixels().to_vec();
        app.lifecycle(sinopia_core::controls::Cause::Close);
        drop(app);

        let mut app = temp.browser();
        settle(&mut app, &frame);
        assert_eq!(app.catalog.len(), 0);
        assert!(app.current_book().is_none());
        // Open Recent passes the external path through the Finder-open route.
        app.open_path(source.clone(), &frame);
        assert_eq!(app.current_book(), Some((source.as_path(), id)));
        app.draw(&mut frame);
        assert!(frame.pixels() == passage);
        let copy = crate::library::import::copy_book(&source, id, &temp.books()).unwrap();
        app.book_added(&copy, id).unwrap();
        assert_eq!(app.current_book(), Some((source.as_path(), id)));
        app.draw(&mut frame);
        assert!(frame.pixels() == passage);
        app.command(Back, &frame);
        settle(&mut app, &frame);
        drop(app);
        fs::remove_file(&source).unwrap();
        let mut app = temp.browser();
        settle(&mut app, &frame);
        app.shortcut(Shortcut::Continue, &frame);
        assert_eq!(app.catalog.len(), 1);
        app.command(Select, &frame);
        assert_eq!(app.current_book(), Some((copy.as_path(), id)));
        app.draw(&mut frame);
        assert!(frame.pixels() == passage);
    }
}

#[test]
fn compact_folder_panel_shows_two_folders_and_keeps_the_pager_clear() {
    let temp = LibraryDir::new();
    let mut app = temp.browser();
    let frame = Frame::new(320, 360, 320 * 360).unwrap();
    app.layout_shelf(&frame, 100);
    app.catalog.sources.folders = ["Fiction", "History", "Travel"]
        .map(|name| temp.books().with_file_name(name))
        .into();
    app.shelf.show(Some(Panel::Folders));
    render(&app, &frame);
    {
        let hits = app.shelf.hits.borrow();
        let rect = |hit| hits.iter().find(|(_, h)| *h == hit).unwrap().0;
        let last = rect(Hit::Item(3));
        assert!(last.1 + last.3 < rect(Hit::Page(Input::Next)).1);
    }
    app.command(Turn(Input::Next), &frame);
    render(&app, &frame);
    assert!(
        app.shelf
            .hits
            .borrow()
            .iter()
            .any(|(_, h)| *h == Hit::Item(4))
    );
}

#[cfg(target_os = "macos")]
#[test]
fn accessibility_tracks_painted_rows_and_rejects_stale_actions() {
    let temp = LibraryDir::new();
    for i in 0..12 {
        fs::write(temp.books().join(format!("Book {i:02}.txt")), TEXT).unwrap();
    }
    let mut app = temp.browser();
    let frame = Frame::new(1280, 1600, 2048000).unwrap();
    app.layout_shelf(&frame, 200);
    while app.catalog.advance() {}
    settle(&mut app, &frame);
    render(&app, &frame);
    let page = app.accessible_page(&frame);
    assert_eq!(page.items.len(), 6);
    assert_eq!(page.context, "shelf");
    assert!(page.frames[0][2] > 0.0);
    assert_ne!(page.action(&mut app, &frame, "ax-next", ""), Change::None);
    assert_eq!(page.action(&mut app, &frame, "ax-open", "1"), Change::None);
    assert!(app.reader.is_none());
    render(&app, &frame);
    let second = app.accessible_page(&frame);
    assert_eq!(
        second.action(&mut app, &frame, "ax-open", "999"),
        Change::None
    );
    assert_ne!(
        second.action(&mut app, &frame, "ax-open", "1"),
        Change::None
    );
    assert_eq!(app.current_book().unwrap().0, second.books[1].0);
}

#[test]
fn stale_first_copy_keeps_the_second_preview_position_and_reader() {
    let temp = LibraryDir::new();
    let first = temp.books().join("a.epub");
    let second = temp.books().join("b.epub");
    fs::write(&first, EPUB).unwrap();
    fs::write(&second, EPUB).unwrap();
    let frame = Frame::new(640, 800, 512000).unwrap();
    let mut app = temp.browser();
    while app.catalog.advance() {}
    assert_eq!(app.catalog.len(), 1);
    assert_eq!(app.catalog.selected().unwrap().locations[0], first);
    let id = app.catalog.selected().unwrap().id.unwrap();
    app.command(Select, &frame);
    assert_eq!(app.command(Right, &frame), Change::Turned);
    let mut rendered = Frame::new(640, 800, 512000).unwrap();
    app.draw(&mut rendered);
    let passage = rendered.pixels().to_vec();
    app.command(Back, &frame);
    fs::remove_file(&first).unwrap();
    app.layout_shelf(&frame, 100);
    for replaced in [false, true] {
        if replaced {
            fs::write(
                &first,
                include_bytes!("../../../tests/fixtures/navigation.epub"),
            )
            .unwrap();
            app.shelf.cache.clear();
        }
        settle(&mut app, &frame);
        let preview = app.shelf.cache.get(&first).unwrap();
        assert_eq!(preview.source.as_ref(), Some(&second));
        assert_eq!(preview.reading.id, Some(id));
        assert!(preview.reading.percent.unwrap() > 0);
        app.command(Select, &frame);
        let active = app.active_book.as_ref().unwrap();
        assert_eq!((&active.0, active.2), (&second, id));
        app.draw(&mut rendered);
        assert!(rendered.pixels() == passage);
        app.command(Back, &frame);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn accessibility_book_search_contents_note_and_export() {
    use crate::window::ReaderAction;
    use sinopia_appkit::accessibility::Role;
    let temp = LibraryDir::new();
    fs::write(temp.books().join("book.epub"), EPUB).unwrap();
    let mut app = temp.browser();
    let frame = Frame::new(640, 800, 512000).unwrap();
    app.layout_shelf(&frame, 100);
    settle(&mut app, &frame);
    render(&app, &frame);
    let press = |app: &mut dyn WindowView, name: &str| {
        let page = app.accessible_page(&frame);
        let i = page
            .items
            .iter()
            .position(|s| s.starts_with(name))
            .unwrap_or_else(|| panic!("missing {name} in {:?}", page.items));
        assert_ne!(
            page.action(app, &frame, "ax-open", &i.to_string()),
            Change::None,
            "{name}"
        );
    };
    app.shortcut(Shortcut::Search, &frame);
    app.paste_text("tide", &frame);
    settle(&mut app, &frame);
    let query = app.accessible_page(&frame);
    assert_eq!(query.context, "library-search");
    assert!(matches!(&query.roles[query.selected],Role::Input{value,..} if value=="tide"));
    press(&mut app, "Show results");
    let page = app.accessible_page(&frame);
    page.action(&mut app, &frame, "ax-open", "0");
    assert_eq!(app.accessible_page(&frame).context, "reader");
    app.shortcut(Shortcut::Contents, &frame);
    assert_eq!(app.accessible_page(&frame).context, "contents");
    press(&mut app, "Close");
    app.shortcut(Shortcut::Search, &frame);
    app.paste_text("the", &frame);
    settle(&mut app, &frame);
    let page = app.accessible_page(&frame);
    assert_eq!(page.context, "find");
    assert!(matches!(&page.roles[page.selected],Role::Input{value,..} if value=="the"));
    press(&mut app, "Match 2,");
    assert_eq!(app.accessible_page(&frame).context, "reader");
    app.shortcut(Shortcut::Notebook, &frame);
    let note = app.accessible_page(&frame);
    assert_eq!(note.context, "note-edit");
    assert_eq!(
        note.action(&mut app, &frame, "ax-replace", "0:📚: text"),
        Change::Redraw
    );
    assert_eq!(
        note.action(&mut app, &frame, "ax-replace", "0:stale"),
        Change::None
    );
    let note = app.accessible_page(&frame);
    assert_eq!(
        note.action(&mut app, &frame, "ax-set-selection", "0:1:4"),
        Change::None
    );
    assert_eq!(
        note.action(&mut app, &frame, "ax-set-selection", "0:0:4"),
        Change::Redraw
    );
    let note = app.accessible_page(&frame);
    assert_eq!(
        note.action(&mut app, &frame, "ax-replace", "0:Edited"),
        Change::Redraw
    );
    press(&mut app, "Save note");
    let saved = app.accessible_page(&frame);
    assert_eq!(saved.context, "reader", "{:?}", saved.items);
    app.shortcut(Shortcut::Reader(ReaderAction::Marks), &frame);
    let page = app.accessible_page(&frame);
    assert_eq!(page.context, "marks");
    assert!(page.items[page.selected].contains("Edited: text"));
    let i = page
        .items
        .iter()
        .position(|s| s.starts_with("Export"))
        .unwrap()
        .to_string();
    assert!(page.export(&app, &frame, &i));
    let mut out = tempfile::tempfile().unwrap();
    assert_eq!(app.notebook_export(&mut out).unwrap(), 1);
    press(&mut app, "Remove selected");
    assert!(!page.export(&app, &frame, &i));
    press(&mut app, "Cancel");
    press(&mut app, "Close");
    app.shortcut(Shortcut::Dictionary, &frame);
    assert_eq!(app.accessible_page(&frame).context, "lookup");
    press(&mut app, "Close");
}

#[test]
fn wide_inspector_uses_keyboard_focus_and_shared_book_actions() {
    let temp = LibraryDir::new();
    fs::write(temp.books().join("clock.epub"), EPUB).unwrap();
    fs::write(temp.books().join("story.txt"), TEXT).unwrap();
    let mut app = temp.browser();
    let frame = Frame::new(1200, 800, 960000).unwrap();
    app.layout_shelf(&frame, 100);
    settle(&mut app, &frame);
    let mut old = render(&app, &frame);
    let tap = |s: &Shelf, hit| {
        let r = s
            .hits
            .borrow()
            .iter()
            .find(|(_, target)| *target == hit)
            .unwrap()
            .0;
        assert!(matches!(hit, Hit::Inspect(_)) || (r.0 >= 896 && r.1 + r.3 < 756));
        Gesture::Tap((r.0 + r.2 / 2) as u16, (r.1 + r.3 / 2) as u16)
    };
    app.command(Right, &frame);
    let selected = app.catalog.selected().unwrap().locations[0].clone();
    let next = render(&app, &frame);
    assert!(
        old.as_chunks::<1200>()
            .0
            .iter()
            .zip(next.as_chunks::<1200>().0)
            .any(|(a, b)| a[896..] != b[896..])
    );
    app.touch(tap(&app.shelf, Hit::Inspect(0)), &frame);
    assert_ne!(selected, app.catalog.selected().unwrap().locations[0]);
    render(&app, &frame);
    app.touch(tap(&app.shelf, Hit::Inspect(1)), &frame);
    assert_eq!(selected, app.catalog.selected().unwrap().locations[0]);
    render(&app, &frame);
    app.touch(tap(&app.shelf, Hit::ToggleFavourite), &frame);
    assert!(app.catalog.is_favourite(app.catalog.selected().unwrap()));
    assert!(app.reader.is_none());
    render(&app, &frame);
    app.touch(tap(&app.shelf, Hit::ReadSelected), &frame);
    assert!(app.reader.is_some());
    assert_eq!(app.command(Right, &frame), Change::Turned);
    app.command(Back, &frame);
    app.shortcut(Shortcut::Continue, &frame);
    settle(&mut app, &frame);
    assert_eq!(app.catalog.selected().unwrap().locations[0], selected);
    old = render(&app, &frame);
    app.touch(tap(&app.shelf, Hit::ToggleFinished), &frame);
    assert_eq!(app.catalog.len(), 0);
    assert!(old != render(&app, &frame));
    app.shelf_hit(Hit::Finished, &frame);
    assert_eq!(app.catalog.selected().unwrap().locations[0], selected);
    assert!(app.catalog.is_favourite(app.catalog.selected().unwrap()));
    let narrow = Frame::new(640, 800, 512000).unwrap();
    app.layout_shelf(&narrow, 100);
    render(&app, &narrow);
    assert!(
        app.shelf
            .hits
            .borrow()
            .iter()
            .all(|(_, h)| *h != Hit::ReadSelected)
    );
}

#[test]
fn statistics_chart_and_session_tabs_leave_the_reader_and_library_in_place() {
    let temp = LibraryDir::new();
    fs::write(temp.books().join("sample.epub"), EPUB).unwrap();
    let mut app = temp.browser();
    let frame = Frame::new(1100, 730, 803000).unwrap();
    app.layout_shelf(&frame, 100);
    settle(&mut app, &frame);
    let selected = app.catalog.selected().unwrap().locations.clone();
    app.command(Select, &frame);
    assert_eq!(app.command(Right, &frame), Change::Turned);
    let position = app.reading_status().unwrap().book_permille;
    assert_eq!(app.shortcut(Shortcut::Statistics, &frame), Change::Opened);
    let book = render(&app, &frame);
    let tap = Gesture::Tap;
    assert_eq!(app.touch(tap(998, 145), &frame), Change::Redraw);
    assert!(app.statistics_title().unwrap().contains("This session  •"));
    assert_ne!(render(&app, &frame), book);
    assert_eq!(app.touch(tap(804, 145), &frame), Change::Redraw);
    assert_eq!(render(&app, &frame), book);
    assert_eq!(app.touch(tap(994, 42), &frame), Change::Closed);
    assert_eq!(app.reading_status().unwrap().book_permille, position);
    app.command(Back, &frame);
    settle(&mut app, &frame);
    render(&app, &frame);
    assert_eq!(app.touch(tap(858, 28), &frame), Change::Opened);
    settle(&mut app, &frame);
    let original = render(&app, &frame);
    assert!(app.statistics_title().unwrap().contains("Page turns   1"));
    if !app
        .statistics_title()
        .unwrap()
        .contains("Local date unavailable")
    {
        assert_eq!(app.command(Left, &frame), Change::Redraw);
        assert_ne!(render(&app, &frame), original);
        assert_eq!(app.touch(tap(668, 325), &frame), Change::Redraw);
        assert_eq!(render(&app, &frame), original);
    }
    // A declined resize keeps the old frame, but the dashboard covers
    // the full window. The back button is beyond the old right edge.
    assert_eq!(
        crate::window::window_click(&mut app, &frame, (1460, 780), 1300, 42),
        Change::Closed
    );
    assert_eq!(app.catalog.selected().unwrap().locations, selected);
}

#[cfg(feature = "networking")]
#[test]
fn catalog_and_sync_header_buttons_open_the_same_panels_as_shortcuts() {
    let temp = LibraryDir::new();
    fs::write(temp.books().join("sample.epub"), EPUB).unwrap();
    let frame = Frame::new(1000, 720, 720000).unwrap();
    let mut app = temp.browser();
    app.layout_shelf(&frame, 100);
    settle(&mut app, &frame);
    for (x, shortcut) in [(590, Shortcut::Opds), (685, Shortcut::Sync)] {
        render(&app, &frame);
        assert_eq!(app.touch(Gesture::Tap(x, 28), &frame), Change::Opened);
        assert!(app.service_title().is_some());
        render(&app, &frame);
        assert_eq!(app.shortcut(shortcut, &frame), Change::Closed);
        assert!(app.service_title().is_none());
    }
}
