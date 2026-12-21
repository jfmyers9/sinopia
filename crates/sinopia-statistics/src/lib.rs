//! Local reading sessions. Hosts supply monotonic timestamps and optional local
//! dates. Only cumulative records cross the persistence boundary.
#![no_std]

extern crate alloc;

mod record;

#[cfg(any(test, feature = "filesystem"))]
extern crate std;
#[cfg(any(test, feature = "filesystem"))]
mod filesystem;
#[cfg(feature = "filesystem")]
pub use filesystem::FileStore;

use alloc::collections::BTreeMap;
use sinopia_core::{
    BookId, ReadingPosition,
    controls::{Cause as ReaderCause, ReadingEvent},
};

/// Host-local calendar day (days since 1970-01-01). Never used for elapsed time.
pub type Day = i32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Open,
    /// A deliberate Next or Previous that the reader successfully applied.
    Turn,
    FailedTurn,
    Jump,
    Reflow,
    Hidden,
    Shown,
    Suspend,
    Resume,
    /// Date boundary or change in availability of the calendar clock.
    Clock,
    Close,
}

#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub book: BookId,
    pub position: ReadingPosition,
    /// Milliseconds on one monotonic timeline, relative to any fixed origin.
    pub elapsed_ms: u64,
    /// Date effective from this event forward. None means undated.
    pub day: Option<Day>,
    pub cause: Cause,
}

