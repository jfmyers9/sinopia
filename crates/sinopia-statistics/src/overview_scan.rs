//! Incremental, read-only scan of desktop checkpoints. At most two directory
//! cursors, one file, one bounded decoded record and two fixed summaries are
//! live. Totals reflect files as visited. Use a stable directory tree during
//! a scan. Simultaneous replacements are not an atomic snapshot.
use crate::{BookId, DailyTime, Day, Device, Overview, Record, Totals};
use alloc::{string::ToString, vec::Vec};
use std::{
    fs::{self, DirEntry, File, ReadDir},
    io::{self, Read},
    path::Path,
};

pub struct OverviewScan {
    entries: Option<ReadDir>,
    current: Option<Book>,
    buffer: Vec<u8>,
    today: Option<Day>,
    overview: Overview,
    skipped: u64,
    devices: [bool; 2],
}

struct Book {
    id: BookId,
    entries: ReadDir,
    totals: Totals,
    days: Option<[DailyTime; 7]>,
}

impl Book {
    fn open(entry: DirEntry, today: Option<Day>) -> io::Result<Option<Self>> {
        let Some(id) = entry.file_name().to_str().and_then(BookId::from_key) else {
            return Ok(None);
        };
        if !entry.file_type()?.is_dir() {
            return Ok(None);
        }
        let empty = Overview::new(today);
        Ok(Some(Self {
            id,
            entries: fs::read_dir(entry.path())?,
            days: empty.last_seven_days(),
            totals: empty.totals,
        }))
    }

    // Each canonical filename names exactly one cumulative checkpoint.
    // Directory order is arbitrary, so an id-ordered replay accumulator
    // would discard valid records encountered after a higher id.
    fn add(&mut self, record: &Record, today: Option<Day>) {
        let totals = &mut self.totals;
        totals.sessions = totals.sessions.saturating_add(1);
        totals.turns = totals.turns.saturating_add(record.turns());
        totals.active_ms = totals.active_ms.saturating_add(record.active_ms());
        totals.undated_ms = totals.undated_ms.saturating_add(record.time_ms(None));
        if let Some(days) = &mut self.days {
            for day in days {
                day.active_ms = day.active_ms.saturating_add(record.time_ms(Some(day.day)));
            }
        }
        if let Some(ms) = &mut totals.today_ms {
            *ms = ms.saturating_add(record.time_ms(today));
        }
    }
}

fn checkpoint(entry: DirEntry, book: BookId, buffer: &mut Vec<u8>) -> io::Result<Option<Record>> {
    let name = entry.file_name();
    let Some(key) = name.to_str().and_then(|name| name.strip_suffix(".session")) else {
        return Ok(None);
    };
    let Ok(id) = key.parse::<u64>() else {
        return Ok(None);
    };
    // Reject alternate spellings such as 01.session or +1.session.
    if key != id.to_string() {
        return Ok(None);
    }
    // DirEntry::metadata does not follow symlinks. Skip non-regular
    // entries (including FIFOs) before trying to open a checkpoint.
    let meta = entry.metadata()?;
    if !meta.is_file() {
        return Ok(None);
    }
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&meta) > 1 {
        return Ok(None);
    }
    buffer.clear();
    File::open(entry.path())?
        .take(Record::MAX_BYTES as u64 + 1)
        .read_to_end(buffer)?;
    Record::decode(book, id, buffer)
        .map(Some)
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

