use super::*;
use sinopia_core::touch::Gesture::{Hold, Tap};
use winit::keyboard::NamedKey::{ArrowDown, ArrowRight, Enter, Escape, Tab};

#[test]
fn filtered_second_page_survives_reader_back_and_touch_reopen() {
    let temp = LibraryDir::new();
    for i in 0..PAGE {
        fs::write(
            temp.books().join(format!("a-tide-{i}.txt")),
            format!("Book {i}"),
        )
        .unwrap();
    }
    fs::write(temp.books().join("clock.epub"), EPUB).unwrap();
    fs::write(temp.books().join("unmarked.txt"), TEXT).unwrap();
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
    let mut app = temp.browser();
    while app.advance() {}
    named(&mut app, Tab, &frame); // Keep title order when recency changes.
    for _ in 0..PAGE {
        press(&mut app, "f", &frame);
        named(&mut app, ArrowDown, &frame);
    }
    let id = app.catalog.selected().unwrap().id.unwrap();
    press(&mut app, "f", &frame);
    press(&mut app, "v", &frame);
    press(&mut app, "/", &frame);
    press(&mut app, "tide", &frame);
    named(&mut app, Enter, &frame);
    assert!(app.reader.is_none());
    assert_eq!(app.catalog.navigation().selected(), Some(PAGE));
    let shelf = draw(&app, &mut frame);

    assert_eq!(named(&mut app, Enter, &frame), Change::Redraw);
    assert_eq!(named(&mut app, ArrowRight, &frame), Change::Turned);
    let passage = draw(&app, &mut frame);
    let save = temp.0.join(format!("progress/{id}.position"));
    assert_eq!(fs::read_to_string(&save).unwrap(), "2:1:0");
    // Back and Library must dismiss the foreground overlay first.
    assert_eq!(named(&mut app, Enter, &frame), Change::Opened);
    assert_eq!(named(&mut app, Escape, &frame), Change::Closed);
    assert_eq!(press(&mut app, "s", &frame), Change::Opened);
    let library = Tap(240, 780);
    assert_eq!(app.touch(library, &frame), Change::Closed);
    assert!(app.reader.is_some());
    assert_eq!(named(&mut app, Escape, &frame), Change::Redraw);
    assert!(app.reader.is_none());
    assert!(app.catalog.favourites_only);
    assert_eq!(app.catalog.search.query(), "tide");
    assert_eq!(app.catalog.selected().unwrap().id, Some(id));
    assert_eq!(app.catalog.navigation().selected(), Some(PAGE));
    assert!(draw(&app, &mut frame) == shelf);

    assert_eq!(app.touch(Tap(240, 90), &frame), Change::Redraw);
    assert!(draw(&app, &mut frame) == passage);
    assert_eq!(app.touch(library, &frame), Change::Redraw);
    assert!(draw(&app, &mut frame) == shelf);
    assert_eq!(fs::read_to_string(&save).unwrap(), "2:1:0");
    assert_eq!(named(&mut app, Escape, &frame), Change::Redraw);
    assert!(app.catalog.search.query().is_empty());
    assert_eq!(named(&mut app, Escape, &frame), Change::Exit);
}

#[test]
fn failed_open_and_unavailable_rows_keep_the_shelf_until_rescanned() {
    let temp = LibraryDir::new();
    let path = temp.books().join("clock.epub");
    fs::write(&path, EPUB).unwrap();
    let frame = Frame::new(480, 800, 384000).unwrap();
    let mut app = temp.browser();
    while app.advance() {}
    let id = app.catalog.selected().unwrap().id;

    // Disappeared since the last scan. A failed local load cannot start a
    // session or promote the selection to Continue Reading.
    fs::remove_file(&path).unwrap();
    assert_eq!(named(&mut app, Enter, &frame), Change::Redraw);
    assert!(app.reader.is_none());
    assert_eq!(app.catalog.selected().unwrap().id, id);
    assert!(app.catalog.message.is_some());

    // A valid file at a stale path would now open if the adapter retried
    // I/O for an unavailable row. Exercise direct tap and Book actions.
    for broken in [false, true] {
        if broken {
            fs::write(&path, b"invalid EPUB").unwrap();
        }
        press(&mut app, "r", &frame);
        while app.advance() {}
        let status = &app.catalog.selected().unwrap().availability;
        if broken {
            assert!(matches!(status, Availability::Unreadable(_)));
        } else {
            assert_eq!(*status, Availability::Missing);
        }
        fs::write(&path, EPUB).unwrap();
        if broken {
            assert_eq!(app.touch(Hold(240, 90), &frame), Change::Opened);
            named(&mut app, Enter, &frame);
        } else {
            app.touch(Tap(240, 90), &frame);
        }
        assert!(app.reader.is_none() && !app.menu_open() && !app.catalog.scanning);
        assert_eq!(app.catalog.navigation().selected(), Some(0));
        assert!(app.catalog.message.as_ref().unwrap().contains("rescan"));
        for directory in ["state", "statistics", "progress"] {
            assert!(!temp.0.join(directory).exists());
        }
    }
    press(&mut app, "r", &frame);
    while app.advance() {}
    assert_eq!(named(&mut app, Enter, &frame), Change::Redraw);
    assert!(app.reader.is_some());
    assert_eq!(named(&mut app, Escape, &frame), Change::Redraw);
    assert!(app.catalog.is_recent(app.catalog.selected().unwrap()));
}
