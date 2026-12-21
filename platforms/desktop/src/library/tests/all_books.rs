use super::*;
use sinopia_core::ReadingPosition;
use sinopia_statistics::{Cause as Action, Event, FileStore, OverviewScan, Session};

fn checkpoint(root: &Path, book: BookId, id: u64, day: Option<i32>, ms: u64) {
    let open = Event {
        book,
        cause: Action::Open,
        elapsed_ms: 0,
        position: ReadingPosition {
            chapter: None,
            byte_offset: 0,
        },
        day,
    };
    let mut session = Session::start(id, open, 300_000).unwrap();
    session.apply(Event {
        cause: Action::Turn,
        elapsed_ms: ms,
        position: ReadingPosition {
            byte_offset: 42,
            ..open.position
        },
        ..open
    });
    FileStore::new(root).save(session.record()).unwrap();
}

#[test]
fn all_saved_books_ignore_filters_and_restore_the_exact_search_result() {
    let temp = LibraryDir::new();
    let stats = temp.0.join("statistics");
    let first = BookId::from_key("0000000000000001").unwrap();
    let second = BookId::from_key("0000000000000002").unwrap();
    checkpoint(&stats, first, 1, Some(6), 10_000);
    checkpoint(&stats, first, 2, Some(0), 20_000);
    checkpoint(&stats, second, 1, None, 30_000);
    let dir = stats.join(first.to_string());
    fs::write(dir.join("3.session"), b"broken").unwrap();
    fs::write(temp.books().join("sample.txt"), TEXT).unwrap();
    fs::write(temp.books().join("other.epub"), EPUB).unwrap();
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
    let mut app = temp.browser();
    while app.advance() {}
    press(&mut app, "/", &frame);
    press(&mut app, "s", &frame);
    assert_eq!(app.catalog.search.query(), "s");
    assert!(app.statistics_title().is_none());
    press(&mut app, "ample", &frame);
    named(&mut app, NamedKey::Enter, &frame);
    for key in ["f", "x", "v", "c"] {
        press(&mut app, key, &frame);
    }
    named(&mut app, NamedKey::Tab, &frame);
    let before = draw(&app, &mut frame);
    let title = app.library_title().unwrap();
    assert!(title.contains("S statistics") && title.ends_with("sample.txt"));
    assert_eq!(press(&mut app, "S", &frame), Change::Opened);
    assert!(app.menu_open() && app.library_title().is_none());
    assert!(app.statistics_title().unwrap().contains("Scanning"));
    assert_ne!(draw(&app, &mut frame), before);
    while app.advance() {}
    let summary = app.statistics_title().unwrap();
    for value in [
        "All books",
        "all folders",
        "Books   2",
        "Sessions   3",
        "Page turns   3",
        "Active time   1m 00s",
        "Average per session   20s",
        "Undated   30s",
        "Skipped records   1",
    ] {
        assert!(summary.contains(value), "{summary}");
    }
    let complete = draw(&app, &mut frame);
    assert_ne!(complete, before);
    for key in ["/", "r", "a", "v", "c", "f", "x", "d"] {
        assert_eq!(press(&mut app, key, &frame), Change::None);
    }
    for key in [NamedKey::ArrowDown, NamedKey::ArrowRight, NamedKey::Tab] {
        assert_eq!(named(&mut app, key, &frame), Change::None);
    }
    assert_eq!(app.command(Turn(Input::Next), &frame), Change::None);
    assert_eq!(draw(&app, &mut frame), complete);
    assert_eq!(named(&mut app, NamedKey::Escape, &frame), Change::Closed);
    assert!(!app.menu_open() && app.statistics_title().is_none());
    assert_eq!(app.library_title().unwrap(), title);
    assert_eq!(app.catalog.search.query(), "sample");
    assert!(app.catalog.favourites_only && app.catalog.finished_only);
    assert!(app.catalog.order == Order::Title);
    assert_eq!(draw(&app, &mut frame), before);
    assert!(!temp.0.join("progress").exists());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
    assert_eq!(fs::read(dir.join("3.session")).unwrap(), b"broken");

    // Pin the reference day to check both ends of the week without relying
    // on the test host's clock or timezone.
    let mut fixed = AllBooks::open(OverviewScan::open(&stats, Some(6)).map(Some));
    while fixed.advance() {}
    let summary = fixed.title();
    for value in ["Last 7 days   30s", "1970-01-07   10s", "1970-01-01   20s"] {
        assert!(summary.contains(value), "{summary}");
    }
    let mut undated = AllBooks::open(OverviewScan::open(&stats, None).map(Some));
    while undated.advance() {}
    assert!(undated.title().contains("Local date unavailable"));
    assert!(!undated.title().contains("1970-"));
}

#[test]
fn cancel_between_batches_keeps_the_folder_cursor_and_focused_page() {
    let temp = LibraryDir::new();
    let stats = temp.0.join("statistics");
    for i in 0..35 {
        fs::write(
            temp.books().join(format!("{i:02}.txt")),
            format!("Text {i}"),
        )
        .unwrap();
        fs::create_dir_all(stats.join(format!("{i:016x}"))).unwrap();
    }
    let mut frame = Frame::with_format(800, 480, PixelFormat::Mono1, 48000).unwrap();
    let mut app = temp.browser();
    assert!(app.advance() && app.catalog.scanning);
    app.command(Right, &frame);
    app.command(Down, &frame);
    let focused = app.catalog.selected().unwrap().locations.clone();
    let before = draw(&app, &mut frame);
    for cancel in [
        Key::Named(NamedKey::Escape),
        Key::Character("S".into()),
        Key::Named(NamedKey::Enter),
    ] {
        assert_eq!(press(&mut app, "s", &frame), Change::Opened);
        assert!(app.advance());
        assert!(app.statistics_title().unwrap().contains("Esc to cancel"));
        assert_eq!(
            crate::window::handle_key(&mut app, &cancel, &frame),
            Change::Closed
        );
        assert!(app.catalog.scanning && app.overview.is_none());
        assert_eq!(draw(&app, &mut frame), before);
    }
    assert!(app.advance());
    while app.advance() {}
    assert!(!app.catalog.scanning);
    assert_eq!(app.catalog.selected().unwrap().locations, focused);
    assert_eq!(
        app.catalog.navigation().page_count(),
        35usize.div_ceil(PAGE)
    );
}

#[test]
fn disabled_missing_damaged_and_inaccessible_history_remain_distinct_and_retryable() {
    let temp = LibraryDir::new();
    let stats = temp.0.join("statistics");
    let mut frame = Frame::new(480, 800, 384000).unwrap();
    let mut app = temp.browser();
    while app.advance() {}
    let before = draw(&app, &mut frame);
    let mut check = |directory, message: &str| {
        app.statistics = Statistics::new(directory);
        assert_eq!(press(&mut app, "s", &frame), Change::Opened);
        while app.advance() {}
        let title = app.statistics_title().unwrap();
        assert!(title.contains(message), "{title}");
        assert_ne!(draw(&app, &mut frame), before);
        assert_eq!(named(&mut app, NamedKey::Enter, &frame), Change::Closed);
        assert_eq!(draw(&app, &mut frame), before);
        title
    };
    check(None, "Statistics disabled");
    check(Some(stats.clone()), "No saved history");
    assert!(!stats.exists());
    fs::write(&stats, b"unavailable").unwrap();
    check(Some(stats.clone()), "Cannot read history");
    fs::remove_file(&stats).unwrap();
    let dir = stats.join("0000000000000001");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("1.session"), b"broken").unwrap();
    let title = check(Some(stats), "No readable history");
    assert!(title.contains("Skipped records   1"));
}
