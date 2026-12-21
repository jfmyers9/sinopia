use sinopia_core::controls::{Cause, ReadingEvent};
use sinopia_statistics::{Event, Session, Totals};
use std::path::Path;

pub(super) struct Tracker(Option<Session>);

impl Tracker {
    pub(super) fn new(_root: Option<&Path>) -> Self {
        Self(None)
    }
    pub(super) fn event(&mut self, reading: ReadingEvent) {
        let event = Event::from_reading_event(reading, None);
        if reading.cause == Cause::Open {
            self.0 = Session::start(1, event, 300_000);
        } else if let Some(session) = &mut self.0 {
            session.apply(event);
        }
    }
    pub(super) fn totals(&self) -> Totals {
        let Some(s) = &self.0 else {
            return Totals::default();
        };
        Totals {
            sessions: 1,
            turns: s.record().turns(),
            active_ms: s.record().active_ms(),
            undated_ms: s.record().active_ms(),
            today_ms: None,
        }
    }
    pub(super) fn saved(&self) -> bool {
        false
    }
}
