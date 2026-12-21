//! One writer and one active book. Only the cumulative totals survive a
//! restart. There is no timer to resume and no directory or session scan.
//! Keep the opening baseline fixed across writes so retries replace the
//! same contribution. A clock starts afresh at each Open, so hosts should
//! send Close before a switch to settle the last visible interval.
//! An opening counts once it earns a turn or a millisecond. Credit stops
//! after five idle minutes. Visible turns and returns to reading renew it.
//! If writing fails we keep the current book in memory and retry at the
//! next checkpoint. Unsaved data cannot follow a switch to another book.
//!
//! The filesystem holds statistics/<BookId>.txt, its preceding .bak and at
//! most one staged .new per book. Each is at most 63 bytes excluding FAT
//! allocation overhead. The shared FAT adapter reads at most 65 bytes per
//! candidate and syncs staging before rotation. Only one undated bucket is
//! needed in RAM, independent of the number of books, turns and openings.
use sinopia_core::{
    BookId,
    controls::{Cause, ReadingEvent},
};
use sinopia_statistics::{Event, Session, Totals, Update};
use sinopia_storage::fat;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const IDLE_MS: u64 = 300_000;
const DIRECTORY: &str = "statistics";

// Hex widths of 8, 8 and 16 fit alongside the version, full book ID and
// checksum in a single FAT helper record. All counters saturate.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Counts {
    sessions: u32,
    turns: u32,
    active_ms: u64,
}

impl Counts {
    fn totals(self) -> Totals {
        Totals {
            sessions: self.sessions.into(),
            turns: self.turns.into(),
            active_ms: self.active_ms,
            undated_ms: self.active_ms,
            today_ms: None,
        }
    }

    fn plus(self, other: Self) -> Self {
        Self {
            sessions: self.sessions.saturating_add(other.sessions),
            turns: self.turns.saturating_add(other.turns),
            active_ms: self.active_ms.saturating_add(other.active_ms),
        }
    }

    fn encode(self, book: BookId) -> String {
        let data = format!(
            "1 {book} {:x} {:x} {:x}",
            self.sessions, self.turns, self.active_ms
        );
        format!("{data} {:08x}\n", checksum(&data))
    }

    fn decode(text: &str) -> Option<([u8; 16], Self)> {
        let (data, check) = text.strip_suffix('\n')?.rsplit_once(' ')?;
        if check.len() != 8 || u32::from_str_radix(check, 16).ok()? != checksum(data) {
            return None;
        }
        let mut fields = data.strip_prefix("1 ")?.split(' ');
        let id: [u8; 16] = fields.next()?.as_bytes().try_into().ok()?;
        if !id.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        let counts = Self {
            sessions: u32::from_str_radix(fields.next()?, 16).ok()?,
            turns: u32::from_str_radix(fields.next()?, 16).ok()?,
            active_ms: u64::from_str_radix(fields.next()?, 16).ok()?,
        };
        (fields.next().is_none() && counts.sessions > 0).then_some((id, counts))
    }
}

// FNV-1a for accidental damage to the small ASCII payload.
fn checksum(data: &str) -> u32 {
    data.bytes().fold(0x811c9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x01000193)
    })
}

fn record_path(directory: &Path, book: BookId) -> PathBuf {
    directory.join(format!("{book}.txt"))
}

fn load(path: &Path, book: BookId) -> io::Result<Counts> {
    match fat::load(path, Counts::decode)? {
        Some((id, counts)) if id == book.to_string().as_bytes() => Ok(counts),
        Some(_) => Err(io::ErrorKind::InvalidData.into()),
        None => Ok(Counts::default()),
    }
}

/// Read the last published totals without opening a session or repairing
/// files. A valid record always contains at least one session. The FAT
/// reader treats missing and malformed data alike, so check for a damaged
/// primary or backup only when neither yielded a record. Ignore staging.
pub(super) fn saved_totals(root: &Path, book: BookId) -> io::Result<Option<Totals>> {
    let path = record_path(&root.join(DIRECTORY), book);
    let counts = load(&path, book)?;
    if counts.sessions > 0 {
        Ok(Some(counts.totals()))
    } else if path.try_exists()? || path.with_extension("bak").try_exists()? {
        Err(io::ErrorKind::InvalidData.into())
    } else {
        Ok(None)
    }
}

pub(super) struct Tracker {
    directory: Option<PathBuf>,
    session: Option<Session>,
    before: Counts,
    // None means the disk baseline is unknown. Never publish over a read error.
    stored: Option<Counts>,
}

impl Tracker {
    pub(super) fn new(root: Option<&Path>) -> Self {
        Self {
            directory: root.map(|root| root.join(DIRECTORY)),
            session: None,
            before: Counts::default(),
            stored: None,
        }
    }

