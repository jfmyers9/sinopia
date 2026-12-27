use super::*;
use sinopia_core::ReadingPosition;
use std::sync::atomic::AtomicBool;

fn position(byte_offset: u64) -> ReadingPosition {
    ReadingPosition {
        chapter: None,
        byte_offset,
    }
}

fn read_on_device(root: &Path, book: BookId, turns: u64) -> u64 {
    let mut tools = sinopia_device::Tools::new(Some(root));
    tools.event(book, position(0), Cause::Open);
    for offset in 1..=turns {
        tools.event(book, position(offset), Cause::Turn);
    }
    tools.event(book, position(turns), Cause::Close);
    tools.totals().active_ms
}

#[test]
fn combined_overview_and_book_include_each_reader_once_without_dating_device_time() {
    let desktop = Fixture::new();
    let x4 = Fixture::new();
    let kindle = Fixture::new();
    let mut local = desktop.sink();
    let book = BookId::for_text(TEXT);
    let other = BookId::for_text("Another book");
    let opened = ReadingEvent {
        book,
        position: position(0),
        cause: Cause::Open,
        elapsed: Duration::ZERO,
    };
    local.receive(opened);
    desktop.seconds.set(10);
    local.receive(ReadingEvent {
        cause: Cause::Close,
        elapsed: Duration::from_secs(10),
        ..opened
    });
    let local_file = desktop.root.join(book.to_string()).join("1.session");
    let before = fs::read(&local_file).unwrap();

    let import = Statistics::new(local.directory());
    let cancel = AtomicBool::new(false);
    read_on_device(&x4.root, book, 2);
    assert_eq!(
        import.import_device("x4-pro", &x4.root, &cancel).unwrap(),
        1
    );
    let ms = read_on_device(&x4.root, book, 1)
        + read_on_device(&kindle.root, book, 2)
        + read_on_device(&kindle.root, other, 4);
    let source = x4.root.join("statistics").join(format!("{book}.txt"));
    let saved = fs::read(&source).unwrap();
    for _ in 0..2 {
        assert_eq!(
            import.import_device("x4-pro", &x4.root, &cancel).unwrap(),
            1
        );
        assert_eq!(
            import
                .import_device("kindle", &kindle.root, &cancel)
                .unwrap(),
            2
        );
    }
    assert_eq!(fs::read(source).unwrap(), saved);
    assert_eq!(fs::read(local_file).unwrap(), before);
    assert_eq!(desktop.totals(book).sessions, 1);
    let mut scan = local.overview().unwrap().unwrap();
    while !scan.advance(1).unwrap() {}
    assert!(scan.includes(Device::X4Pro) && scan.includes(Device::Kindle));
    assert_eq!(scan.skipped(), 0);
    let overview = scan.overview();
    assert_eq!(overview.books, 2);
    assert_eq!(
        overview.totals,
        Totals {
            sessions: 5,
            turns: 9,
            active_ms: 10_000 + ms,
            undated_ms: ms,
            today_ms: Some(10_000),
        }
    );
    assert_eq!(overview.last_seven_days().unwrap()[0].active_ms, 10_000);
    let mut reopened = desktop.sink();
    reopened.receive(opened);
    let title = reopened.summary().unwrap().title();
    for expected in [
        "With X4 Pro + Kindle",
        "Sessions   4",
        "Page turns   5",
        "Last 7 days (Desktop)   10s",
    ] {
        assert!(title.contains(expected), "{title}");
    }
}

