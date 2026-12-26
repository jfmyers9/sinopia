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
fn worker_keeps_only_one_book_live() {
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
