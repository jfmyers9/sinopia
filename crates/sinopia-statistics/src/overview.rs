//! Constant-space aggregate of distinct book histories on one host.
use crate::{DailyTime, Day, Totals};

impl Totals {
    /// Average active milliseconds per counted session, rounded down.
    pub fn average_session_ms(&self) -> Option<u64> {
        self.active_ms.checked_div(self.sessions)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Overview {
    pub books: u64,
    pub totals: Totals,
    week: Option<[DailyTime; 7]>,
}

impl Overview {
    pub fn new(today: Option<Day>) -> Self {
        let week = today.filter(|d| d.checked_sub(6).is_some()).map(|day| {
            core::array::from_fn(|i| DailyTime {
                day: day - i as i32,
                active_ms: 0,
            })
        });
        Self {
            books: 0,
            totals: Totals {
                today_ms: today.map(|_| 0),
                ..Totals::default()
            },
            week,
        }
    }

    /// Supply a completed summary once per distinct book. Input order is
    /// immaterial. Undated activity never contributes to a calendar day.
    pub fn push(&mut self, totals: &Totals, days: Option<[DailyTime; 7]>) {
        if totals.sessions == 0 {
            return;
        }
        self.books = self.books.saturating_add(1);
        let sum = &mut self.totals;
        sum.sessions = sum.sessions.saturating_add(totals.sessions);
        sum.turns = sum.turns.saturating_add(totals.turns);
        sum.active_ms = sum.active_ms.saturating_add(totals.active_ms);
        sum.undated_ms = sum.undated_ms.saturating_add(totals.undated_ms);
        if let (Some(week), Some(days)) = (&mut self.week, days) {
            for day in days {
                if let Some(slot) = week.iter_mut().find(|d| d.day == day.day) {
                    slot.active_ms = slot.active_ms.saturating_add(day.active_ms);
                }
            }
            sum.today_ms = Some(week[0].active_ms);
        }
    }

    pub fn last_seven_days(&self) -> Option<[DailyTime; 7]> {
        self.week
    }
}
