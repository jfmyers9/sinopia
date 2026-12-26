use super::*;
use crate::history::Tracker;
use sinopia_core::{
    ReadingPosition,
    controls::{Cause, ReadingEvent},
};
use sinopia_statistics::Totals;
use std::{
    env,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

struct Card(PathBuf);

impl Card {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = env::temp_dir().join(format!(
            "sinopia-overview-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn dir(&self) -> PathBuf {
        self.0.join("statistics")
    }

    fn path(&self, key: u64) -> PathBuf {
        self.dir().join(format!("{key:016x}.txt"))
    }

    // Use actual checkpoints so a second turn leaves the first in .bak.
    fn save(&self, key: u64, turns: u64) -> PathBuf {
        let book = BookId::from_key(&format!("{key:016x}")).unwrap();
        let mut tracker = Tracker::new(Some(&self.0));
        for i in 0..=turns {
            tracker.event(ReadingEvent {
                book,
                cause: if i == 0 { Cause::Open } else { Cause::Turn },
                elapsed: Duration::from_millis(100 * i),
                position: ReadingPosition {
                    chapter: Some(0),
                    byte_offset: i,
                },
            });
        }
        assert!(tracker.saved());
        self.path(key)
    }

    fn snapshot(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files: Vec<_> = fs::read_dir(self.dir())
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                let bytes = fs::read(&path).unwrap();
                (path, bytes)
            })
            .collect();
        files.sort();
        files
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn missing_history_never_creates_storage_and_completion_is_sticky() {
    let card = Card::new();
    let mut scan = OverviewScan::open(&card.0).unwrap();
    assert!(scan.advance(0).unwrap());
    assert_eq!(scan.overview(), &Overview::new(None));
    assert_eq!(scan.skipped(), 0);
    assert!(!card.dir().exists());
    fs::create_dir(card.dir()).unwrap();
    let mut empty = OverviewScan::open(&card.0).unwrap();
    assert!(!empty.advance(0).unwrap());
    assert!(empty.advance(1).unwrap());
    assert!(empty.entries.is_none());
    card.save(1, 1);
    for mut finished in [empty, scan] {
        assert!(finished.advance(0).unwrap());
        assert!(finished.advance(16).unwrap());
        assert_eq!(finished.overview().books, 0);
    }
}

#[test]
fn recovers_once_per_book_without_publishing_staging_or_repairing_files() {
    let card = Card::new();
    let good = card.save(0xa, 2);
    let damaged = card.save(0xb, 2);
    fs::write(damaged, b"damaged").unwrap();
    let orphan = card.save(0xc, 2);
    fs::rename(&orphan, orphan.with_extension("new")).unwrap();
    let staged = card.save(0xd, 1);
    fs::rename(&staged, staged.with_extension("new")).unwrap();

    // Three unrecoverable books: two bad copies, a bad orphan and a
    // checksummed record belonging to a different book.
    fs::write(card.path(1), [b'x'; 8192]).unwrap();
    fs::write(card.path(1).with_extension("bak"), [0xff]).unwrap();
    fs::write(card.path(2).with_extension("bak"), b"broken").unwrap();
    fs::copy(&good, card.path(3)).unwrap();
    for name in [
        "00000000000000FF.txt",
        "000000000000000g.bak",
        "1234.txt",
        "000000000000000a.txt.bak",
        "notes",
    ] {
        fs::copy(&good, card.dir().join(name)).unwrap();
    }

    let before = card.snapshot();
    let mut scan = OverviewScan::open(&card.0).unwrap();
    let mut recovered = Vec::new();
    for _ in &before {
        // Directories can enumerate backups, junk and staging in any order.
        // Each consumes exactly one slot, with no extra EOF probe.
        assert!(
            !scan
                .advance_with(1, |id, totals| {
                    recovered.push((id.to_string(), totals.turns));
                    Ok(())
                })
                .unwrap()
        );
    }
    recovered.sort();
    assert_eq!(
        recovered,
        [
            ("000000000000000a".into(), 2),
            ("000000000000000b".into(), 1),
            ("000000000000000c".into(), 1),
        ]
    );
    assert!(scan.advance(1).unwrap());
    assert_eq!(scan.skipped(), 3);
    assert_eq!(scan.overview().books, 3);
    assert_eq!(
        scan.overview().totals,
        Totals {
            sessions: 3,
            turns: 4,
            active_ms: 400,
            undated_ms: 400,
            today_ms: None,
        }
    );
    assert_eq!(scan.overview().last_seven_days(), None);
    assert_eq!(card.snapshot(), before);
}

#[test]
fn bounded_batches_cancel_by_drop_and_restart_with_fresh_totals() {
    let card = Card::new();
    for key in 0..128 {
        card.save(key, 1);
    }
    let mut scan = OverviewScan::open(&card.0).unwrap();
    for (budget, expected) in [(0, 0), (1, 1), (5, 6), (0, 6), (16, 22)] {
        assert!(!scan.advance(budget).unwrap());
        assert_eq!(scan.overview().books, expected);
    }
    drop(scan);
    assert_eq!(fs::read_dir(card.dir()).unwrap().count(), 128);
    let mut scan = OverviewScan::open(&card.0).unwrap();
    for batch in 1..=8 {
        assert!(!scan.advance(16).unwrap());
        assert_eq!(scan.overview().books, batch * 16);
    }
    assert!(scan.advance(1).unwrap());
    assert_eq!(scan.overview().totals.sessions, 128);
    assert_eq!(scan.skipped(), 0);
}

#[cfg(all(unix, not(target_os = "espidf")))]
#[test]
fn refuses_links_at_both_record_names_and_in_directory_paths() {
    use std::os::unix::fs::symlink;

    let card = Card::new();
    let outside = Card::new();
    card.save(1, 1);
    symlink(outside.save(2, 1), card.path(2)).unwrap();
    fs::write(card.path(3), b"broken").unwrap();
    symlink(outside.save(3, 1), card.path(3).with_extension("bak")).unwrap();
    symlink(outside.save(4, 1), card.path(4).with_extension("bak")).unwrap();
    fs::create_dir(card.path(5)).unwrap();
    let backup = card.save(6, 1);
    fs::rename(&backup, backup.with_extension("bak")).unwrap();
    symlink(outside.path(6), backup).unwrap(); // Dangling primary.
    let mut scan = OverviewScan::open(&card.0).unwrap();
    assert!(scan.advance(16).unwrap());
    assert_eq!(scan.overview().books, 1);
    assert_eq!(scan.skipped(), 5);

    let mut active = OverviewScan::open(&card.0).unwrap();
    fs::rename(card.dir(), card.0.join("old")).unwrap();
    symlink(outside.dir(), card.dir()).unwrap();
    assert!(active.advance(1).is_err());
    assert!(OverviewScan::open(&card.0).is_err());
    let alias = card.0.join("alias");
    symlink(&outside.0, &alias).unwrap();
    assert!(OverviewScan::open(&alias).is_err());
}