    pub(super) fn event(&mut self, reading: ReadingEvent) {
        let event = Event::from_reading_event(reading, None);
        if reading.cause == Cause::Open {
            let same = self
                .session
                .as_ref()
                .filter(|s| s.record().book() == reading.book);
            if same.is_some_and(|s| !s.record().closed()) {
                return;
            }
            let reopen = same.is_some();
            // A switch without Close can still save time already settled by
            // a jump or reflow. The new clock cannot measure the old tail.
            self.flush();
            if reopen {
                self.before = self.counts();
            } else {
                self.stored = self
                    .directory
                    .as_ref()
                    .and_then(|dir| load(&record_path(dir, reading.book), reading.book).ok());
                self.before = self.stored.unwrap_or_default();
            }
            self.session = Session::start(u64::from(self.before.sessions) + 1, event, IDLE_MS);
            return;
        }

        let Some(session) = &mut self.session else {
            return;
        };
        let turns = session.record().turns();
        let update = session.apply(event);
        if update == Update::Flush
            || (update == Update::Updated && reading.cause == Cause::Hidden)
            || session.record().turns() != turns
        {
            self.flush();
        }
    }

    fn counts(&self) -> Counts {
        let Some(session) = &self.session else {
            return self.before;
        };
        let record = session.record();
        let active_ms = record.active_ms();
        let turns = record.turns();
        self.before.plus(Counts {
            sessions: u32::from(active_ms > 0 || turns > 0),
            turns: u32::try_from(turns).unwrap_or(u32::MAX),
            active_ms,
        })
    }

    fn flush(&mut self) {
        let (Some(dir), Some(session)) = (&self.directory, &self.session) else {
            return;
        };
        let counts = self.counts();
        if counts.sessions == 0 || self.stored == Some(counts) {
            return;
        }
        let book = session.record().book();
        let path = record_path(dir, book);
        let counts = if self.stored.is_none() {
            let Ok(previous) = load(&path, book) else {
                return;
            };
            self.before = previous.plus(self.before);
            self.stored = Some(previous);
            previous.plus(counts)
        } else {
            counts
        };
        if fs::create_dir_all(dir).is_ok()
            && fat::save(&path, &counts.encode(book), Counts::decode).is_ok()
        {
            self.stored = Some(counts);
        }
    }

    pub(super) fn totals(&self) -> Totals {
        self.counts().totals()
    }

