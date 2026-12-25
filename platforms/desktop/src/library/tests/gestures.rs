use super::*;
use sinopia_core::touch::Gesture::{Hold, Swipe, Tap};

#[test]
fn tap_opens_the_visible_row_on_a_partial_page_in_either_orientation() {
    for (width, height) in [(480, 800), (800, 480)] {
        let temp = LibraryDir::new();
        for i in 0..7 {
            fs::write(temp.books().join(format!("{i}.txt")), format!("Book {i}")).unwrap();
        }
        let mut frame = Frame::new(width, height, 384000).unwrap();
        let mut app = temp.browser();
        while app.advance() {}
        app.shortcut(Shortcut::Order, &frame);
        assert_eq!(app.touch(Swipe(Direction::Up), &frame), Change::Redraw);
        assert_eq!(app.catalog.navigation().selected(), Some(5));
        assert_eq!(app.touch(Swipe(Direction::Down), &frame), Change::Redraw);
        assert_eq!(app.catalog.navigation().selected(), Some(0));
        app.touch(Swipe(Direction::Up), &frame);
        draw(&app, &mut frame);
        for miss in [Tap(11, 140), Tap(240, 204), Hold(240, 300)] {
            assert_eq!(app.touch(miss, &frame), Change::None);
            assert_eq!(app.catalog.navigation().selected(), Some(5));
        }
        assert_eq!(app.touch(Tap(240, 140), &frame), Change::Redraw);
        assert!(app.reader.is_some());
        assert_eq!(app.catalog.selected().unwrap().title, "6.txt");
        app.command(Back, &frame);
        assert_eq!(app.catalog.navigation().selected(), Some(6));
    }
}

#[test]
fn hold_targets_a_book_and_actions_cannot_leak_through_to_the_shelf() {
    let temp = LibraryDir::new();
    fs::write(temp.books().join("a.txt"), TEXT).unwrap();
    fs::write(temp.books().join("b.epub"), EPUB).unwrap();
    let mut app = temp.browser();
    while app.advance() {}
    let mut frame = Frame::new(480, 800, 384000).unwrap();
    let before = draw(&app, &mut frame);
    assert_eq!(app.touch(Hold(220, 150), &frame), Change::Opened);
    assert!(app.menu_open());
    assert_ne!(draw(&app, &mut frame), before);
    assert_eq!(app.catalog.selected().unwrap().title, "The Tide Clock");
    for miss in [
        Tap(240, 100),
        Tap(0, 400),
        Hold(240, 400),
        Swipe(Direction::Up),
    ] {
        assert_eq!(app.touch(miss, &frame), Change::None);
        assert!(app.menu_open() && app.reader.is_none());
    }
    assert_eq!(app.shortcut(Shortcut::Rescan, &frame), Change::None);
    // EPUB Actions::book has 5 rows when `networking` is enabled ("KOReader sync…"),
    // or 4 rows without it. Compute row center y directly from list_row geometry.
    let row_y = |count: usize, row: usize| -> u16 {
        let unit = (frame.width().min(frame.height()) / 20).min(frame.height() / (count * 2 + 5));
        let first = (frame.height() - (2 * count + 4) * unit) / 2 + 3 * unit;
        (first + row * 2 * unit + unit) as u16
    };
    let epub_rows = if cfg!(feature = "networking") { 5 } else { 4 };
    let library_rows = if cfg!(feature = "networking") { 10 } else { 8 };

    assert_eq!(
        app.touch(Tap(240, row_y(epub_rows, 1)), &frame),
        Change::Redraw
    );
    assert!(app.catalog.is_favourite(app.catalog.selected().unwrap()));
    app.touch(Hold(220, 150), &frame);
    app.touch(Tap(240, row_y(epub_rows, 2)), &frame);
    assert!(app.catalog.is_finished(app.catalog.selected().unwrap()));
    assert!(!app.menu_open());
    assert!(!temp.0.join("progress").exists());

    // The footer opens library options even if a filter empties the shelf.
    app.touch(Tap(200, 780), &frame);
    app.touch(Tap(240, row_y(library_rows, 1)), &frame);
    assert!(app.catalog.favourites_only);
    app.touch(Hold(240, 90), &frame);
    app.touch(Tap(240, row_y(epub_rows, 1)), &frame);
    assert!(app.catalog.selected().is_none());
    assert_eq!(app.touch(Tap(240, 90), &frame), Change::None);
    app.touch(Tap(80, 24), &frame);
    app.touch(Tap(240, row_y(library_rows, 1)), &frame);
    assert_eq!(app.catalog.selected().unwrap().title, "The Tide Clock");
    app.touch(Hold(240, 150), &frame);
    app.touch(Tap(240, row_y(epub_rows, 0)), &frame);
    assert!(app.reader.is_some());
    app.command(Back, &frame);
}