impl OverviewScan {
    /// Fix the reference day for the entire scan. A missing root is empty.
    pub fn open(root: &Path, today: Option<Day>) -> io::Result<Self> {
        let entries = match root.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Ok(meta) if meta.is_dir() => Some(fs::read_dir(root)?),
            Ok(_) => return Err(io::ErrorKind::NotADirectory.into()),
            Err(e) => return Err(e),
        };
        let mut buffer = Vec::new();
        buffer
            .try_reserve_exact(Record::MAX_BYTES + 1)
            .map_err(io::Error::other)?;
        Ok(Self {
            entries,
            current: None,
            buffer,
            today,
            overview: Overview::new(today),
            skipped: 0,
            devices: [false; 2],
        })
    }

    /// Visit at most `budget` directory entries total across both levels,
    /// including unrelated names. Each entry can read at most 4,097 checkpoint
    /// bytes. An individual filesystem call can block. A final poll may be
    /// needed to observe EOF. Directory iteration errors propagate.
    /// Returns true once complete. Drop between batches to cancel.
    pub fn advance(&mut self, budget: usize) -> io::Result<bool> {
        for _ in 0..budget {
            if let Some(book) = &mut self.current {
                if let Some(entry) = book.entries.next() {
                    let entry = entry?;
                    if let Some(device) = entry.file_name().to_str().and_then(Device::from_filename)
                    {
                        match device.read(&entry.path(), book.id) {
                            Ok(Some(saved)) => {
                                self.devices[device as usize] = true;
                                book.totals.include_undated(&saved);
                            }
                            _ => self.skipped = self.skipped.saturating_add(1),
                        }
                        continue;
                    }
                    match checkpoint(entry, book.id, &mut self.buffer) {
                        Ok(Some(record)) => book.add(&record, self.today),
                        Ok(None) => {}
                        Err(_) => self.skipped = self.skipped.saturating_add(1),
                    }
                    continue;
                }
                self.overview.push(&book.totals, book.days);
                self.current = None;
            }

            let Some(entry) = self.entries.as_mut().and_then(Iterator::next) else {
                self.entries = None;
                return Ok(true);
            };
            match Book::open(entry?, self.today) {
                Ok(book) => self.current = book,
                Err(_) => self.skipped = self.skipped.saturating_add(1),
            }
        }
        Ok(self.entries.is_none())
    }

    /// Which reader snapshots were readable in this scan.
    pub fn includes(&self, device: Device) -> bool {
        self.devices[device as usize]
    }

    /// Only completely visited books contribute to this result.
    pub fn overview(&self) -> &Overview {
        &self.overview
    }

    /// Unreadable book directories and unreadable or damaged checkpoints.
    /// Other names, lock files, staging files and links are ignored.
    pub fn skipped(&self) -> u64 {
        self.skipped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FileStore, ReadingPosition};
    use std::{
        env, format,
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };

    struct Root(PathBuf);

    impl Root {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = env::temp_dir().join(format!(
                "sinopia-overview-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn dir(&self, book: BookId) -> PathBuf {
            let path = self.0.join(book.to_string());
            fs::create_dir_all(&path).unwrap();
            path
        }

        fn scan(&self, today: Option<Day>, budget: usize) -> OverviewScan {
            let mut scan = OverviewScan::open(&self.0, today).unwrap();
            while !scan.advance(budget).unwrap() {}
            scan
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn book(n: u64) -> BookId {
        BookId::from_key(&format!("{n:016x}")).unwrap()
    }

    fn record(book: BookId, id: u64, turns: u64, times: &[(Option<Day>, u64)]) -> Record {
        Record {
            book,
            id,
            turns,
            revision: turns + 1,
            closed: id.is_multiple_of(2),
            position: ReadingPosition {
                chapter: None,
                byte_offset: 1,
            },
            active_ms: times.iter().copied().collect(),
        }
    }

    #[test]
    fn unordered_checkpoints_match_saved_histories_across_books_and_dates() {
        let root = Root::new();
        let (a, b) = (book(1), book(2));
        let store = FileStore::new(&root.0);
        for item in [
            record(a, u64::MAX, 7, &[(Some(20), 500), (None, 3)]),
            record(a, 2, 0, &[(Some(14), 200), (Some(13), 70)]),
            record(b, 2, 2, &[(Some(20), 40), (Some(21), 90)]),
            record(a, 1, 1, &[(Some(19), 13), (None, 4)]),
        ] {
            assert!(store.save(&item).unwrap());
        }
        root.dir(book(3)); // No sessions.
        let mut expected = Overview::new(Some(20));
        for id in [a, b] {
            let (history, skipped) = store.load(id).unwrap();
            assert_eq!(skipped, 0);
            let fold = history.aggregate(Some(20));
            expected.push(&fold.totals(), fold.last_seven_days());
        }
        assert_eq!(expected.books, 2);
        assert_eq!(
            expected.totals,
            Totals {
                sessions: 4,
                turns: 10,
                active_ms: 920,
                undated_ms: 7,
                today_ms: Some(540),
            }
        );
        assert_eq!(
            expected.last_seven_days().unwrap().map(|d| d.active_ms),
            [540, 13, 0, 0, 0, 0, 200]
        );
        for budget in [1, 2, 5, usize::MAX] {
            let mut scan = root.scan(Some(20), budget);
            assert!(scan.advance(0).unwrap());
            assert!(scan.advance(5).unwrap());
            assert_eq!(scan.overview(), &expected);
            assert_eq!(scan.skipped(), 0);
        }
        let unknown = root.scan(None, 2);
        assert_eq!(unknown.overview().totals.today_ms, None);
        assert_eq!(unknown.overview().last_seven_days(), None);
        assert_eq!(unknown.overview().totals.undated_ms, 7);
        assert_eq!(unknown.overview().totals.active_ms, 920);
    }

    #[test]
    fn both_levels_charge_every_entry_and_cancellation_leaves_no_partial_book() {
        let root = Root::new();
        let dir = root.dir(book(1));
        for id in 1..=6 {
            fs::write(dir.join(format!("{id}.session")), "damaged").unwrap();
        }
        let mut scan = OverviewScan::open(&root.0, None).unwrap();
        assert!(!scan.advance(0).unwrap());
        assert!(scan.current.is_none());
        assert!(!scan.advance(1).unwrap()); // Only the root entry.
        assert_eq!(scan.skipped(), 0);
        assert!(!scan.advance(2).unwrap());
        assert_eq!(scan.skipped(), 2);
        assert!(!scan.advance(0).unwrap());
        assert_eq!(scan.skipped(), 2);
        assert_eq!(scan.overview().books, 0);
        drop(scan);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 6);

        fs::write(root.0.join("notes"), "unrelated").unwrap();
        fs::write(dir.join("writer.lock"), "").unwrap();
        fs::write(dir.join("2.3.4.tmp"), "staged").unwrap();
        let mut retry = OverviewScan::open(&root.0, None).unwrap();
        assert!(!retry.advance(10).unwrap()); // Two root and eight nested entries.
        assert!(retry.advance(1).unwrap());
        assert_eq!(retry.skipped(), 6);
        assert_eq!(retry.overview().books, 0);
    }

    #[test]
    fn ignores_aliases_and_staging_and_counts_only_damaged_candidates() {
        let root = Root::new();
        let a = book(10);
        let dir = root.dir(a);
        let valid = record(a, 1, 7, &[(None, 8)]).encode().unwrap();
        for name in [
            "1.session",
            "01.session",
            "+1.session",
            "1.session.tmp",
            "writer.lock",
            "18446744073709551616.session",
        ] {
            fs::write(dir.join(name), &valid).unwrap();
        }
        fs::write(dir.join("2.session"), &valid).unwrap(); // Wrong id.
        fs::write(root.dir(book(11)).join("1.session"), &valid).unwrap(); // Wrong book.
        fs::write(dir.join("3.session"), [b'x'; Record::MAX_BYTES + 100]).unwrap();
        fs::write(dir.join("4.session"), &valid[..valid.len() - 1]).unwrap();
        fs::create_dir(dir.join("5.session")).unwrap();
        let alias = root.0.join("000000000000000A");
        // Case-insensitive volumes cannot hold both directory names.
        if !alias.exists() {
            fs::create_dir(&alias).unwrap();
            fs::write(alias.join("1.session"), &valid).unwrap();
        }
        let scan = root.scan(None, 1);
        assert_eq!(scan.overview().books, 1);
        assert_eq!(scan.overview().totals.turns, 7);
        assert_eq!(scan.overview().totals.sessions, 1);
        assert_eq!(scan.skipped(), 4);
        assert_eq!(fs::read_to_string(dir.join("1.session")).unwrap(), valid);
        assert_eq!(fs::read_to_string(dir.join("2.session")).unwrap(), valid);
        assert_eq!(fs::read_dir(dir).unwrap().count(), 10);
    }

    #[test]
    fn counters_and_dates_do_not_wrap() {
        let root = Root::new();
        let store = FileStore::new(&root.0);
        for (b, id, day) in [
            (1, 1, Some(Day::MAX)),
            (1, 2, Some(Day::MAX)),
            (2, 1, None),
            (2, 2, None),
        ] {
            let r = record(book(b), id, u64::MAX - 1, &[(day, u64::MAX)]);
            store.save(&r).unwrap();
        }
        store
            .save(&record(book(3), 1, 0, &[(Some(Day::MIN), 5)]))
            .unwrap();
        for id in [3, 4] {
            fs::write(root.dir(book(1)).join(format!("{id}.session")), "").unwrap();
        }
        let mut scan = OverviewScan::open(&root.0, Some(Day::MAX)).unwrap();
        scan.skipped = u64::MAX - 1;
        assert!(scan.advance(usize::MAX).unwrap());
        assert_eq!(scan.skipped(), u64::MAX);
        assert_eq!(scan.overview().books, 3);
        assert_eq!(
            scan.overview().totals,
            Totals {
                sessions: 5,
                turns: u64::MAX,
                active_ms: u64::MAX,
                undated_ms: u64::MAX,
                today_ms: Some(u64::MAX),
            }
        );
        assert_eq!(
            scan.overview()
                .last_seven_days()
                .unwrap()
                .map(|d| d.active_ms),
            [u64::MAX, 0, 0, 0, 0, 0, 0]
        );
        let earliest = root.scan(Some(Day::MIN), 1);
        assert_eq!(earliest.overview().last_seven_days(), None);
        assert_eq!(earliest.overview().totals.today_ms, Some(5));
    }

    #[test]
    fn large_book_uses_one_bounded_buffer_and_yields_inside_history() {
        let root = Root::new();
        let a = book(1);
        let dir = root.dir(a);
        for id in 1..=1024 {
            let r = record(a, id, 1, &[(None, 2), (Some(6), 3)]);
            fs::write(dir.join(format!("{id}.session")), r.encode().unwrap()).unwrap();
        }
        fs::write(dir.join("1025.session"), [0; Record::MAX_BYTES * 2]).unwrap();
        let mut cancelled = OverviewScan::open(&root.0, Some(6)).unwrap();
        assert!(!cancelled.advance(5).unwrap());
        assert!(cancelled.current.as_ref().unwrap().totals.sessions >= 3);
        assert_eq!(cancelled.overview().books, 0);
        drop(cancelled);

        let mut scan = OverviewScan::open(&root.0, Some(6)).unwrap();
        // Scanner state and scratch storage only. Excludes OS directory
        // cursors, paths, the fixture and the transient decoded record.
        assert!(size_of::<OverviewScan>() <= 2 * size_of::<ReadDir>() + 512);
        let buffer = scan.buffer.as_ptr();
        assert!(!scan.advance(1).unwrap());
        for batch in 1..=205 {
            assert!(!scan.advance(5).unwrap());
            let pending = scan.current.as_ref().unwrap();
            assert_eq!(pending.totals.sessions + scan.skipped(), batch * 5);
            assert_eq!(scan.overview().books, 0);
            assert_eq!(scan.buffer.as_ptr(), buffer);
            assert_eq!(scan.buffer.capacity(), Record::MAX_BYTES + 1);
        }
        assert!(scan.advance(1).unwrap());
        assert_eq!(scan.skipped(), 1);
        assert_eq!(scan.overview().books, 1);
        assert_eq!(scan.overview().totals.sessions, 1024);
        assert_eq!(scan.overview().totals.active_ms, 5120);
    }

    #[test]
    fn missing_root_is_empty_and_is_never_created() {
        let root = Root::new();
        let missing = root.0.join("absent");
        let mut scan = OverviewScan::open(&missing, Some(10)).unwrap();
        assert!(scan.advance(1).unwrap());
        assert_eq!(scan.overview(), &Overview::new(Some(10)));
        assert_eq!(scan.skipped(), 0);
        assert!(!missing.exists());
        fs::write(&missing, "not a directory").unwrap();
        assert!(OverviewScan::open(&missing, None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn never_follows_symlinks_or_counts_hard_linked_checkpoints() {
        use std::os::unix::fs::symlink;
        let root = Root::new();
        let outside = Root::new();
        let saved = outside.dir(book(1));
        let data = record(book(1), 1, 1, &[]).encode().unwrap();
        fs::write(saved.join("1.session"), &data).unwrap();
        let link = root.0.join(book(1).to_string());
        symlink(&saved, &link).unwrap();
        assert!(OverviewScan::open(&link, None).is_err());
        let dir = root.dir(book(2));
        for id in [1, 2] {
            let name = format!("{id}.session");
            let file = outside.0.join(&name);
            fs::write(&file, record(book(2), id, 2, &[]).encode().unwrap()).unwrap();
            if id == 1 {
                symlink(&file, dir.join(name)).unwrap();
            } else {
                fs::hard_link(&file, dir.join(name)).unwrap();
            }
        }
        let scan = root.scan(None, 1);
        assert_eq!(scan.overview(), &Overview::new(None));
        assert_eq!(scan.skipped(), 0);
        assert_eq!(fs::read_to_string(saved.join("1.session")).unwrap(), data);
    }

    fn saved(n: u64) -> Totals {
        Totals {
            sessions: n,
            turns: n,
            active_ms: n,
            undated_ms: n,
            today_ms: None,
        }
    }

    #[test]
    fn inconsistent_counters_and_swapped_or_oversize_snapshots_never_replace_good_data() {
        use crate::Device::*;
        let fixture = Root::new();
        let root = &fixture.0;
        let store = FileStore::new(root);
        let book = BookId::for_text("Atlantic");
        let other = BookId::for_text("Pacific");
        assert!(store.save_device(book, Kindle, &saved(2)).unwrap());
        assert!(!store.save_device(book, Kindle, &saved(1)).unwrap());
        let mixed = Totals {
            sessions: 3,
            ..saved(1)
        };
        assert!(store.save_device(book, Kindle, &mixed).is_err());
        let path = root.join(book.to_string()).join("kindle.device");
        let raw = fs::read(&path).unwrap();
        fs::write(path.with_file_name("x4-pro.device"), &raw).unwrap();
        let other_dir = root.join(other.to_string());
        fs::create_dir(&other_dir).unwrap();
        fs::write(other_dir.join("kindle.device"), &raw).unwrap();
        fs::write(other_dir.join("x4-pro.device"), [b'0'; 4096]).unwrap();
        assert!(store.save_device(other, X4Pro, &saved(42)).is_err());
        let mut scan = OverviewScan::open(root, None).unwrap();
        while !scan.advance(1).unwrap() {}
        assert_eq!(scan.skipped(), 3);
        assert_eq!(scan.overview().totals, saved(2));
        assert!(scan.includes(Kindle));
        assert!(!scan.includes(X4Pro));
        assert_eq!(scan.overview().books, 1);
    }
}
