use crate::{BookId, DailyTime, Day, Record, Totals};

#[derive(Clone, Copy, Default)]
struct Counts {
    sessions: u64,
    turns: u64,
    active_ms: u64,
    undated_ms: u64,
    days: [u64; 7],
}

struct Latest {
    id: u64,
    revision: u64,
    closed: bool,
}

/// Fixed-space per-book fold over cumulative checkpoints in increasing session
/// id order. Feed one record at a time and pause between calls to [Self::push].
/// Reading the results does not seal the most recent session.
///
/// Replaying the same ordered stream is safe. Newer revisions of the latest
/// open session replace its entire contribution. For a correction to an older
/// session, or a change of today's date, rebuild from the authoritative
/// checkpoints in id order. [crate::History::aggregate] does this for stored
/// records, including ones inserted out of order.
pub struct Accumulator {
    book: BookId,
    today: Option<Day>,
    latest: Option<Latest>,
    before_latest: Counts,
    current: Counts,
}

impl Accumulator {
    pub fn new(book: BookId, today: Option<Day>) -> Self {
        Self {
            book,
            today,
            latest: None,
            before_latest: Counts::default(),
            current: Counts::default(),
        }
    }

    /// Returns false for another book, a lower id, a stale or duplicate
    /// revision, or any update to a closed session. Accepted records cost one
    /// pass over their date buckets. No records are cloned or retained.
    pub fn push(&mut self, record: &Record) -> bool {
        if record.book != self.book {
            return false;
        }
        if let Some(last) = &self.latest {
            if record.id < last.id {
                return false;
            }
            if record.id == last.id {
                if !record.can_replace(last.revision, last.closed) {
                    return false;
                }
                // Subtracting the old contribution would lose information
                // if the preceding addition had saturated.
                self.current = self.before_latest;
            } else {
                self.before_latest = self.current;
            }
        }
        self.latest = Some(Latest {
            id: record.id,
            revision: record.revision,
            closed: record.closed,
        });

        let counts = &mut self.current;
        counts.sessions = counts.sessions.saturating_add(1);
        counts.turns = counts.turns.saturating_add(record.turns);
        for (&day, &ms) in &record.active_ms {
            counts.active_ms = counts.active_ms.saturating_add(ms);
            let Some(day) = day else {
                counts.undated_ms = counts.undated_ms.saturating_add(ms);
                continue;
            };
            if let Some(age @ 0..=6) = self.today.and_then(|today| today.checked_sub(day)) {
                let slot = &mut counts.days[age as usize];
                *slot = slot.saturating_add(ms);
            }
        }
        true
    }

    pub fn totals(&self) -> Totals {
        Totals {
            sessions: self.current.sessions,
            turns: self.current.turns,
            active_ms: self.current.active_ms,
            undated_ms: self.current.undated_ms,
            today_ms: self.today.map(|_| self.current.days[0]),
        }
    }

    /// Newest first, zero-filled. None if today's date is unknown or the
    /// preceding six days cannot all be represented by [Day].
    pub fn last_seven_days(&self) -> Option<[DailyTime; 7]> {
        let today = self.today?;
        today.checked_sub(6)?;
        Some(core::array::from_fn(|i| DailyTime {
            day: today - i as Day,
            active_ms: self.current.days[i],
        }))
    }
}
