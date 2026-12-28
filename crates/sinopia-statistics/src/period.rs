//! A single pass over consecutive calendar days, including empty days.
//! The caller chooses the calendar boundary. Undated time never enters a period.
use crate::DailyTime;
use alloc::{format, string::String};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PeriodStats {
    pub active_ms: u64,
    pub turns: u64,
    pub days_read: u64,
    pub best_streak: u64,
    pub peak_ms: u64,
}

impl PeriodStats {
    /// Supply daily (active milliseconds, acknowledged turns) pairs in date
    /// order. Either direction gives the same longest run within this period.
    pub fn from_days(days: impl IntoIterator<Item = (u64, u64)>) -> Self {
        let mut stats = Self::default();
        let mut run = 0u64;
        for (ms, turns) in days {
            stats.active_ms = stats.active_ms.saturating_add(ms);
            stats.turns = stats.turns.saturating_add(turns);
            stats.peak_ms = stats.peak_ms.max(ms);
            if ms != 0 || turns != 0 {
                stats.days_read = stats.days_read.saturating_add(1);
                run = run.saturating_add(1);
                stats.best_streak = stats.best_streak.max(run);
            } else {
                run = 0;
            }
        }
        stats
    }

    /// Desktop history dates time only. Never apportion lifetime turns by day.
    pub fn week(days: &[DailyTime; 7]) -> Self {
        Self::from_days(days.iter().map(|d| (d.active_ms, 0)))
    }

    pub fn average_reading_day_ms(self) -> Option<u64> {
        self.active_ms.checked_div(self.days_read)
    }

    /// Scale a time bar without overflowing, even for saturated histories.
    pub fn bar(self, ms: u64, pixels: usize) -> usize {
        (u128::from(ms.min(self.peak_ms)) * pixels as u128 / u128::from(self.peak_ms.max(1)))
            as usize
    }

    /// Bars have room for a single unit. Keep sub-minute activity visible.
    pub fn bar_label(ms: u64) -> String {
        if ms < 60_000 {
            duration(ms)
        } else {
            format!("{}m", ms / 60_000)
        }
    }

    pub fn streak_label(self) -> String {
        match self.best_streak {
            1 => "1 day".into(),
            n => format!("{n} days"),
        }
    }
}

pub fn duration(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0 if ms > 0 => "<1s".into(),
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_days_include_turns_and_gaps_break_streaks() {
        let p =
            PeriodStats::from_days([(0, 1), (1000, 0), (0, 0), (2000, 2), (3000, 0), (4000, 1)]);
        assert_eq!(
            (p.active_ms, p.turns, p.days_read, p.best_streak),
            (10000, 4, 5, 3)
        );
        assert_eq!(p.average_reading_day_ms(), Some(2000));
        assert_eq!(p.bar(2000, 101), 50);
        assert_eq!(PeriodStats::bar_label(999), "<1s");
        assert_eq!(PeriodStats::bar_label(59_999), "59s");
        assert_eq!(PeriodStats::bar_label(60_000), "1m");
        assert_eq!(PeriodStats::default().average_reading_day_ms(), None);
        assert_eq!(PeriodStats::default().bar(0, 100), 0);
    }

    #[test]
    fn dated_totals_saturate_and_bars_stay_in_bounds() {
        let p = PeriodStats::from_days([(u64::MAX, u64::MAX); 31]);
        assert_eq!(
            (p.active_ms, p.turns, p.best_streak),
            (u64::MAX, u64::MAX, 31)
        );
        assert_eq!(p.bar(u64::MAX, usize::MAX), usize::MAX);
        let week = core::array::from_fn(|i| DailyTime {
            day: 12 - i as i32,
            active_ms: if i == 3 { 0 } else { 1000 },
        });
        assert_eq!(PeriodStats::week(&week).best_streak, 3);
        assert_eq!(PeriodStats::week(&week).active_ms, 6000);
    }
}
