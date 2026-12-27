//! One sink per desktop book opening. No clocks or files are opened by exports.
mod import;
pub(crate) use import::HistoryPreview;

use super::{EventSink, Summary};
use sinopia_core::{
    BookId,
    controls::{Cause, ReadingEvent},
};
use sinopia_statistics::{
    Cause as Action, Day, Device, Event, FileStore, History, Session, Totals, Update,
};
use std::{
    env,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};
use time::OffsetDateTime;

// Allow a slow page, but never charge an unattended window indefinitely.
const IDLE_MS: u64 = 5 * 60 * 1000;

pub struct Statistics {
    directory: Option<PathBuf>,
    calendar: Box<dyn Fn() -> Option<OffsetDateTime>>,
    opened: Option<Opened>,
}

pub(crate) fn sources(x4: bool, kindle: bool) -> Option<&'static str> {
    match (x4, kindle) {
        (true, true) => Some("With X4 Pro + Kindle"),
        (true, false) => Some("With X4 Pro"),
        (false, true) => Some("With Kindle"),
        _ => None,
    }
}

pub(crate) fn week_label(combined: bool, compact: bool) -> &'static str {
    match (combined, compact) {
        (true, true) => "Desktop 7d",
        (true, false) => "Last 7 days (Desktop)",
        _ => "Last 7 days",
    }
}

struct Opened {
    imported: Totals,
    sources: Option<&'static str>,
    history: History,
    session: Session,
    writer: Option<Writer>,
    failed: bool,
    previous: Option<(OffsetDateTime, u64)>,
}

// Serialize id allocation and replacement across multiple desktop processes.
// A second window can still read and count in memory.
struct Writer {
    store: FileStore,
    _lock: File,
}

impl Writer {
    fn load(root: &Path, book: BookId) -> io::Result<(Self, History)> {
        let dir = root.join(book.to_string());
        fs::create_dir_all(&dir)?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("writer.lock"))?;
        lock.try_lock()?;
        let store = FileStore::new(root);
        let (history, skipped) = store.load(book)?;
        if skipped > 0 {
            eprintln!("sinopia: skipped {skipped} damaged or unsupported reading records");
        }
        Ok((Self { store, _lock: lock }, history))
    }
}

fn day(now: OffsetDateTime) -> Day {
    now.date().to_julian_day() - OffsetDateTime::UNIX_EPOCH.date().to_julian_day()
}

impl Statistics {
    pub fn local() -> Self {
        let directory = match env::var_os("SINOPIA_STATISTICS_DIR") {
            Some(path) => (!path.is_empty()).then(|| PathBuf::from(path)),
            None => super::state_dirs().map(|(current, _)| current.join("statistics")),
        };
        Self::new(directory)
    }

    pub(crate) fn new(directory: Option<PathBuf>) -> Self {
        Self {
            directory,
            calendar: Box::new(|| OffsetDateTime::now_local().ok()),
            opened: None,
        }
    }

    pub(crate) fn directory(&self) -> Option<PathBuf> {
        self.directory.clone()
    }

    /// Read saved history without acquiring a session writer.
    pub(crate) fn overview(&self) -> io::Result<Option<sinopia_statistics::OverviewScan>> {
        self.directory
            .as_deref()
            .map(|root| sinopia_statistics::OverviewScan::open(root, (self.calendar)().map(day)))
            .transpose()
    }