impl Event {
    /// Attach the host's optional local day to a shared reader event.
    /// Truncate fractional milliseconds and saturate durations above u64::MAX ms.
    /// A host can also send a separate [Cause::Clock] at a date boundary.
    pub fn from_reading_event(event: ReadingEvent, day: Option<Day>) -> Self {
        Self {
            book: event.book,
            position: event.position,
            elapsed_ms: event.elapsed.as_millis().try_into().unwrap_or(u64::MAX),
            day,
            cause: match event.cause {
                ReaderCause::Open => Cause::Open,
                ReaderCause::Turn => Cause::Turn,
                ReaderCause::Jump => Cause::Jump,
                ReaderCause::Reflow => Cause::Reflow,
                ReaderCause::Hidden => Cause::Hidden,
                ReaderCause::Shown => Cause::Shown,
                ReaderCause::Suspend => Cause::Suspend,
                ReaderCause::Resume => Cause::Resume,
                ReaderCause::Close => Cause::Close,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Update {
    Ignored,
    Updated,
    /// Checkpoint the record now, before sleeping or dropping the session.
    Flush,
}

/// One cumulative snapshot. A replay uses the same (book, id) as the original.
/// No running timer survives a restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    book: BookId,
    id: u64,
    revision: u64,
    position: ReadingPosition,
    active_ms: BTreeMap<Option<Day>, u64>,
    turns: u64,
    closed: bool,
}

impl Record {
    pub fn book(&self) -> BookId {
        self.book
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn position(&self) -> ReadingPosition {
        self.position
    }

    pub fn closed(&self) -> bool {
        self.closed
    }

    pub fn turns(&self) -> u64 {
        self.turns
    }

    pub fn time_ms(&self, day: Option<Day>) -> u64 {
        self.active_ms.get(&day).copied().unwrap_or_default()
    }

    pub fn active_ms(&self) -> u64 {
        self.active_ms.values().sum()
    }

    fn supersedes(&self, old: &Self) -> bool {
        !old.closed && self.revision > old.revision
    }
}

/// One open-to-close interaction, including any number of menus and sleeps.
pub struct Session {
    record: Record,
    last_ms: u64,
    day: Option<Day>,
    hidden: bool,
    suspended: bool,
    idle_ms: u64,
    remaining_ms: u64,
}

impl Session {
    /// Use History::next_id for a new opening. Keep the id for retries/replays.
    pub fn start(id: u64, open: Event, idle_ms: u64) -> Option<Self> {
        if open.cause != Cause::Open {
            return None;
        }
        Some(Self {
            record: Record {
                book: open.book,
                id,
                revision: 1,
                position: open.position,
                active_ms: BTreeMap::new(),
                turns: 0,
                closed: false,
            },
            last_ms: open.elapsed_ms,
            day: open.day,
            hidden: false,
            suspended: false,
            idle_ms,
            remaining_ms: idle_ms,
        })
    }

    pub fn record(&self) -> &Record {
        &self.record
    }

    fn visible(&self) -> bool {
        !self.hidden && !self.suspended
    }

    /// Settle the preceding interval under the *old* visibility and date.
    /// Only returning to reading or a successful turn renews the idle budget.
    pub fn apply(&mut self, event: Event) -> Update {
        if self.record.closed
            || event.book != self.record.book
            || event.elapsed_ms < self.last_ms
            || event.cause == Cause::Open
        {
            return Update::Ignored;
        }

        let visible = self.visible();
        if visible {
            let credit = (event.elapsed_ms - self.last_ms).min(self.remaining_ms);
            if credit > 0 {
                *self.record.active_ms.entry(self.day).or_default() += credit;
                self.remaining_ms -= credit;
            }
        }
        self.last_ms = event.elapsed_ms;
        self.day = event.day;
        self.record.revision += 1;

        match event.cause {
            Cause::Turn if visible && event.position != self.record.position => {
                self.record.turns += 1;
                self.remaining_ms = self.idle_ms;
            }
            Cause::Hidden => self.hidden = true,
            Cause::Shown => self.hidden = false,
            Cause::Suspend => self.suspended = true,
            Cause::Resume => self.suspended = false,
            Cause::Close => self.record.closed = true,
            _ => {}
        }
        if !visible && self.visible() {
            self.remaining_ms = self.idle_ms;
        }
        self.record.position = event.position;
        match event.cause {
            Cause::Suspend | Cause::Close => Update::Flush,
            _ => Update::Updated,
        }
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Totals {
    pub sessions: u64,
    pub turns: u64,
    pub active_ms: u64,
    pub undated_ms: u64,
    /// None when the caller does not know today's date.
    pub today_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DailyTime {
    pub day: Day,
    pub active_ms: u64,
}

/// Latest checkpoint for each session of one book. Keep one writer per book.
pub struct History {
    book: BookId,
    high_water: u64,
    records: BTreeMap<u64, Record>,
}

impl History {
    pub fn new(book: BookId) -> Self {
        Self {
            book,
            high_water: 0,
            records: BTreeMap::new(),
        }
    }

    pub fn next_id(&self) -> Option<u64> {
        self.high_water.checked_add(1)
    }

    pub fn records(&self) -> impl Iterator<Item = &Record> {
        self.records.values()
    }

    /// A stale or repeated checkpoint never adds another session.
    pub fn insert(&mut self, record: &Record) -> bool {
        if record.book != self.book
            || self
                .records
                .get(&record.id)
                .is_some_and(|old| !record.supersedes(old))
        {
            return false;
        }
        self.high_water = self.high_water.max(record.id);
        self.records.insert(record.id, record.clone());
        true
    }

    /// Today first, followed by the preceding six local dates, including
    /// zeroes for days without reading. Undated time stays in all-time totals.
    /// Returns None without a calendar or if the date range cannot fit in Day.
    pub fn last_seven_days(&self, today: Option<Day>) -> Option<[DailyTime; 7]> {
        let today = today?;
        let first = today.checked_sub(6)?;
        let mut days = core::array::from_fn(|i| DailyTime {
            day: today - i as Day,
            active_ms: 0,
        });
        for record in self.records() {
            for (&date, &ms) in record.active_ms.range(Some(first)..=Some(today)) {
                if let Some(day) = date {
                    let bucket = &mut days[(today - day) as usize];
                    bucket.active_ms = bucket.active_ms.saturating_add(ms);
                }
            }
        }
        Some(days)
    }

    pub fn totals(&self, today: Option<Day>) -> Totals {
        let mut totals = Totals {
            today_ms: today.map(|_| 0),
            ..Totals::default()
        };
        for record in self.records() {
            totals.sessions += 1;
            totals.turns = totals.turns.saturating_add(record.turns);
            totals.active_ms = totals.active_ms.saturating_add(record.active_ms());
            totals.undated_ms = totals.undated_ms.saturating_add(record.time_ms(None));
            if let (Some(day), Some(ms)) = (today, &mut totals.today_ms) {
                *ms = ms.saturating_add(record.time_ms(Some(day)));
            }
        }
        totals
    }
}