#[test]
fn options_pause_scans_and_isolate_search_and_statistics() {
    let temp = LibraryDir::new();
    for i in 0..16 {
        fs::write(temp.books().join(format!("{i}.txt")), TEXT).unwrap();
    }
    let mut app = temp.browser();
    let frame = Frame::new(480, 800, 384000).unwrap();
    let row_y = |count: usize, row: usize| -> u16 {
        let unit = (frame.width().min(frame.height()) / 20).min(frame.height() / (count * 2 + 5));
        let first = (frame.height() - (2 * count + 4) * unit) / 2 + 3 * unit;
        (first + row * 2 * unit + unit) as u16
    };
    let library_rows = if cfg!(feature = "networking") { 10 } else { 8 };
    assert!(app.advance());
    assert_eq!(app.touch(Tap(240, 780), &frame), Change::Opened);
    assert!(!app.advance());
    assert!(app.catalog.scanning);
    assert_eq!(app.command(Back, &frame), Change::Closed);
    while app.advance() {}
    // Row 3 (Search), Row 4 (All book statistics).
    app.touch(Tap(240, 780), &frame);
    app.touch(Tap(240, row_y(library_rows, 3)), &frame);
    assert!(app.search_focused());
    assert_eq!(app.touch(Swipe(Direction::Up), &frame), Change::None);
    app.touch(Tap(240, 90), &frame);
    assert!(!app.search_focused() && app.reader.is_none());
    app.statistics = Statistics::new(None);
    app.touch(Tap(240, 780), &frame);
    app.touch(Tap(240, row_y(library_rows, 4)), &frame);
    assert!(app.overview.is_some());
    assert_eq!(app.touch(Tap(240, 90), &frame), Change::None);
    assert_eq!(app.touch(Swipe(Direction::Up), &frame), Change::None);
    assert!(app.overview.is_some() && app.reader.is_none());
    assert_eq!(app.touch(Tap(240, 448), &frame), Change::Closed);
    assert!(!app.menu_open());
    assert_eq!(app.catalog.navigation().selected(), Some(0));
}

#[test]
fn reader_owns_gestures_until_library_exit_closes_it_once() {
    use sinopia_core::{Card, touch::PageAction};
    use std::{cell::Cell, rc::Rc};

    struct Reader(Rc<Cell<usize>>);
    impl WindowView for Reader {
        fn content(&self) -> &dyn View {
            &Card::Cover
        }
        fn command(&mut self, _: Command, _: &Frame) -> Change {
            panic!("reader must receive the gesture directly");
        }
        fn touch(&mut self, gesture: Gesture, frame: &Frame) -> Change {
            match touch::page(frame, gesture) {
                Some(PageAction::Library) => Change::Exit,
                Some(PageAction::Turn(_)) => Change::Turned,
                _ => Change::None,
            }
        }
        fn lifecycle(&mut self, cause: Cause) {
            if cause == Cause::Close {
                self.0.set(self.0.get() + 1);
            }
        }
    }

    let temp = LibraryDir::new();
    let mut app = temp.browser();
    let frame = Frame::new(480, 800, 384000).unwrap();
    let closes = Rc::new(Cell::new(0));
    app.reader = Some(Box::new(Reader(closes.clone())));
    assert_eq!(app.touch(Swipe(Direction::Left), &frame), Change::Turned);
    assert_eq!(app.touch(Hold(240, 90), &frame), Change::None);
    assert_eq!(app.touch(Tap(240, 780), &frame), Change::Redraw);
    assert!(app.reader.is_none() && !app.menu_open());
    assert_eq!(closes.get(), 1);
    app.lifecycle(Cause::Close);
    assert_eq!(closes.get(), 1);
}

#[test]
fn touch_in_a_real_epub_returns_to_the_shelf_and_reopens_the_same_passage() {
    let temp = LibraryDir::new();
    fs::write(temp.books().join("clock.epub"), EPUB).unwrap();
    let mut frame = Frame::new(480, 800, 384000).unwrap();
    let mut app = temp.browser();
    while app.advance() {}
    draw(&app, &mut frame);
    let open = Tap(240, 90);
    assert_eq!(app.touch(open, &frame), Change::Redraw);
    let page = draw(&app, &mut frame);
    assert_eq!(app.touch(Swipe(Direction::Left), &frame), Change::Turned);
    let turned = draw(&app, &mut frame);
    assert_ne!(page, turned);
    assert_eq!(app.touch(Tap(240, 400), &frame), Change::Opened);
    assert_eq!(app.touch(Swipe(Direction::Left), &frame), Change::None);
    assert_eq!(app.touch(Tap(350, 304), &frame), Change::Redraw);
    assert_eq!(app.touch(Tap(240, 496), &frame), Change::Reflow);
    let reflowed = draw(&app, &mut frame);
    assert_ne!(turned, reflowed);
    assert_eq!(app.touch(Tap(240, 60), &frame), Change::Opened);
    assert!(app.statistics_title().is_some());
    assert_eq!(app.touch(Tap(240, 400), &frame), Change::Closed);
    assert_eq!(app.touch(Tap(240, 760), &frame), Change::Redraw);
    assert!(app.reader.is_none());
    drop(app);
    let mut app = temp.browser();
    while app.advance() {}
    assert_eq!(app.touch(open, &frame), Change::Redraw);
    assert_eq!(draw(&app, &mut frame), reflowed);
}
