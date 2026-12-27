//! One writer and one active book. Only the cumulative totals survive a
//! restart. There is no timer to resume and no directory or session scan.
//! Keep the opening baseline fixed across writes so retries replace the
//! same contribution. A clock starts afresh at each Open, so hosts should
//! send Close before a switch to settle the last visible interval.
//! An opening counts once it earns a turn or a millisecond. Credit stops
//! after five idle minutes. Visible turns and returns to reading renew it.
//! If writing fails we keep the current book in memory and retry at the
//! next checkpoint. A pending turn also retries on a repeated acknowledgement
//! or return from a shelf or settings panel. Failed Hidden and Suspend
//! checkpoints each get one retry on the matching return to reading,
//! even if only elapsed time changed.
//! Unsaved data cannot follow a switch to another book.
//! On suspend or close after activity, recheck the last known publication.
//! Repair a lost publication while the cumulative counters are still in RAM.
//! A cold boot alone can recover only the last valid published snapshot.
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
pub(crate) fn checksum(data: &str) -> u32 {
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
pub fn saved_totals(root: &Path, book: BookId) -> io::Result<Option<Totals>> {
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
    checkpoint: Checkpoint,
    retry_hidden: bool,
    retry_suspend: bool,
    calendar: Option<Box<crate::activity::calendar::Log>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Checkpoint {
    // An absent record can also mean temporarily unavailable media. Recheck
    // before the first write. Only this state may add a baseline to RAM.
    Unread,
    Known(Counts),
    // Keep the last publication separate from a failed verification.
    // Retrying must never add the same opening a second time.
    Verify(Counts),
}

/// Contribution of this opening, before adding the saved baseline or
/// saturating the smaller on-disk turn counter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Activity {
    pub turns: u64,
    pub active_ms: u64,
}

impl Tracker {
    pub(super) fn new(root: Option<&Path>) -> Self {
        Self {
            directory: root.map(|root| root.join(DIRECTORY)),
            session: None,
            before: Counts::default(),
            checkpoint: Checkpoint::Unread,
            retry_hidden: false,
            retry_suspend: false,
            calendar: None,
        }
    }

    pub(super) fn enable_calendar(&mut self) {
        if self.calendar.is_none()
            && let Some(parent) = self.directory.as_deref().and_then(Path::parent)
        {
            self.calendar = Some(Box::new(crate::activity::calendar::Log::new(parent)));
        }
    }

    pub(super) fn event(&mut self, reading: ReadingEvent) {
        let before = self.activity();
        self.apply(reading);
        let after = self.activity();
        if let Some(log) = self.calendar.as_mut() {
            log.record(
                crate::activity::calendar::today(),
                reading.cause,
                before,
                after,
            );
        }
    }

    fn apply(&mut self, reading: ReadingEvent) {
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
            self.flush(Cause::Open);
            self.retry_hidden = false;
            self.retry_suspend = false;
            if reopen {
                self.before = self.counts();
            } else {
                let stored = self
                    .directory
                    .as_ref()
                    .and_then(|dir| load(&record_path(dir, reading.book), reading.book).ok());
                self.before = stored.unwrap_or_default();
                self.checkpoint = stored
                    .filter(|s| s.sessions > 0)
                    .map_or(Checkpoint::Unread, Checkpoint::Known);
            }
            self.session = Session::start(u64::from(self.before.sessions) + 1, event, IDLE_MS);
            return;
        }

        let Some(session) = &mut self.session else {
            return;
        };
        let turns = session.record().turns();
        let update = session.apply(event);
        let checkpoint = match update {
            Update::Ignored => false,
            Update::Flush => true,
            Update::Updated => match reading.cause {
                Cause::Hidden | Cause::Shown | Cause::Resume => true,
                Cause::Turn => session.record().turns() != turns || self.pending_turn(),
                _ => false,
            },
        };
        if checkpoint {
            self.flush(reading.cause);
            match reading.cause {
                Cause::Hidden => self.retry_hidden = !self.saved(),
                Cause::Suspend => self.retry_suspend = !self.saved(),
                _ => {}
            }
        }
    }

    // An acknowledgement replay can repair a failed save even though
    // Session correctly declines to count the same page a second time.
    fn pending_turn(&self) -> bool {
        let published = match self.checkpoint {
            Checkpoint::Unread => 0,
            Checkpoint::Known(last) | Checkpoint::Verify(last) => last.turns,
        };
        self.counts().turns > published
    }

    pub(super) fn activity(&self) -> Activity {
        self.session.as_ref().map_or_else(Activity::default, |s| {
            let record = s.record();
            Activity {
                turns: record.turns(),
                active_ms: record.active_ms(),
            }
        })
    }

    fn counts(&self) -> Counts {
        let Activity { turns, active_ms } = self.activity();
        self.before.plus(Counts {
            sessions: u32::from(active_ms > 0 || turns > 0),
            turns: u32::try_from(turns).unwrap_or(u32::MAX),
            active_ms,
        })
    }

    fn flush(&mut self, cause: Cause) {
        let (Some(dir), Some(session)) = (&self.directory, &self.session) else {
            return;
        };
        let counts = self.counts();
        let returning = matches!(cause, Cause::Shown | Cause::Resume);
        // The page may still be hidden when waking. A failed wake retry
        // must not consume the retry for dismissing the overlay, or vice
        // versa. Duplicate notices never checkpoint newly accrued time.
        let retry = match cause {
            Cause::Shown => std::mem::take(&mut self.retry_hidden),
            Cause::Resume => std::mem::take(&mut self.retry_suspend),
            _ => false,
        };
        let turn_only = returning && !retry;
        if counts.sessions == 0 && !returning {
            return;
        }
        if let Checkpoint::Known(last) = self.checkpoint {
            // After a long visit to the shelf, the last turn might need
            // repair even if the counters have not advanced.
            if counts != self.before && matches!(cause, Cause::Suspend | Cause::Close) {
                self.checkpoint = Checkpoint::Verify(last);
            } else if counts == last || (turn_only && counts.turns == last.turns) {
                return;
            }
        }
        let book = session.record().book();
        let path = record_path(dir, book);
        if let Checkpoint::Verify(last) = self.checkpoint {
            let Ok(disk) = load(&path, book) else {
                return;
            };
            if disk == counts {
                self.checkpoint = Checkpoint::Known(disk);
                return;
            }
            // Never overwrite a newer publication when retrying a
            // failed verification.
            if (turn_only && counts.turns == disk.turns)
                || disk.sessions > last.sessions
                || disk.turns > last.turns
                || disk.active_ms > last.active_ms
            {
                return;
            }
        }
        let counts = if self.checkpoint == Checkpoint::Unread {
            let Ok(previous) = load(&path, book) else {
                return;
            };
            if previous.sessions > 0 {
                self.before = previous.plus(self.before);
                self.checkpoint = Checkpoint::Known(previous);
            }
            // A quick wake may recover saved history before this opening
            // earns any time. Leave that publication and its backup intact.
            if counts.sessions == 0 || (turn_only && counts.turns == 0) {
                return;
            }
            // Create storage only for the initial publication. Subsequent
            // turns reuse it, and a missing directory leaves a pending retry.
            if previous.sessions == 0 && fs::create_dir_all(dir).is_err() {
                return;
            }
            previous.plus(counts)
        } else {
            counts
        };
        if fat::save(&path, &counts.encode(book), Counts::decode).is_ok() {
            self.checkpoint = Checkpoint::Known(counts);
        }
    }

    pub(super) fn totals(&self) -> Totals {
        self.counts().totals()
    }

    pub(super) fn saved(&self) -> bool {
        matches!(self.checkpoint, Checkpoint::Known(s) if s.sessions > 0 && s == self.counts())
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
    fn activity_screen_keeps_book_totals_but_restarts_the_session() {
        use Cause::*;
        let card = Card::new();
        let id = book("Reading activity");
        let open = |offset| {
            let mut tools = crate::Tools::new(Some(&card.0));
            send(&mut tools.tracker, id, Open, 0, offset);
            tools
        };
        let mut first = open(0);
        send(&mut first.tracker, id, Turn, 50_000, 25);
        send(&mut first.tracker, id, Suspend, 61_000, 25);
        let initial = activity_screen(&first);
        // Identical activity without a writable card changes only the status.
        let mut volatile = crate::Tools::new(None);
        send(&mut volatile.tracker, id, Open, 0, 0);
        send(&mut volatile.tracker, id, Turn, 50_000, 25);
        send(&mut volatile.tracker, id, Suspend, 61_000, 25);
        let unsaved = activity_screen(&volatile);
        let session_end = 576 * initial.stride();
        assert!(initial.pixels()[..session_end] == unsaved.pixels()[..session_end]);
        assert!(initial.pixels()[session_end..] != unsaved.pixels()[session_end..]);
        send(&mut first.tracker, id, Close, 900_000, 25);
        drop(first);

        let mut second = open(25);
        check(&second.tracker, 1, 1, 61_000);
        let fresh = activity_screen(&second);
        let book_end = 364 * initial.stride();
        assert!(initial.pixels()[..book_end] == fresh.pixels()[..book_end]);
        assert!(initial.pixels()[book_end..session_end] != fresh.pixels()[book_end..session_end]);

        // Repeat the same visible interval, with the page hidden for an hour.
        send(&mut second.tracker, id, Hidden, 20_000, 25);
        send(&mut second.tracker, id, Shown, 3_620_000, 25);
        send(&mut second.tracker, id, Turn, 3_650_000, 50);
        send(&mut second.tracker, id, Suspend, 3_661_000, 50);
        check(&second.tracker, 2, 2, 122_000);
        let before = second.tracker.session.as_ref().unwrap().record().clone();
        let path = card.path(id);
        let backup = fs::read(path.with_extension("bak")).unwrap();
        let combined = activity_screen(&second);
        assert!(combined.pixels()[..book_end] != initial.pixels()[..book_end]);
        assert!(
            combined.pixels()[book_end..session_end] == initial.pixels()[book_end..session_end]
        );
        assert!(combined.pixels() == activity_screen(&second).pixels());
        assert_eq!(second.tracker.session.as_ref().unwrap().record(), &before);
        assert_eq!(fs::read(path.with_extension("bak")).unwrap(), backup);
        assert_eq!(saved_totals(&card.0, id).unwrap(), Some(second.totals()));
        assert!(!second.active());
    }

    fn activity_screen(tools: &crate::Tools) -> Frame {
        let mut frame =
            Frame::with_format(480, 800, sinopia_core::PixelFormat::Mono1, 48_000).unwrap();
        tools
            .draw_activity(&mut frame, sinopia_fonts::SERIF)
            .unwrap();
        frame
    }

    #[test]
    fn activity_screen_does_not_repair_or_invent_missing_history() {
        let card = Card::new();
        let id = book("Damage");
        let path = card.path(id);
        let backup = path.with_extension("bak");
        let open = || {
            let mut tools = crate::Tools::new(Some(&card.0));
            send(&mut tools.tracker, id, Cause::Open, 0, 0);
            tools
        };
        let empty = activity_screen(&open());
        assert!(!path.parent().unwrap().exists());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "incomplete").unwrap();
        fs::write(&backup, "damaged").unwrap();
        assert!(activity_screen(&open()).pixels() == empty.pixels());
        assert_eq!(fs::read(&backup).unwrap(), b"damaged");

        let prior = Counts {
            sessions: 3,
            turns: 42,
            active_ms: 91_000,
        }
        .encode(id);
        fs::write(&backup, &prior).unwrap();
        let recovered = open();
        check(&recovered.tracker, 3, 42, 91_000);
        assert!(activity_screen(&recovered).pixels() != empty.pixels());
        assert_eq!(fs::read_to_string(&backup).unwrap(), prior);
        assert_eq!(fs::read(&path).unwrap(), b"incomplete");
        assert!(!path.with_extension("new").exists());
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
    fn sleep_checkpoints_visible_time_and_waking_under_an_overlay_stays_hidden() {
        use Cause::*;
        let card = Card::new();
        let id = book("Sleep and wake");
        let path = card.path(id);
        let backup = path.with_extension("bak");
        let mut tracker = card.open(id, 439);

        // The first wake repaint takes an hour to arrive. Credit resumes
        // only at that acknowledgement, in the same reading session.
        send(&mut tracker, id, Suspend, 4_100, 439);
        check(&card.open(id, 439), 1, 0, 4_100);
        send(&mut tracker, id, Resume, 3_604_100, 439);
        assert!(!backup.exists());
        send(&mut tracker, id, Hidden, 3_605_000, 439);
        check(&card.open(id, 439), 1, 0, 5_000);
        let prior = fs::read(&backup).unwrap();
        send(&mut tracker, id, Suspend, 3_606_000, 439);
        send(&mut tracker, id, Resume, 7_206_000, 439);
        send(&mut tracker, id, Shown, 7_266_000, 439);
        check(&tracker, 1, 0, 5_000);
        assert_eq!(fs::read(&backup).unwrap(), prior);

        send(&mut tracker, id, Turn, 7_267_250, 628);
        send(&mut tracker, id, Suspend, 7_267_750, 628);
        check(&card.open(id, 628), 1, 1, 6_750);
        let prior = fs::read(&backup).unwrap();
        // Failed wake: no Resume. Closing in sleep must not rotate the
        // previous checkpoint or add the idle allowance to the last page.
        send(&mut tracker, id, Close, 10_867_750, 628);
        check(&tracker, 1, 1, 6_750);
        assert_eq!(fs::read(&backup).unwrap(), prior);
        check(&card.open(id, 628), 1, 1, 6_750);
    }

    #[test]
    fn review_return_retries_a_failed_time_checkpoint_once_before_power_loss() {
        use Cause::*;
        for prior_turn in [false, true] {
            let card = Card::new();
            let id = book("Checking progress");
            let path = card.path(id);
            let stage = path.with_extension("new");
            let mut reader = card.open(id, 0);
            let page = u64::from(prior_turn);
            if prior_turn {
                send(&mut reader, id, Turn, 500, page);
            }
            fs::create_dir_all(&stage).unwrap();
            send(&mut reader, id, Suspend, 2_000, page);
            assert!(!reader.saved());
            fs::remove_dir(&stage).unwrap();
            send(&mut reader, id, Resume, 902_000, page);
            assert!(reader.saved());
            check(&reader, 1, page, 2_000);

            // A duplicate notification while visible may settle time in
            // RAM, but must not schedule another write on every redraw.
            let backup = path.with_extension("bak");
            let previous = fs::read(&backup).ok();
            for retry in 1..=100 {
                send(&mut reader, id, Resume, 902_000 + retry, page);
            }
            check(&reader, 1, page, 2_100);
            drop(reader); // Abrupt loss of RAM before another checkpoint.
            check(&card.open(id, page), 1, page, 2_000);
            assert_eq!(fs::read(backup).ok(), previous);
        }
    }

    #[test]
    fn repeated_reviews_and_power_sleep_publish_each_visible_interval_once() {
        use Cause::*;
        let card = Card::new();
        let id = book("Offline comparison");
        let path = card.path(id);
        let stage = path.with_extension("new");
        let backup = path.with_extension("bak");

        for boot in 0..10 {
            let mut reader = card.open(id, boot * 10 * 42);
            check(&reader, boot, boot * 10, boot * 12_500);
            for review in 0..10 {
                let turn = boot * 10 + review + 1;
                let page = turn * 42;
                let start = review * 1_000_000;
                let block_turn = turn % 5 == 0;
                let block_time = turn % 5 == 2;
                if block_turn {
                    fs::create_dir(&stage).unwrap();
                }
                send(&mut reader, id, Turn, start + 1_000, page);
                assert_eq!(reader.saved(), !block_turn);
                let preceding = fs::read(&path).unwrap();
                if block_time {
                    fs::create_dir(&stage).unwrap();
                }

                // Alternate a menu directly over the page and a menu
                // covering an already hidden page. A review never moves
                // the local anchor. Its network wait exceeds the idle cap.
                let covered = review % 2 == 0;
                if covered {
                    send(&mut reader, id, Hidden, start + 1_250, page);
                }
                send(&mut reader, id, Suspend, start + 1_250, page);
                check(&reader, boot + 1, turn, turn * 1_250);
                if block_turn || block_time {
                    assert!(!reader.saved());
                    assert_eq!(fs::read(&path).unwrap(), preceding);
                    fs::remove_dir(&stage).unwrap();
                }

                let end = start + 1_000_000;
                if review == 9 {
                    // Power from review closes while suspended. Only
                    // Close can retry the last blocked turn before boot.
                    send(&mut reader, id, Close, end, page);
                } else {
                    if covered {
                        send(&mut reader, id, Resume, end - 60_000, page);
                        send(&mut reader, id, Shown, end, page);
                    } else {
                        send(&mut reader, id, Resume, end, page);
                    }
                    send(&mut reader, id, Turn, end, page); // Replayed acknowledgement.
                }
                assert!(reader.saved());
                check(&reader, boot + 1, turn, turn * 1_250);
                assert_eq!(saved_totals(&card.0, id).unwrap(), Some(reader.totals()));
                // Exactly one rotation since the turn attempt, including
                // any retry. A duplicate write would replace this backup.
                assert_eq!(fs::read(&backup).unwrap(), preceding);
                assert!(!stage.exists());
            }
        }
        check(&card.open(id, 4_200), 10, 100, 125_000);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 2);
    }

    #[test]
    fn settings_timeout_and_visible_idle_sleep_credit_different_intervals() {
        use Cause::*;
        let card = Card::new();
        let id = book("Daily reading");
        let mut reader = card.open(id, 0);
        send(&mut reader, id, Turn, 4_000, 42);
        send(&mut reader, id, Suspend, 6_000, 42); // Settings
        send(&mut reader, id, Resume, 66_000, 42);
        send(&mut reader, id, Suspend, 69_000, 42); // Settings again
        check(&reader, 1, 1, 9_000);
        let saved = fs::read(card.path(id)).unwrap();
        // Fifteen minutes pass in settings. Close directly for deep sleep.
        send(&mut reader, id, Close, 969_000, 42);
        drop(reader);
        assert_eq!(fs::read(card.path(id)).unwrap(), saved);

        let mut reader = card.open(id, 42);
        check(&reader, 1, 1, 9_000);
        // With the page visible the same timeout earns the five-minute cap.
        send(&mut reader, id, Suspend, 900_000, 42);
        send(&mut reader, id, Close, 900_100, 42);
        drop(reader);
        check(&card.open(id, 42), 2, 1, 309_000);
    }

    #[test]
    fn recovered_history_distinguishes_a_presented_turn_from_a_rejected_frame() {
        use crate::{Tools, overview::OverviewScan};
        use sinopia_core::{
            Display, Input, PixelFormat, Publication,
            controls::{Change, Command, ReaderScreen},
        };
        use sinopia_fonts::SERIF;

        struct Panel {
            reject: bool,
        }

        impl Display for Panel {
            type Error = io::Error;

            fn present(&mut self, frame: &Frame) -> io::Result<()> {
                assert!(frame.pixels().iter().any(|&byte| byte != 0xff));
                if self.reject {
                    return Err(io::Error::other("refresh failed"));
                }
                Ok(())
            }
        }

        // Device adapters supply only acknowledged events. Inject elapsed
        // times at the tracker boundary instead of sleeping in Tools::event.
        let replay = |reject| {
            let card = Card::new();
            let epub = include_bytes!("../../sinopia-core/tests/fixtures/the-tide-clock.epub");
            let book = Publication::open(&epub[..]).unwrap();
            let id = book.book_id();
            let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
            let reader =
                TextReader::from_publication(book.into(), 0, SERIF, &frame, TextStyle::new(24))
                    .unwrap();
            let mut screen = ReaderScreen::new(reader, SERIF, 24);
            let mut tools = Tools::new(Some(&card.0));
            let mut panel = Panel { reject: false };
            let event = |position, cause, ms| ReadingEvent {
                book: id,
                position,
                cause,
                elapsed: Duration::from_millis(ms),
            };
            screen.render(&mut frame, SERIF).unwrap();
            panel.present(&frame).unwrap();
            tools.tracker.event(event(screen.anchor(), Cause::Open, 0));
            let turn = Command::Turn(Input::Next);
            assert_eq!(screen.handle(turn, &frame).unwrap(), Change::Turned);
            screen.render(&mut frame, SERIF).unwrap();
            panel.present(&frame).unwrap();
            let mut displayed = screen.anchor();
            tools.tracker.event(event(displayed, Cause::Turn, 1_250));
            assert!(tools.tracker.saved());
            let path = card.path(id);
            let committed = fs::read(&path).unwrap();

            // Block rotation after the new snapshot is written and synced.
            // A second reader must still see only the first 1.25 seconds.
            let backup = path.with_extension("bak");
            let staged = path.with_extension("new");
            fs::create_dir(&backup).unwrap();
            assert_eq!(tools.open(), Change::Opened);
            assert!(tools.draw(screen.reader(), &mut frame, SERIF).unwrap());
            panel.present(&frame).unwrap();
            tools.tracker.event(event(displayed, Cause::Hidden, 4_500));
            assert!(!tools.tracker.saved());
            check(&tools.tracker, 1, 1, 4_500);
            assert!(staged.is_file());
            assert_eq!(fs::read(&path).unwrap(), committed);
            assert_eq!(saved_totals(&card.0, id).unwrap().unwrap().active_ms, 1_250);
            fs::remove_dir(&backup).unwrap();

            let press = |tools: &mut Tools, key| tools.command(key, screen.reader(), &frame, SERIF);
            assert_eq!(press(&mut tools, Command::Select), Change::Redraw);
            assert_eq!(press(&mut tools, turn), Change::None);
            assert_eq!(press(&mut tools, Command::Back), Change::Closed);
            screen.render(&mut frame, SERIF).unwrap();
            panel.present(&frame).unwrap();
            tools.tracker.event(event(displayed, Cause::Shown, 654_500));
            // Cancellation is the first chance to publish the time
            // earned before the overlay. A restart now must recover it.
            assert!(tools.tracker.saved());
            assert_eq!(saved_totals(&card.0, id).unwrap(), Some(tools.totals()));
            assert_eq!(fs::read(&backup).unwrap(), committed);
            let recovered = fs::read(&path).unwrap();
            assert!(!staged.exists());
            assert_eq!(screen.handle(turn, &frame).unwrap(), Change::Turned);
            assert_ne!(screen.anchor(), displayed);
            screen.render(&mut frame, SERIF).unwrap();
            panel.reject = reject;
            if panel.present(&frame).is_ok() {
                displayed = screen.anchor();
                tools.tracker.event(event(displayed, Cause::Turn, 656_750));
            }
            tools.tracker.event(event(displayed, Cause::Close, 656_750));
            assert!(tools.tracker.saved());
            assert_eq!(fs::read(&backup).unwrap(), recovered);
            assert!(!staged.exists());
            drop(tools);

            // Restart twice with fresh clock origins. Only the first restart
            // earns a session. A zero-time reopen must not rotate the backup.
            let mut restart = Tools::new(Some(&card.0));
            restart.tracker.event(event(displayed, Cause::Open, 0));
            assert_eq!(restart.totals().active_ms, 6_750);
            restart.tracker.event(event(displayed, Cause::Close, 500));
            drop(restart);
            let before = fs::read(&backup).unwrap();
            let mut restart = Tools::new(Some(&card.0));
            restart.tracker.event(event(displayed, Cause::Open, 0));
            restart.tracker.event(event(displayed, Cause::Close, 0));
            assert_eq!(fs::read(&backup).unwrap(), before);
            let mut scan = OverviewScan::open(&card.0).unwrap();
            while !scan.advance(1).unwrap() {}
            assert_eq!(scan.skipped(), 0);
            assert_eq!(scan.overview().books, 1);
            assert_eq!(scan.overview().totals, restart.totals());
            restart.totals()
        };

        // 4.5s before Tools + 2.25s after Tools + 0.5s on restart.
        // The successful trace supplies a deliberately wrong count for
        // the rejected frame, with all other expected fields identical.
        let expected = |turns| Totals {
            sessions: 2,
            turns,
            active_ms: 7_250,
            undated_ms: 7_250,
            today_ms: None,
        };
        assert_eq!(replay(false), expected(2));
        let rejected = replay(true);
        assert_ne!(rejected, expected(2));
        assert_eq!(rejected, expected(1));
    }

    #[test]
    fn statistics_and_dictionary_share_only_the_visible_reading_intervals() {
        use crate::{Tools, menu::Panel};
        use sinopia_core::{
            Input, PixelFormat,
            controls::{Change, Command},
        };
        const FONT: &[u8] =
            include_bytes!("../../sinopia-core/tests/fixtures/LiberationSerif-Regular.ttf");
        let card = Card::new();
        let metadata = "StarDict's dict ifo file\nversion=3.0.0\nbookname=Sea\n\
                        wordcount=1\nidxfilesize=12\nsametypesequence=m\n";
        // Include a damaged second set to exercise the chooser while hidden.
        fs::write(card.0.join("dictionary4.ifo"), b"invalid").unwrap();
        fs::write(card.0.join("dictionary.ifo"), metadata).unwrap();
        fs::write(card.0.join("dictionary.idx"), b"sea\0\0\0\0\0\0\0\0\x05").unwrap();
        fs::write(card.0.join("dictionary.dict"), b"Ocean").unwrap();
        let mut frame = Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap();
        let mut reader =
            TextReader::new("Sea\n".repeat(100), FONT, &frame, TextStyle::new(24)).unwrap();
        let id = reader.book_id();
        let path = card.path(id);
        let backup = path.with_extension("bak");
        let mut previous = card.open(id, 0);
        send(&mut previous, id, Cause::Turn, 8000, 10);
        send(&mut previous, id, Cause::Close, 10_000, 10);

        // Replay host acknowledgements with deterministic elapsed times.
        let acknowledge = |tools: &mut Tools, position, cause, ms| {
            tools.tracker.event(ReadingEvent {
                book: id,
                position,
                cause,
                elapsed: Duration::from_millis(ms),
            });
        };
        let mut tools = Tools::new(Some(&card.0));
        acknowledge(&mut tools, reader.position(), Cause::Open, 0);
        assert_eq!(tools.tracker.activity(), Activity::default());
        assert!(reader.try_turn(Input::Next).unwrap());
        let anchor = reader.position();
        acknowledge(&mut tools, anchor, Cause::Turn, 2000);
        let press =
            |tools: &mut Tools, frame: &Frame, key| tools.command(key, &reader, frame, FONT);
        for (destination, hidden, active_ms, exit) in [
            (Panel::Session, 5000, 5000, Command::Select),
            (Panel::Dictionary, 608_000, 8000, Command::Back),
            (Panel::Session, 1_212_000, 12_000, Command::Back),
        ] {
            assert_eq!(tools.open(), Change::Opened);
            assert!(tools.draw(&reader, &mut frame, FONT).unwrap());
            acknowledge(&mut tools, anchor, Cause::Hidden, hidden);
            let record = tools.tracker.session.as_ref().unwrap().record().clone();
            let bytes = fs::read(&path).unwrap();
            let old = fs::read(&backup).unwrap();
            let activity = Activity {
                turns: 1,
                active_ms,
            };
            assert_eq!(tools.tracker.activity(), activity);
            check(&tools.tracker, 2, 2, 10_000 + active_ms);

            if destination == Panel::Dictionary {
                assert_eq!(press(&mut tools, &frame, Command::Down), Change::Redraw);
                assert_eq!(press(&mut tools, &frame, Command::Select), Change::Redraw);
                assert!(!tools.loading());
                assert_eq!(tools.advance(&reader), Change::None);
                assert_eq!(press(&mut tools, &frame, Command::Select), Change::Redraw);
                assert!(tools.loading());
                assert_eq!(tools.advance(&reader), Change::Redraw);
                assert_eq!(tools.overlay.selected_word(&reader), Some("Sea"));
                assert_eq!(press(&mut tools, &frame, Command::Select), Change::Redraw);
            } else {
                for key in [Command::Select, Command::Down, Command::Up, Command::Down] {
                    assert_eq!(press(&mut tools, &frame, key), Change::Redraw);
                    assert!(tools.draw(&reader, &mut frame, FONT).unwrap());
                }
                assert_eq!(press(&mut tools, &frame, Command::Down), Change::None);
            }
            assert_eq!(tools.panel, destination);
            assert!(tools.draw(&reader, &mut frame, FONT).unwrap());
            assert_eq!(
                press(&mut tools, &frame, Command::Turn(Input::Next)),
                Change::None
            );
            assert_eq!(press(&mut tools, &frame, exit), Change::Closed);
            assert_eq!(tools.tracker.session.as_ref().unwrap().record(), &record);
            assert_eq!(reader.position(), anchor);
            acknowledge(&mut tools, anchor, Cause::Shown, hidden + 600_000);
            assert_eq!(tools.tracker.activity(), activity);
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert_eq!(fs::read(&backup).unwrap(), old);
            assert!(!path.with_extension("new").exists());
        }
        // The final ten visible minutes receive only five minutes of credit.
        acknowledge(&mut tools, anchor, Cause::Close, 2_412_000);
        let reopened = card.open(id, anchor.byte_offset);
        check(&reopened, 2, 2, 22_000 + IDLE_MS);
        assert_eq!(reopened.activity(), Activity::default());
        assert_eq!(reopened.totals().average_session_ms(), Some(161_000));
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
    fn home_totals_survive_fifty_turns_and_ten_cold_wakes() {
        use crate::Tools;
        use sinopia_core::{
            Input, PixelFormat, ProgressStore,
            controls::{Change, Command, ReaderScreen},
        };
        use sinopia_fonts::SERIF;
        use sinopia_storage::FileProgressStore;

        let card = Card::new();
        let text = "A lantern on the shore marked the way home.\n\n".repeat(2000);
        let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let open = || {
            let reader = TextReader::new(&text, SERIF, &frame, TextStyle::new(24)).unwrap();
            ReaderScreen::new(reader, SERIF, 24)
        };
        let mut screen = open();
        let id = screen.reader().book_id();
        let staged = card.path(id).with_extension("new");
        let mut progress = FileProgressStore::on_fat(&card.0);
        let event = |position, cause, ms| ReadingEvent {
            book: id,
            position,
            cause,
            elapsed: Duration::from_millis(ms),
        };
        let expected = |sessions, turns, active_ms| Totals {
            sessions,
            turns,
            active_ms,
            undated_ms: active_ms,
            today_ms: None,
        };
        let mut tools = Tools::new(Some(&card.0));
        tools.tracker.event(event(screen.anchor(), Cause::Open, 0));
        for turn in 1..=50 {
            let before = screen.anchor();
            let next = Command::Turn(Input::Next);
            assert_eq!(screen.handle(next, &frame).unwrap(), Change::Turned);
            let page = screen.anchor();
            assert!(page.byte_offset > before.byte_offset);
            progress.save(id, page).unwrap();
            let ack = event(page, Cause::Turn, turn * 1000);
            if turn % 5 == 0 {
                fs::create_dir(&staged).unwrap();
                tools.tracker.event(ack);
                assert!(!tools.tracker.saved());
                fs::remove_dir(&staged).unwrap();
            }
            tools.tracker.event(ack);
            tools.tracker.event(ack);
            assert_eq!(tools.totals(), expected(1, turn, turn * 1000));
            assert_eq!(saved_totals(&card.0, id).unwrap(), Some(tools.totals()));
        }

        let page = screen.anchor();
        let mut now = 50_000;
        for cycle in 1..=10 {
            // Home and settings share a suspension. A second suspend
            // while changing panels must not credit the hidden interval.
            let active = 50_000 + (cycle - 1) * 1000;
            tools.tracker.event(event(page, Cause::Suspend, now + 250));
            let home = expected(cycle, 50, active + 250);
            assert_eq!(tools.totals(), home);
            tools
                .tracker
                .event(event(page, Cause::Suspend, now + 60_250));
            assert_eq!(tools.totals(), home);
            assert_eq!(saved_totals(&card.0, id).unwrap(), Some(home));

            // Resume after the page repaint, read 750 ms, then sleep.
            tools
                .tracker
                .event(event(page, Cause::Resume, now + 900_250));
            tools
                .tracker
                .event(event(page, Cause::Suspend, now + 901_000));
            tools
                .tracker
                .event(event(page, Cause::Close, now + 999_000));
            assert_eq!(tools.totals(), expected(cycle, 50, active + 1000));
            drop(tools);
            drop(screen);

            // Fresh RAM and monotonic origin. The wake itself earns
            // neither a turn nor a session, even on the final boot.
            now = 0;
            screen = open();
            let saved = FileProgressStore::on_fat(&card.0)
                .load(id)
                .unwrap()
                .unwrap();
            assert!(screen.restore(saved).unwrap());
            assert_eq!(screen.anchor(), page);
            tools = Tools::new(Some(&card.0));
            tools
                .tracker
                .event(event(screen.anchor(), Cause::Open, now));
            assert_eq!(tools.totals(), expected(cycle, 50, active + 1000));
        }
        assert_eq!(tools.totals(), expected(10, 50, 60_000));
        assert_eq!(fs::read_dir(card.0.join(DIRECTORY)).unwrap().count(), 2);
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
    fn fifty_turns_across_books_and_ten_cold_sleeps_preserve_each_books_time() {
        use crate::overview::OverviewScan;
        use Cause::*;
        let card = Card::new();
        let (a, b) = (book("Morning"), book("Evening"));
        let stage = |id| card.path(id).with_extension("new");
        let rollover = 1_u64 << 32;

        for boot in 0..10 {
            let (start_a, start_b) = (boot * 30, boot * 20);
            let mut reader = card.open(a, start_a);
            check(&reader, boot, boot * 3, boot * 4_000);
            for n in 1..=3 {
                send(&mut reader, a, Turn, n * 1_000, start_a + n * 10);
            }
            let page = start_a + 30;
            let committed = fs::read(card.path(a)).unwrap();

            // The overlay and sleep both fail to publish the same 250 ms.
            // Recover the card only after the first return attempt. Either
            // dismissal order must preserve the other pending retry.
            fs::create_dir(stage(a)).unwrap();
            send(&mut reader, a, Hidden, 3_250, page);
            send(&mut reader, a, Suspend, 4_000, page);
            let (first, last) = if boot % 2 == 0 {
                (Resume, Shown)
            } else {
                (Shown, Resume)
            };
            send(&mut reader, a, first, rollover - 1, page);
            assert!(!reader.saved());
            assert_eq!(fs::read(card.path(a)).unwrap(), committed);
            fs::remove_dir(stage(a)).unwrap();
            send(&mut reader, a, last, rollover + 3_250, page);
            assert!(reader.saved());
            check(&reader, boot + 1, boot * 3 + 3, boot * 4_000 + 3_250);
            // A stale low timestamp and a replay of the displayed page
            // cannot manufacture a fourth turn after cancellation.
            send(&mut reader, a, Turn, 3_500, page + 10);
            send(&mut reader, a, Turn, rollover + 3_500, page);
            send(&mut reader, a, Hidden, rollover + 4_000, page);
            send(&mut reader, a, Close, rollover + 800_000, page);
            assert!(reader.saved());
            let closed = fs::read(card.path(a)).unwrap();

            // Switch at a fresh clock origin. Late input for A must not
            // advance B's clock. Its last turn survives via Close alone.
            send(&mut reader, b, Open, 0, start_b);
            check(&reader, boot, boot * 2, boot * 2_000);
            send(&mut reader, a, Turn, rollover + 900_000, page + 10);
            send(&mut reader, b, Turn, 500, start_b + 10);
            fs::create_dir(stage(b)).unwrap();
            send(&mut reader, b, Turn, 1_500, start_b + 20);
            send(&mut reader, b, Suspend, 2_000, start_b + 20);
            assert!(!reader.saved());
            fs::remove_dir(stage(b)).unwrap();
            send(&mut reader, b, Close, rollover + 2_000, start_b + 20);
            assert!(reader.saved());
            drop(reader);

            let cycles = boot + 1;
            assert_eq!(fs::read(card.path(a)).unwrap(), closed);
            check(&card.open(a, page), cycles, cycles * 3, cycles * 4_000);
            check(
                &card.open(b, start_b + 20),
                cycles,
                cycles * 2,
                cycles * 2_000,
            );
        }

        let mut scan = OverviewScan::open(&card.0).unwrap();
        while !scan.advance(1).unwrap() {}
        assert_eq!(scan.skipped(), 0);
        assert_eq!(scan.overview().books, 2);
        assert_eq!(
            scan.overview().totals,
            Totals {
                sessions: 20,
                turns: 50,
                active_ms: 60_000,
                undated_ms: 60_000,
                today_ms: None,
            }
        );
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
    fn sleep_and_close_recheck_the_last_turn_before_losing_ram() {
        use Cause::*;
        let card = Card::new();
        let id = book("Cold boot");
        let path = card.path(id);
        let backup = path.with_extension("bak");
        let staging = path.with_extension("new");
        let mut first = card.open(id, 0);
        send(&mut first, id, Turn, 1_000, 10);
        let previous = fs::read(&path).unwrap();
        send(&mut first, id, Turn, 2_500, 20);
        let latest = fs::read(&path).unwrap();
        send(&mut first, id, Hidden, 2_500, 20);

        // The last checkpoint deteriorates while the shelf covers the page.
        // A failed repair must retain the exact contribution for a retry.
        fs::write(&path, &latest[..latest.len() - 1]).unwrap();
        fs::create_dir(&staging).unwrap();
        send(&mut first, id, Suspend, 300_000, 20);
        check(&first, 1, 2, 2_500);
        assert!(!first.saved());
        check(&card.open(id, 20), 1, 1, 1_000);
        fs::remove_dir(&staging).unwrap();
        send(&mut first, id, Close, 600_000, 20);
        assert!(first.saved());
        assert_eq!(fs::read(&path).unwrap(), latest);
        assert_eq!(fs::read(&backup).unwrap(), previous);
        drop(first);

        let mut second = card.open(id, 20);
        check(&second, 1, 2, 2_500);
        send(&mut second, id, Turn, 0, 20); // Replay the restored anchor.
        send(&mut second, id, Turn, 750, 30);
        fs::rename(&path, &staging).unwrap();
        send(&mut second, id, Suspend, 750, 30);
        drop(second); // No Close after a cold reset.
        assert!(!staging.exists());
        assert_eq!(fs::read(&backup).unwrap(), latest);
        check(&card.open(id, 30), 2, 3, 3_250);
    }

    #[test]
    fn unavailable_checkpoint_at_sleep_is_rechecked_without_readding_the_baseline() {
        use Cause::*;
        let card = Card::new();
        let id = book("Removable media");
        let path = card.path(id);
        let directory = path.parent().unwrap();
        let offline = card.0.join("offline");
        let mut tracker = card.open(id, 0);
        send(&mut tracker, id, Turn, 500, 10);
        let committed = fs::read(&path).unwrap();
        fs::rename(directory, &offline).unwrap();
        send(&mut tracker, id, Suspend, 800, 10);
        assert!(!tracker.saved());
        assert!(!directory.exists());

        fs::rename(&offline, directory).unwrap();
        send(&mut tracker, id, Resume, 60_500, 10);
        assert!(tracker.saved());
        check(&card.open(id, 10), 1, 1, 800);
        assert_eq!(fs::read(path.with_extension("bak")).unwrap(), committed);
        let recovered = fs::read(&path).unwrap();
        send(&mut tracker, id, Turn, 61_250, 20);
        assert!(tracker.saved());
        assert_eq!(fs::read(path.with_extension("bak")).unwrap(), recovered);
        check(&card.open(id, 20), 1, 2, 1_550);
    }

    #[test]
    fn history_returning_after_open_survives_a_rapid_shelf_and_power_cycle() {
        use Cause::*;
        let card = Card::new();
        let id = book("Resumed");
        let path = card.path(id);
        let mut reader = card.open(id, 0);
        send(&mut reader, id, Turn, 250, 42);
        drop(reader);
        let original = fs::read(&path).unwrap();

        let directory = path.parent().unwrap();
        let offline = card.0.join("offline");
        // A zero-time opening followed by settings must recover the turn
        // on wake even if there is no new activity to save.
        fs::rename(directory, &offline).unwrap();
        let mut reader = card.open(id, 42);
        send(&mut reader, id, Suspend, 0, 42);
        fs::rename(&offline, directory).unwrap();
        send(&mut reader, id, Resume, 900_000, 42);
        check(&reader, 1, 1, 250);
        send(&mut reader, id, Close, 900_000, 42);
        assert_eq!(fs::read(&path).unwrap(), original);
        assert!(!path.with_extension("bak").exists());

        // This time the record returns just before the first shelf save.
        fs::rename(directory, &offline).unwrap();
        let mut reader = card.open(id, 42);
        fs::rename(&offline, directory).unwrap();
        send(&mut reader, id, Hidden, 1, 42);
        check(&reader, 2, 1, 251);
        assert_eq!(fs::read(path.with_extension("bak")).unwrap(), original);
        let shelf = fs::read(&path).unwrap();
        for (cause, ms) in [
            (Suspend, 1),
            (Resume, 5_001),
            (Shown, 5_001),
            (Hidden, 5_001),
            (Suspend, 5_001),
            (Close, 905_001),
        ] {
            send(&mut reader, id, cause, ms, 42);
            check(&reader, 2, 1, 251);
        }
        drop(reader);
        assert_eq!(fs::read(&path).unwrap(), shelf);
        assert_eq!(fs::read(path.with_extension("bak")).unwrap(), original);
        check(&card.open(id, 42), 2, 1, 251);
    }

    #[test]
    fn retrying_an_acknowledged_turn_repairs_only_an_unpublished_turn() {
        let card = Card::new();
        let id = book("Retry");
        let path = card.path(id);
        let staged = path.with_extension("new");
        let backup = path.with_extension("bak");
        let mut reader = card.open(id, 0);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for turn in 1..=2 {
            // Retry the same acknowledged page once the card can write.
            // Power could be lost before any other checkpoint.
            fs::create_dir(&staged).unwrap();
            send(&mut reader, id, Cause::Turn, turn * 1000, turn);
            assert!(!reader.saved());
            fs::remove_dir(&staged).unwrap();
            send(&mut reader, id, Cause::Turn, turn * 1000, turn);
            assert!(reader.saved());
            check(&card.open(id, turn), 1, turn, turn * 1000);

            // Later duplicates can settle time in RAM but may not rotate
            // a healthy checkpoint or displace its preceding backup.
            let prior = fs::read(&backup).ok();
            send(&mut reader, id, Cause::Turn, turn * 1000 + 100, turn);
            check(&reader, 1, turn, turn * 1000 + 100);
            check(&card.open(id, turn), 1, turn, turn * 1000);
            assert_eq!(fs::read(&backup).ok(), prior);
        }
    }

    #[test]
    fn returning_to_the_page_retries_a_blocked_turn_before_a_cold_restart() {
        use Cause::*;
        for (cover, uncover) in [(Hidden, Shown), (Suspend, Resume)] {
            let card = Card::new();
            let id = book("Turn and cover");
            let path = card.path(id);
            let mut reader = card.open(id, 0);
            // A completed turn and the subsequent overlay both failed to
            // checkpoint. Recovery must not depend on one more page turn.
            fs::create_dir_all(path.with_extension("new")).unwrap();
            send(&mut reader, id, Turn, 100, 42);
            send(&mut reader, id, cover, 101, 42);
            assert!(!reader.saved());
            assert!(!path.exists());
            fs::remove_dir(path.with_extension("new")).unwrap();
            send(&mut reader, id, uncover, 900_101, 42);
            assert!(reader.saved());
            drop(reader);
            check(&card.open(id, 42), 1, 1, 101);
            assert!(!path.with_extension("bak").exists());
        }
    }

    #[test]
    fn a_turn_and_shelf_visit_do_not_recreate_a_missing_history_directory() {
        use Cause::*;
        let card = Card::new();
        let id = book("Missing media");
        let path = card.path(id);
        let directory = path.parent().unwrap();
        let offline = card.0.join("offline");
        let mut reader = card.open(id, 0);
        send(&mut reader, id, Turn, 100, 42);
        fs::rename(directory, &offline).unwrap();
        send(&mut reader, id, Turn, 102, 84);
        send(&mut reader, id, Hidden, 103, 84);
        assert!(!reader.saved());
        assert!(!directory.exists());
        fs::rename(offline, directory).unwrap();
        send(&mut reader, id, Shown, 500, 84);
        check(&card.open(id, 84), 1, 2, 103);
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
        let mut saturated = card.open(a, 0);
        send(&mut saturated, a, Cause::Turn, 1234, 10);
        assert_eq!(saturated.totals(), max.totals());
        assert_eq!(
            saturated.activity(),
            Activity {
                turns: 1,
                active_ms: 1234
            }
        );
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
