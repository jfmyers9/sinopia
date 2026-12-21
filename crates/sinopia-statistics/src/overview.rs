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
    /// immaterial. Use one reference date for the scan. When no seven-day
    /// series is available, only the supplied today value can be dated.
    /// Undated activity never contributes to a calendar day.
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
        if let Some(week) = &mut self.week {
            if let Some(days) = days {
                for day in days {
                    if let Some(slot) = week.iter_mut().find(|d| d.day == day.day) {
                        slot.active_ms = slot.active_ms.saturating_add(day.active_ms);
                    }
                }
            } else {
                week[0].active_ms = week[0]
                    .active_ms
                    .saturating_add(totals.today_ms.unwrap_or(0));
            }
            sum.today_ms = Some(week[0].active_ms);
        } else if let Some(today) = &mut sum.today_ms {
            // A valid date near Day::MIN may have no representable week.
            *today = today.saturating_add(totals.today_ms.unwrap_or(0));
        }
    }

    pub fn last_seven_days(&self) -> Option<[DailyTime; 7]> {
        self.week
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combines_distinct_books_and_averages_sessions_not_book_means() {
        let mut overview = Overview::new(Some(1));
        assert_eq!(overview.totals.average_session_ms(), None);
        overview.push(&Totals::default(), None);
        assert_eq!(overview.books, 0);
        let mut days = overview.last_seven_days().unwrap();
        days[0].active_ms = 5_000;
        days[6].active_ms = 2_000;
        overview.push(
            &Totals {
                sessions: 2,
                turns: 3,
                active_ms: 9_000,
                undated_ms: 2_000,
                today_ms: Some(5_000),
            },
            Some(days),
        );
        days[0].active_ms = 1_000;
        days[6].active_ms = 0;
        days.reverse();
        overview.push(
            &Totals {
                sessions: 1,
                turns: 0,
                active_ms: 1_000,
                undated_ms: 0,
                today_ms: Some(1_000),
            },
            Some(days),
        );
        assert_eq!(overview.books, 2);
        assert_eq!(
            overview.totals,
            Totals {
                sessions: 3,
                turns: 3,
                active_ms: 10_000,
                undated_ms: 2_000,
                today_ms: Some(6_000)
            }
        );
        assert_eq!(overview.totals.average_session_ms(), Some(3333));
        assert_eq!(
            overview.last_seven_days().unwrap().map(|d| d.active_ms),
            [6000, 0, 0, 0, 0, 0, 2000]
        );
    }

    #[test]
    fn date_boundaries_and_counter_saturation_are_explicit() {
        let totals = Totals {
            sessions: u64::MAX,
            turns: u64::MAX,
            active_ms: u64::MAX,
            today_ms: Some(u64::MAX),
            ..Totals::default()
        };
        for date in [None, Some(Day::MIN), Some(Day::MAX)] {
            let mut sum = Overview::new(date);
            for _ in 0..2 {
                sum.push(&totals, None);
            }
            assert_eq!(sum.books, 2);
            assert_eq!(sum.totals.sessions, u64::MAX);
            assert_eq!(sum.totals.turns, u64::MAX);
            assert_eq!(sum.totals.active_ms, u64::MAX);
            assert_eq!(sum.totals.today_ms, date.map(|_| u64::MAX));
            assert_eq!(
                sum.last_seven_days().map(|w| w[0].active_ms),
                date.filter(|d| *d == Day::MAX).map(|_| u64::MAX)
            );
        }
    }
}