    pub(super) fn saved(&self) -> bool {
        self.stored
            .is_some_and(|s| s.sessions > 0 && s == self.counts())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::{Frame, ReadingPosition, TextReader, TextStyle};
    use std::{
        env,
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    struct Card(PathBuf);

    impl Card {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = env::temp_dir().join(format!(
                "sinopia-device-stats-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn path(&self, book: BookId) -> PathBuf {
            self.0.join("statistics").join(format!("{book}.txt"))
        }

        fn open(&self, book: BookId, byte: u64) -> Tracker {
            let mut tracker = Tracker::new(Some(&self.0));
            send(&mut tracker, book, Cause::Open, 0, byte);
            tracker
        }
    }

    impl Drop for Card {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn book(text: &str) -> BookId {
        let font = include_bytes!("../../sinopia-core/tests/fixtures/LiberationSerif-Regular.ttf");
        let frame = Frame::new(320, 480, 153600).unwrap();
        TextReader::new(text, font, &frame, TextStyle::new(20))
            .unwrap()
            .book_id()
    }

    fn send(t: &mut Tracker, book: BookId, cause: Cause, ms: u64, byte_offset: u64) {
        t.event(ReadingEvent {
            book,
            cause,
            elapsed: Duration::from_millis(ms),
            position: ReadingPosition {
                chapter: Some(0),
                byte_offset,
            },
        });
    }

    fn check(t: &Tracker, sessions: u64, turns: u64, active_ms: u64) {
        assert_eq!(
            t.totals(),
            Totals {
                sessions,
                turns,
                active_ms,
                undated_ms: active_ms,
                today_ms: None,
            }
        );
    }

    #[test]
    fn only_visible_time_and_deliberate_turns_survive_restarts() {
        use Cause::*;
        let card = Card::new();
        let a = book("First");
        let mut t = card.open(a, 0);
        check(&t, 0, 0, 0);
        send(&mut t, a, Turn, 2000, 10);
        assert!(t.saved());
        check(&card.open(a, 10), 1, 1, 2000);
        send(&mut t, a, Turn, 2000, 10);
        send(&mut t, a, Jump, 3000, 200);
        send(&mut t, a, Hidden, 5000, 200);
        check(&card.open(a, 200), 1, 1, 5000);
        send(&mut t, a, Reflow, 8000, 160);
        send(&mut t, a, Suspend, 9000, 160);
        send(&mut t, a, Shown, 10000, 160);
        send(&mut t, a, Resume, 40000, 160);
        send(&mut t, a, Turn, 42000, 170);
        send(&mut t, a, Turn, 41000, 180); // Stale clock.
        send(&mut t, a, Suspend, 43000, 170);
        check(&card.open(a, 170), 1, 2, 8000);
        send(&mut t, a, Resume, 90000, 170);
        send(&mut t, a, Close, 91000, 170);
        send(&mut t, a, Close, 92000, 170);
        check(&t, 1, 2, 9000);

        let mut restart = card.open(a, 170);
        send(&mut restart, a, Open, 0, 170);
        check(&restart, 1, 2, 9000);
        send(&mut restart, a, Turn, 0, 170); // Replayed anchor.
        send(&mut restart, a, Turn, 0, 180);
        drop(restart); // Power loss without Close.
        check(&card.open(a, 180), 2, 3, 9000);
    }

    #[test]
    fn idle_reflow_replays_and_empty_opens_do_not_rotate_unchanged_files() {
        use Cause::*;
        let card = Card::new();
        let a = book("A");
        let path = card.path(a);
        let mut t = card.open(a, 0);
        send(&mut t, a, Close, 0, 0);
        assert!(!path.exists());
        send(&mut t, a, Open, 0, 0);
        send(&mut t, a, Reflow, IDLE_MS - 1, 10);
        send(&mut t, a, Turn, IDLE_MS + 1, 10);
        send(&mut t, a, Jump, 2 * IDLE_MS, 50);
        assert!(!path.exists());
        send(&mut t, a, Hidden, 3 * IDLE_MS, 50);
        assert!(t.saved());
        check(&t, 1, 0, IDLE_MS);
        send(&mut t, a, Hidden, 4 * IDLE_MS, 50);
        send(&mut t, a, Turn, 5 * IDLE_MS, 60);
        send(&mut t, a, Close, 6 * IDLE_MS, 60);
        check(&t, 1, 0, IDLE_MS);
        assert!(!path.with_extension("bak").exists());
        send(&mut t, a, Open, 0, 60);
        send(&mut t, a, Turn, 1000, 70);
        send(&mut t, a, Open, 0, 60);
        send(&mut t, a, Close, 1500, 70);
        check(&card.open(a, 70), 2, 1, IDLE_MS + 1500);
    }

    #[test]
    fn repeated_restarts_keep_only_two_snapshots_and_one_idle_budget_per_open() {
        let card = Card::new();
        let a = book("A");
        for opening in 1..=32 {
            let mut t = card.open(a, 0);
            for i in 1..=1000 {
                send(&mut t, a, Cause::Reflow, i * 1000, 0);
            }
            send(&mut t, a, Cause::Turn, 1_000_000, 10);
            send(&mut t, a, Cause::Close, 1_000_000, 10);
            check(&t, opening, opening, opening * IDLE_MS);
        }
        let path = card.path(a);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 2);
        assert!(fs::metadata(&path).unwrap().len() <= 63);
        let backup = path.with_extension("bak");
        assert!(fs::metadata(&backup).unwrap().len() <= 63);
        assert_eq!(load(&backup, a).unwrap().sessions, 31);
        check(&card.open(a, 10), 32, 32, 32 * IDLE_MS);
    }

    #[test]
    fn switch_flushes_settled_time_and_keeps_progress_and_other_books_separate() {
        use Cause::*;
        let card = Card::new();
        let (a, b) = (book("A"), book("B"));
        let progress = card.0.join(format!("{a}.position"));
        fs::write(&progress, "2:0:22").unwrap();
        let mut t = card.open(a, 22);
        send(&mut t, b, Turn, 6000, 60);
        send(&mut t, a, Reflow, 700, 20);
        send(&mut t, b, Open, 0, 0);
        check(&t, 0, 0, 0);
        send(&mut t, b, Turn, 800, 40);
        send(&mut t, b, Close, 1500, 40);
        send(&mut t, a, Open, 0, 22);
        check(&t, 1, 0, 700);
        check(&card.open(b, 40), 1, 1, 1500);
        assert_eq!(fs::read_to_string(progress).unwrap(), "2:0:22");
    }

    #[test]
    fn interrupted_rotation_and_corrupt_primary_recover_only_the_last_good_snapshot() {
        let card = Card::new();
        let a = book("A");
        let path = card.path(a);
        let backup = path.with_extension("bak");
        let mut t = card.open(a, 0);
        send(&mut t, a, Cause::Turn, 1000, 10);
        send(&mut t, a, Cause::Turn, 2000, 20);
        drop(t);
        // Reset after old -> backup, before the staged record was published.
        fs::rename(&path, path.with_extension("new")).unwrap();
        check(&card.open(a, 10), 1, 1, 1000);
        let good = fs::read(&backup).unwrap();
        let mut bad = good.clone();
        bad[2] ^= 1;
        fs::write(&path, bad).unwrap();
        let mut recovered = card.open(a, 10);
        check(&recovered, 1, 1, 1000);
        send(&mut recovered, a, Cause::Close, 500, 10);
        assert!(recovered.saved());
        assert_eq!(fs::read(&backup).unwrap(), good);
        check(&card.open(a, 10), 2, 1, 1500);
        assert!(!path.with_extension("new").exists());
    }

    #[test]
    fn unavailable_storage_and_failed_writes_leave_turns_usable_and_retry_cumulatively() {
        let card = Card::new();
        let a = book("A");
        let mut memory = Tracker::new(None);
        send(&mut memory, a, Cause::Open, 0, 0);
        send(&mut memory, a, Cause::Turn, 800, 10);
        check(&memory, 1, 1, 800);
        assert!(!memory.saved());

        let path = card.path(a);
        let staged = path.with_extension("new");
        let mut t = card.open(a, 0);
        send(&mut t, a, Cause::Turn, 1000, 10);
        fs::create_dir(&staged).unwrap(); // Deterministic write failure, even as root.
        send(&mut t, a, Cause::Turn, 2000, 20);
        assert!(!t.saved());
        check(&t, 1, 2, 2000);
        check(&card.open(a, 10), 1, 1, 1000);
        fs::remove_dir(&staged).unwrap();
        send(&mut t, a, Cause::Hidden, 2500, 20);
        assert!(t.saved());
        check(&card.open(a, 20), 1, 2, 2500);

        let directory = card.0.join("statistics");
        let offline = card.0.join("offline");
        fs::rename(&directory, &offline).unwrap();
        fs::write(&directory, "unavailable").unwrap();
        let mut t = card.open(a, 20);
        send(&mut t, a, Cause::Turn, 300, 30);
        assert!(!t.saved());
        check(&t, 1, 1, 300);
        fs::remove_file(&directory).unwrap();
        fs::rename(&offline, &directory).unwrap();
        send(&mut t, a, Cause::Close, 500, 30);
        assert!(t.saved());
        check(&card.open(a, 30), 2, 3, 3000);
    }

    #[test]
    fn reading_saved_totals_does_not_advance_or_flush_the_active_session() {
        let card = Card::new();
        let a = book("A");
        let mut t = card.open(a, 0);
        send(&mut t, a, Cause::Turn, 1500, 10);
        let saved = t.totals();
        send(&mut t, a, Cause::Reflow, 3500, 10);
        let live = t.session.as_ref().unwrap().record().clone();
        let path = card.path(a);
        let bytes = fs::read(&path).unwrap();
        for _ in 0..3 {
            assert_eq!(saved_totals(&card.0, a).unwrap().as_ref(), Some(&saved));
        }
        assert_eq!(t.session.as_ref().unwrap().record(), &live);
        assert!(!t.saved());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        send(&mut t, a, Cause::Close, 4000, 10);
        check(&card.open(a, 10), 1, 1, 4000);
    }

    #[test]
    fn record_size_is_fixed_at_the_counter_limits_and_foreign_data_is_protected() {
        let card = Card::new();
        let (a, b) = (book("A"), book("B"));
        let max = Counts {
            sessions: u32::MAX,
            turns: u32::MAX,
            active_ms: u64::MAX,
        };
        let record = max.encode(a);
        assert_eq!(record.len(), 63);
        assert_eq!(max.plus(max), max);
        assert_eq!(Counts::decode(&record).unwrap().1, max);
        for i in 0..record.len() {
            assert!(Counts::decode(&record[..i]).is_none());
        }
        let path = card.path(b);
        fs::create_dir(path.parent().unwrap()).unwrap();
        fs::write(card.path(a), &record).unwrap();
        assert_eq!(saved_totals(&card.0, a).unwrap(), Some(max.totals()));
        fs::write(&path, &record).unwrap();
        assert!(saved_totals(&card.0, b).is_err());
        let mut t = card.open(b, 0);
        send(&mut t, b, Cause::Turn, 500, 10);
        check(&t, 1, 1, 500);
        assert!(!t.saved());
        assert_eq!(fs::read_to_string(&path).unwrap(), record);
        fs::write(&path, [b'X'; 8192]).unwrap();
        assert!(saved_totals(&card.0, b).is_err());
        let mut t = card.open(b, 10);
        check(&t, 0, 0, 0);
        send(&mut t, b, Cause::Close, 900, 10);
        check(&card.open(b, 10), 1, 0, 900);
    }
}
