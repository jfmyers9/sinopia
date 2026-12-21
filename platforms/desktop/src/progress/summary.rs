//! Read-only per-book overlay. The only focused action returns to the page.
use crate::DEFAULT_FONT;
use sinopia_core::{Frame, TextError, controls::draw_list};
use sinopia_statistics::{DailyTime, Totals};
use time::OffsetDateTime;

pub struct Summary {
    totals: Totals,
    saved: bool,
    week: Option<[DailyTime; 7]>,
}

fn duration(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0 if ms > 0 => "< 1s".into(),
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!(
            "{}h {:02}m {:02}s",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        ),
    }
}

impl Summary {
    pub fn new(totals: Totals, saved: bool) -> Self {
        Self {
            totals,
            saved,
            week: None,
        }
    }

    pub fn with_week(mut self, week: Option<[DailyTime; 7]>) -> Self {
        self.week = week;
        self
    }

    fn rows(&self, compact: bool) -> Vec<String> {
        let totals = &self.totals;
        // The shared list has a fixed text width. Keep seconds in the window
        // title, and use at most two units per duration on the panel.
        let elapsed = |ms| {
            if compact && ms >= 3_600_000 {
                format!("{}h {:02}m", ms / 3_600_000, ms / 60_000 % 60)
            } else {
                duration(ms)
            }
        };
        let mut rows = Vec::new();
        if compact && self.week.is_some() && totals.sessions < 100 && totals.turns < 10_000 {
            rows.push(format!(
                "Sessions {}   Turns {}",
                totals.sessions, totals.turns
            ));
        } else {
            rows.push(format!("Sessions   {}", totals.sessions));
            rows.push(format!("Page turns   {}", totals.turns));
        }
        rows.push(format!("Active time   {}", elapsed(totals.active_ms)));
        if !compact || self.week.is_none() {
            let today = totals
                .today_ms
                .map_or_else(|| "Unavailable".into(), elapsed);
            rows.push(format!("Today   {today}"));
        }
        rows.push(format!("Undated   {}", elapsed(totals.undated_ms)));
        if let Some(week) = &self.week {
            let total = week
                .iter()
                .fold(0u64, |sum, d| sum.saturating_add(d.active_ms));
            rows.push(format!("Last 7 days   {}", elapsed(total)));
            let epoch = OffsetDateTime::UNIX_EPOCH.date();
            for (index, entry) in week.iter().enumerate() {
                let Some(date) = epoch.checked_add(time::Duration::days(entry.day.into())) else {
                    continue;
                };
                let label = if !compact {
                    date.to_string()
                } else if index == 0 {
                    format!("Today  {:02} {:.3}", date.day(), date.month())
                } else {
                    format!(
                        "{:.3}    {:02} {:.3}",
                        date.weekday(),
                        date.day(),
                        date.month()
                    )
                };
                rows.push(format!("{label}   {}", elapsed(entry.active_ms)));
            }
        }
        if !self.saved {
            rows.push("Not saved to disk".into());
        }
        rows
    }

    // Also expose the values to desktop tools that read native window titles.
    pub fn title(&self) -> String {
        format!(
            "Reading statistics  •  {}  •  Esc to return",
            self.rows(false).join("  •  ")
        )
    }

    pub fn draw(&self, frame: &mut Frame) -> Result<(), TextError> {
        let labels = self.rows(true);
        let mut rows = labels.iter().map(String::as_str).collect::<Vec<_>>();
        rows.push("Back to reading");
        draw_list(
            frame,
            DEFAULT_FONT,
            "Reading statistics",
            &rows,
            rows.len() - 1,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_distinguish_zero_undated_and_unknown_time() {
        let summary = Summary::new(
            Totals {
                sessions: 3,
                turns: 17,
                active_ms: 3_723_000,
                today_ms: None,
                undated_ms: 121_000,
            },
            false,
        );
        assert_eq!(
            summary.rows(false),
            [
                "Sessions   3",
                "Page turns   17",
                "Active time   1h 02m 03s",
                "Today   Unavailable",
                "Undated   2m 01s",
                "Not saved to disk"
            ]
        );
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(300), "< 1s");
    }

    #[test]
    fn weekly_rows_fit_both_mono1_panels_including_the_unsaved_warning() {
        use sinopia_core::PixelFormat;
        // Include Wednesday in May and double-digit hours to exercise wide labels.
        let today = time::Date::from_calendar_date(2026, time::Month::May, 15).unwrap();
        let day = (today - OffsetDateTime::UNIX_EPOCH.date()).whole_days() as i32;
        let week = std::array::from_fn(|i| DailyTime {
            day: day - i as i32,
            active_ms: 50_635_000,
        });
        for (sessions, turns, saved) in [(99, 9999, true), (132, 12491, false)] {
            let summary = Summary::new(
                Totals {
                    sessions,
                    turns,
                    active_ms: 455_615_000,
                    today_ms: Some(week[0].active_ms),
                    undated_ms: 4_332_000,
                },
                saved,
            )
            .with_week(Some(week));
            let labels = summary.rows(true);
            assert!(labels.iter().any(|line| line.contains("Today  15 May")));
            assert!(labels.iter().any(|line| line.contains("09 May")));
            assert!(labels.len() <= 13);
            let mut rows: Vec<_> = labels.iter().map(String::as_str).collect();
            rows.push("Back to reading");
            for (width, height) in [(480, 800), (800, 480)] {
                let mut frame =
                    Frame::with_format(width, height, PixelFormat::Mono1, 48000).unwrap();
                summary.draw(&mut frame).unwrap();
                let complete = frame.pixels().to_vec();
                // A clipped final glyph would leave identical pixels when removed.
                for i in 0..rows.len() {
                    let original = rows[i];
                    rows[i] = &original[..original.len() - 1];
                    draw_list(
                        &mut frame,
                        DEFAULT_FONT,
                        "Reading statistics",
                        &rows,
                        rows.len() - 1,
                    )
                    .unwrap();
                    assert!(
                        frame.pixels() != complete,
                        "clipped on {width}x{height}: {original}"
                    );
                    rows[i] = original;
                }
            }
        }
    }
}