    fn start(&self, open: Event, now: Option<OffsetDateTime>) -> Opened {
        let loaded = self.directory.as_ref().and_then(|path| {
            Writer::load(path, open.book)
                .and_then(|(writer, history)| {
                    let id = history
                        .next_id()
                        .ok_or_else(|| io::Error::other("session ids exhausted"))?;
                    Ok((Some(writer), history, id))
                })
                .map_err(|e| {
                    eprintln!("sinopia: reading statistics unavailable, using memory: {e}");
                })
                .ok()
        });
        let (writer, history, id) = loaded.unwrap_or_else(|| (None, History::new(open.book), 1));
        let mut imported = Totals::default();
        let mut sources_label = None;
        if let Some(directory) = &self.directory {
            let store = FileStore::new(directory);
            let mut include = |device| match store.load_device(open.book, device) {
                Ok(Some(saved)) => {
                    imported.include_undated(&saved);
                    true
                }
                Ok(None) => false,
                Err(e) => {
                    eprintln!("sinopia: cannot read {device:?} history: {e}");
                    false
                }
            };
            sources_label = sources(include(Device::X4Pro), include(Device::Kindle));
        }
        Opened {
            imported,
            sources: sources_label,
            session: Session::start(id, open, IDLE_MS).expect("open event"),
            writer,
            history,
            failed: false,
            previous: now.map(|date| (date, open.elapsed_ms)),
        }
    }
}

impl Opened {
    fn checkpoint(&mut self) {
        let record = self.session.record();
        // Opening a menu before the first clock tick can hide the page for
        // the entire opening. Wait for a visible millisecond or a real turn.
        if record.turns() == 0 && record.active_ms() == 0 {
            return;
        }
        self.history.insert(record);
        if let Some(writer) = &self.writer {
            match writer.store.save(record) {
                Ok(_) => self.failed = false,
                Err(e) => {
                    if !self.failed {
                        eprintln!("sinopia: could not save reading statistics: {e}");
                    }
                    self.failed = true;
                }
            }
        }
    }

    // The window waits for input. Split an interval crossing local midnight
    // without scheduling wakeups or using wall time to extend the interval.
    fn split_midnight(&mut self, event: Event, now: OffsetDateTime) {
        let Some((before, elapsed)) = self.previous else {
            return;
        };
        if before.date() >= now.date() || event.elapsed_ms < elapsed {
            return;
        }
        let gap = event.elapsed_ms - elapsed;
        if ((now - before).whole_milliseconds() - i128::from(gap)).abs() > 1000 {
            return; // Clock correction. Relabel only subsequent time.
        }
        // Even a multi-day idle gap can only earn time across the first
        // midnight because the idle budget is shorter than a day.
        let since_midnight = before.time() - time::Time::MIDNIGHT;
        let until_midnight = (time::Duration::DAY - since_midnight).whole_milliseconds() as u64;
        if until_midnight <= gap && until_midnight < IDLE_MS {
            self.session.apply(Event {
                cause: Action::Clock,
                elapsed_ms: elapsed + until_midnight,
                day: Some(day(before) + 1),
                position: self.session.record().position(),
                ..event
            });
        }
    }
}

impl EventSink for Statistics {
    fn summary(&self) -> Option<Summary> {
        let opened = self.opened.as_ref()?;
        let aggregate = opened.history.aggregate((self.calendar)().map(day));
        let mut totals = aggregate.totals();
        totals.include_undated(&opened.imported);
        let summary = Summary::new(totals, opened.writer.is_some() && !opened.failed);
        Some(
            summary
                .with_sources(opened.sources)
                .with_week(aggregate.last_seven_days())
                .with_session(opened.session.record()),
        )
    }

    fn receive(&mut self, reading: ReadingEvent) {
        let now = (self.calendar)();
        let event = Event::from_reading_event(reading, now.map(day));
        if reading.cause == Cause::Open {
            if self.opened.is_none() {
                self.opened = Some(self.start(event, now));
            }
            return;
        }
        let Some(opened) = &mut self.opened else {
            return;
        };
        if opened.session.record().closed() || event.book != opened.session.record().book() {
            return;
        }
        if let Some(now) = now {
            opened.split_midnight(event, now);
        }
        let update = opened.session.apply(event);
        if update == Update::Ignored {
            return;
        }
        opened.previous = now.map(|date| (date, event.elapsed_ms));
        if update == Update::Flush || matches!(reading.cause, Cause::Turn | Cause::Hidden) {
            opened.checkpoint();
        }
        if opened.session.record().closed() {
            opened.writer = None;
        }
    }
}

#[cfg(test)]
mod tests;
