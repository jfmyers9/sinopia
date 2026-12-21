//! One browser opening. Borrow a Reader only long enough to copy its book
//! identity and position. Replacing a layout never owns or restarts the timer.
use crate::Reader;
use sinopia_core::controls::{Cause, ReadingEvent};
use sinopia_statistics::{Accumulator, Cause as Action, Day, Event, History, Record, Session};
use std::time::Duration;
use wasm_bindgen::prelude::*;

const IDLE_MS: u64 = 5 * 60 * 1000;
const LIMIT: usize = 64;

#[wasm_bindgen]
pub struct ReadingStatistics {
    prior: History,
    session: Session,
    damaged: bool,
}

fn reading(reader: &Reader, cause: Cause, ms: f64, day: Option<Day>) -> Event {
    Event::from_reading_event(
        ReadingEvent {
            book: reader.book.book_id(),
            position: reader.book.position(),
            elapsed: Duration::from_millis(ms as u64),
            cause,
        },
        day,
    )
}

impl ReadingStatistics {
    // One slot per opening, regardless of the number of checkpoints. Never
    // evict an older session for an empty opening or a visit to the summary.
    fn records(&self) -> impl Iterator<Item = &Record> {
        let current = self.session.record();
        let include = current.turns() > 0 || current.active_ms() > 0;
        let count = self.prior.records().count() + usize::from(include);
        self.prior
            .records()
            .chain(include.then_some(current))
            .skip(count.saturating_sub(LIMIT))
    }
}

#[wasm_bindgen]
impl ReadingStatistics {
    #[wasm_bindgen(constructor)]
    pub fn new(reader: &Reader, stored: &str, day: Option<Day>) -> Result<Self, JsError> {
        let open = reading(reader, Cause::Open, 0.0, day);
        let mut prior = History::new(open.book);
        let mut damaged = false;
        if stored.len() > Self::max_length() {
            return Err(JsError::new("Reading history exceeds its size limit"));
        }
        for (index, line) in stored.split_inclusive('\n').enumerate() {
            if index >= LIMIT {
                return Err(JsError::new("Too many reading records"));
            }
            // The v1 key is repeated inside the checksummed record. Validate
            // both fields against the current book before accepting the data.
            let decoded = line
                .split_ascii_whitespace()
                .nth(2)
                .and_then(|id| id.parse().ok())
                .and_then(|id| Record::decode(open.book, id, line.as_bytes()));
            if let Some(record) = decoded {
                prior.insert(&record);
            } else {
                damaged = true;
            }
        }
        let id = prior
            .next_id()
            .ok_or_else(|| JsError::new("Reading session ids exhausted"))?;
        Ok(Self {
            prior,
            session: Session::start(id, open, IDLE_MS).expect("opening event"),
            damaged,
        })
    }

    pub fn max_length() -> usize {
        LIMIT * Record::MAX_BYTES
    }

    #[wasm_bindgen(getter)]
    pub fn damaged(&self) -> bool {
        self.damaged
    }

    pub fn navigate(&mut self, reader: &Reader, cause: &str, ms: f64, day: Option<Day>) {
        let action = match cause {
            "Turn" if reader.effects.events[0] == Some(Cause::Turn) => Cause::Turn,
            "Jump" => Cause::Jump,
            "Reflow" => Cause::Reflow,
            _ => return,
        };
        self.session.apply(reading(reader, action, ms, day));
    }

    pub fn lifecycle(&mut self, cause: &str, ms: f64, day: Option<Day>) {
        let cause = match cause {
            "Hidden" => Action::Hidden,
            "Shown" => Action::Shown,
            "Clock" => Action::Clock,
            "Close" => Action::Close,
            _ => return,
        };
        let record = self.session.record();
        self.session.apply(Event {
            book: record.book(),
            position: record.position(),
            elapsed_ms: ms as u64,
            day,
            cause,
        });
    }

    /// An atomic replacement for this book, never a delta to append.
    pub fn checkpoint(&self) -> Result<Option<String>, JsError> {
        let current = self.session.record();
        if current.turns() == 0 && current.active_ms() == 0 {
            return Ok(None);
        }
        let mut data = String::new();
        for record in self.records() {
            data.push_str(
                &record
                    .encode()
                    .ok_or_else(|| JsError::new("Reading session too long"))?,
            );
        }
        Ok(Some(data))
    }

    /// Sessions, turns, active ms, undated ms, then seven daily ms values
    /// newest first when the browser has a calendar.
    pub fn summary(&self, today: Option<Day>) -> Vec<f64> {
        let mut aggregate = Accumulator::new(self.session.record().book(), today);
        for record in self.records() {
            aggregate.push(record);
        }
        let totals = aggregate.totals();
        let mut values = vec![
            totals.sessions as f64,
            totals.turns as f64,
            totals.active_ms as f64,
            totals.undated_ms as f64,
        ];
        if let Some(days) = aggregate.last_seven_days() {
            values.extend(days.map(|d| d.active_ms as f64));
        }
        values
    }
}
