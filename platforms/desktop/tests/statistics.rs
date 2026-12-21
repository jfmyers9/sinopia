use std::{env, process::Command, time::SystemTime};

#[test]
fn exporting_books_or_cards_creates_no_reading_history() {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "sinopia-export-stats-{}-{stamp}",
        std::process::id()
    ));
    for args in [
        &[concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/the-tide-clock.txt"
        )][..],
        &[
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/the-tide-clock.epub"
            ),
            "--page",
            "2",
        ],
        &["--card", "cover"],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_sinopia"))
            .env("SINOPIA_STATISTICS_DIR", &dir)
            .args(args)
            .args(["--output", "-"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(result.stdout.starts_with(b"P5\n"));
        assert!(!dir.exists());
    }
}

// Use the real FAT writer as the clock source. Replay each opening's
// measured contribution into a desktop session so timing is deterministic
// across the two record formats, even when the host clock reads zero.
#[cfg(feature = "window")]
#[test]
fn saved_activity_matches_across_device_and_desktop_records() {
    use sinopia_core::{BookId, ReadingPosition, controls::Cause};
    use sinopia_device::{Tools, overview::OverviewScan as DeviceScan};
    use sinopia_statistics::{Cause as Action, Event, FileStore, OverviewScan, Session};
    let device = tempfile::tempdir().unwrap();
    let desktop = tempfile::tempdir().unwrap();
    let store = FileStore::new(desktop.path());
    let start = ReadingPosition {
        chapter: Some(0),
        byte_offset: 0,
    };
    let end = ReadingPosition {
        byte_offset: 90,
        ..start
    };
    const BOOKS: u64 = 32;
    let mut expected_ms = 0;
    for number in 0..BOOKS {
        let book = BookId::from_key(&format!("{number:016x}")).unwrap();
        for id in 1..=2 {
            let mut tools = Tools::new(Some(device.path()));
            tools.event(book, start, Cause::Open);
            let before = tools.totals().active_ms;
            tools.event(book, end, Cause::Turn);
            tools.event(book, end, Cause::Hidden);
            tools.event(book, end, Cause::Close);
            let ms = tools.totals().active_ms - before;
            expected_ms += ms;
            let open = Event {
                book,
                position: start,
                elapsed_ms: 0,
                day: None,
                cause: Action::Open,
            };
            let mut session = Session::start(id, open, u64::MAX).unwrap();
            let turn = Event {
                cause: Action::Turn,
                position: end,
                elapsed_ms: ms,
                ..open
            };
            session.apply(turn);
            assert!(store.save(session.record()).unwrap());
            session.apply(Event {
                cause: Action::Close,
                ..turn
            });
            assert!(store.save(session.record()).unwrap());
        }
    }
    // Measure scanning only. Excludes writes, OS buffers, stack and the UI.
    let heap = allocation_counter::measure(|| {
        let mut host = OverviewScan::open(desktop.path(), None).unwrap();
        let mut card = DeviceScan::open(device.path()).unwrap();
        let mut steps = 0;
        while !card.advance(3).unwrap() {
            steps += 1;
            assert!(steps < 128);
        }
        assert!(steps >= BOOKS / 3);
        while !host.advance(3).unwrap() {
            steps += 1;
            assert!(steps < 256);
        }
        assert_eq!((host.skipped(), card.skipped()), (0, 0));
        assert_eq!(card.overview(), host.overview());
        let result = host.overview();
        assert_eq!(result.books, BOOKS);
        assert_eq!(result.totals.sessions, BOOKS * 2);
        assert_eq!(result.totals.turns, BOOKS * 2);
        assert_eq!(result.totals.active_ms, expected_ms);
        assert_eq!(result.totals.undated_ms, expected_ms);
        assert!(result.last_seven_days().is_none());
    });
    println!(
        "Two saved history scanners peaked at {} heap bytes",
        heap.bytes_max
    );
    assert_eq!(heap.bytes_current, 0);
    assert!(heap.bytes_max <= 32 * 1024);
}