#[test]
fn cancellation_missing_or_broken_history_and_busy_writer_preserve_previous_import() {
    let desktop = Fixture::new();
    let source = Fixture::new();
    let stats = desktop.sink();
    let book = BookId::for_text(TEXT);
    let cancel = AtomicBool::new(false);
    let refresh = || stats.import_device("kindle", &source.root, &cancel);
    assert_eq!(refresh().unwrap_err().kind(), io::ErrorKind::NotFound);
    read_on_device(&source.root, book, 1);
    assert_eq!(refresh().unwrap(), 1);
    let local = desktop.root.join(book.to_string()).join("kindle.device");
    let saved = fs::read(&local).unwrap();
    let writer = File::open(desktop.root.join("reader-import.lock")).unwrap();
    writer.try_lock().unwrap();
    read_on_device(&source.root, book, 2);
    assert!(refresh().is_err());
    drop(writer);
    cancel.store(true, Ordering::Relaxed);
    assert_eq!(refresh().unwrap_err().kind(), io::ErrorKind::Interrupted);
    cancel.store(false, Ordering::Relaxed);
    let path = source.root.join("statistics").join(format!("{book}.txt"));
    fs::write(&path, b"damaged").unwrap();
    fs::write(path.with_extension("bak"), b"damaged").unwrap();
    assert_eq!(refresh().unwrap_err().kind(), io::ErrorKind::InvalidData);
    assert_eq!(fs::read(local).unwrap(), saved);
}

#[test]
fn refuses_overlapping_paths_and_linked_destinations_before_writing() {
    let source = Fixture::new();
    let book = BookId::for_text(TEXT);
    read_on_device(&source.root, book, 1);
    let refresh = |dest: PathBuf| {
        Statistics::new(Some(dest)).import_device("x4-pro", &source.root, &AtomicBool::new(false))
    };
    let nested = source.root.join("nested").join("statistics");
    assert!(refresh(nested).is_err());
    assert!(!source.root.join("nested").exists());
    assert!(refresh(source.root.join("statistics")).is_err());
    #[cfg(unix)]
    {
        let desktop = Fixture::new();
        let dir = desktop.root.join(book.to_string());
        std::os::unix::fs::symlink(&source.root, &dir).unwrap();
        assert!(refresh(desktop.root.clone()).is_err());
        assert!(!source.root.join("x4-pro.device").exists());
    }
}

#[test]
fn bounded_review_and_apply_heap_for_sixty_four_books() {
    let desktop = Fixture::new();
    let source = Fixture::new();
    for i in 0..64 {
        read_on_device(&source.root, BookId::for_text(&format!("Book {i}")), 1);
    }
    let stats = desktop.sink();
    let cancel = AtomicBool::new(false);
    // Rust heap for import, excluding the fixture, stack, OS buffers and UI.
    let heap = allocation_counter::measure(|| {
        assert_eq!(
            stats
                .import_device("kindle", &source.root, &cancel)
                .unwrap(),
            64
        );
    });
    println!("Reader import peaked at {} heap bytes", heap.bytes_max);
    assert!(heap.bytes_max <= 32 * 1024);
}

fn counts(preview: &HistoryPreview) -> [usize; 4] {
    [
        preview.added,
        preview.updated,
        preview.unchanged,
        preview.rejected,
    ]
}

#[test]
fn review_is_read_only_and_reports_per_record_changes() {
    let desktop = Fixture::new();
    let source = Fixture::new();
    let destination = desktop.root.join("new");
    let stats = Statistics::new(Some(destination.clone()));
    let preview = |slot| stats.preview_device(slot, &source.root, &AtomicBool::new(false));
    let apply = |preview| stats.apply_device(preview, &AtomicBool::new(false));
    let one = BookId::for_text("one");
    let two = BookId::for_text("two");
    let three = BookId::for_text("three");
    let bad = BookId::for_text("bad");
    read_on_device(&source.root, one, 2);
    read_on_device(&source.root, two, 4);
    let before = preview("x4-pro").unwrap();
    assert_eq!(counts(&before), [2, 0, 0, 0]);
    assert!(!destination.exists());
    assert!(!source.root.join("reader-import.lock").exists());
    apply(&before).unwrap();
    let store = FileStore::new(&destination);
    let saved = store.load_device(one, Device::X4Pro).unwrap().unwrap();
    let record = source.root.join("statistics").join(format!("{one}.txt"));
    let backup = fs::read(&record).unwrap();
    read_on_device(&source.root, one, 1);
    read_on_device(&source.root, three, 1);
    fs::write(record.with_file_name(format!("{bad}.txt")), b"damaged").unwrap();
    let next = preview("x4-pro").unwrap();
    assert_eq!(counts(&next), [1, 1, 1, 1]);
    assert_eq!(store.load_device(one, Device::X4Pro).unwrap(), Some(saved));
    apply(&next).unwrap();
    assert_eq!(counts(&preview("x4-pro").unwrap()), [0, 0, 3, 1]);
    let latest = store.load_device(one, Device::X4Pro).unwrap().unwrap();
    assert_eq!(latest.turns, 3);
    fs::write(&record, backup).unwrap();
    let old = preview("x4-pro").unwrap();
    assert_eq!(counts(&old), [0, 0, 2, 2]);
    apply(&old).unwrap();
    assert_eq!(store.load_device(one, Device::X4Pro).unwrap(), Some(latest));
}

#[test]
fn same_folder_and_copied_checkpoints_cannot_count_twice() {
    let desktop = Fixture::new();
    let source = Fixture::new();
    let copy = Fixture::new();
    let book = BookId::for_text(TEXT);
    let stats = desktop.sink();
    let cancel = AtomicBool::new(false);
    read_on_device(&source.root, book, 1);
    stats
        .import_device("kindle", &source.root, &cancel)
        .unwrap();
    // An offline copy has a different path. Matching cumulative counters
    // remain ambiguous, including legacy imports without a path marker.
    fs::create_dir(copy.root.join("statistics")).unwrap();
    let file = format!("statistics/{book}.txt");
    fs::copy(source.root.join(&file), copy.root.join(&file)).unwrap();
    let other = BookId::for_text("separate book");
    read_on_device(&copy.root, other, 1);
    let copied = stats.preview_device("x4-pro", &copy.root, &cancel).unwrap();
    assert_eq!(counts(&copied), [1, 0, 0, 1]);
    stats.apply_device(&copied, &cancel).unwrap();
    let store = FileStore::new(&desktop.root);
    assert!(store.load_device(book, Device::X4Pro).unwrap().is_none());
    assert!(store.load_device(other, Device::X4Pro).unwrap().is_some());
    // An extra session defeats simple counter equality. Path association
    // still protects the original reader even in a new Desktop session.
    read_on_device(&source.root, book, 3);
    assert_eq!(
        desktop
            .sink()
            .preview_device("x4-pro", &source.root, &cancel)
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    let latest = stats
        .preview_device("kindle", &source.root, &cancel)
        .unwrap();
    assert_eq!(counts(&latest), [0, 1, 0, 0]);
    stats.apply_device(&latest, &cancel).unwrap();
    let mut scan = stats.overview().unwrap().unwrap();
    while !scan.advance(1).unwrap() {}
    assert_eq!(scan.overview().totals.turns, 5);
}

#[test]
fn confirmation_rejects_any_changed_write_before_publishing_the_batch() {
    let desktop = Fixture::new();
    let source = Fixture::new();
    let stats = desktop.sink();
    let cancel = AtomicBool::new(false);
    let first = BookId::for_text("first");
    let second = BookId::for_text("second");
    for book in [first, second] {
        read_on_device(&source.root, book, 1);
    }
    let inspect = || {
        stats
            .preview_device("kindle", &source.root, &cancel)
            .unwrap()
    };
    let initial = inspect();
    read_on_device(&source.root, second, 2);
    assert_eq!(
        stats.apply_device(&initial, &cancel).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    let store = FileStore::new(&desktop.root);
    for book in [first, second] {
        assert!(store.load_device(book, Device::Kindle).unwrap().is_none());
    }
    let changed = inspect();
    cancel.store(true, Ordering::Relaxed);
    assert_eq!(
        stats.apply_device(&changed, &cancel).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    cancel.store(false, Ordering::Relaxed);
    let other = Totals {
        sessions: 1,
        turns: 2,
        ..Default::default()
    };
    store.save_device(second, Device::Kindle, &other).unwrap();
    assert_eq!(
        stats.apply_device(&changed, &cancel).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(store.load_device(first, Device::Kindle).unwrap().is_none());
    assert_eq!(
        store.load_device(second, Device::Kindle).unwrap(),
        Some(other)
    );
}
