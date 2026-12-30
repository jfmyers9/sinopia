//! Read-only per-book overlay. The only focused action returns to the page.
use crate::{
    DEFAULT_FONT,
    library::dashboard::{Content, Dashboard, Report, Scope},
};
use sinopia_core::{
    Frame, TextError,
    controls::{Change, Command, draw_list},
};
use sinopia_statistics::{DailyTime, Record, Totals};
use time::OffsetDateTime;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Book,
    Session,
}

pub struct Summary {
    page: Page,
    pub(super) dashboard: Dashboard,
    session_ms: u64,
    session_turns: u64,
    totals: Totals,
    saved: bool,
    sources: Option<&'static str>,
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

// The panel has a fixed text width. Keep seconds in the native title,
// and shorten extreme hour totals so even dated rows retain their units.
fn compact_duration(ms: u64) -> String {
    let hours = ms / 3_600_000;
    match hours {
        0 => duration(ms),
        1..=999 => format!("{hours}h {:02}m", ms / 60_000 % 60),
        1000..=99_999 => format!("{hours}h"),
        _ => {
            let mut scaled = hours as f64 / 1000.0;
            let mut suffix = "k";
            for next in ["M", "B", "T"] {
                // Promote before rounding to four integer digits.
                if scaled < 999.95 {
                    break;
                }
                scaled /= 1000.0;
                suffix = next;
            }
            format!("{scaled:.1}{suffix} h")
        }
    }
}

// The bundled face fits 20 digits on a row, 10 alongside the label.
fn count(rows: &mut Vec<String>, compact: bool, label: &str, value: u64) {
    if compact && value >= 10_000_000_000 {
        rows.push(label.into());
        rows.push(value.to_string());
    } else {
        rows.push(format!("{label}   {value}"));
    }
}

impl Summary {
    pub fn new(totals: Totals, saved: bool) -> Self {
        Self {
            page: Page::Book,
            dashboard: Dashboard::default(),
            session_ms: 0,
            session_turns: 0,
            totals,
            saved,
            sources: None,
            week: None,
        }
    }

    pub(super) fn with_sources(mut self, sources: Option<&'static str>) -> Self {
        self.sources = sources;
        self
    }

    pub fn with_week(mut self, week: Option<[DailyTime; 7]>) -> Self {
        self.week = week;
        self
    }

    // Hidden already settled the current interval. Keep only the two
    // displayed counters, never another timer or a copy of the record.
    pub fn with_session(mut self, record: &Record) -> Self {
        self.session_ms = record.active_ms();
        self.session_turns = record.turns();
        self
    }

    pub fn paint(&self, pixels: &mut [u32], width: usize, scale: f32, paper: u32, ink: u32) {
        self.dashboard.paint(
            Content::History(Report {
                totals: &self.totals,
                week: self.week,
                sources: self.sources,
                scope: Scope::Book {
                    active: self.page == Page::Session,
                    saved: self.saved,
                    elapsed: self.session_ms,
                    turns: self.session_turns,
                },
            }),
            pixels,
            width,
            scale,
            paper,
            ink,
        );
    }

    pub fn navigate(&mut self, command: Command) -> Change {
        if matches!(command, Command::Left | Command::Right) {
            return self.dashboard.navigate(command);
        }
        self.page = match (self.page, command) {
            (Page::Book, Command::Down) => Page::Session,
            (Page::Session, Command::Up) => Page::Book,
            _ => return Change::None,
        };
        Change::Redraw
    }

    fn rows(&self, compact: bool) -> Vec<String> {
        let mut rows = Vec::new();
        match self.page {
            Page::Book => self.book_rows(&mut rows, compact),
            Page::Session => {
                let elapsed = if compact { compact_duration } else { duration };
                rows.push(format!("Active time   {}", elapsed(self.session_ms)));
                count(&mut rows, compact, "Page turns", self.session_turns);
                if compact {
                    rows.push("Average for this book".into());
                    rows.push(self.totals.average_session_ms().map_or_else(
                        || "No sessions yet".into(),
                        |ms| format!("{} per session", elapsed(ms)),
                    ));
                }
            }
        }
        if !compact {
            let average = self
                .totals
                .average_session_ms()
                .map_or_else(|| "Unavailable".into(), duration);
            rows.push(format!("Book average per session   {average}"));
        }
        if !self.saved {
            rows.push("Not saved to disk".into());
        }
        rows
    }

    fn book_rows(&self, rows: &mut Vec<String>, compact: bool) {
        if let Some(sources) = self.sources {
            rows.push(sources.into());
        }
        let totals = &self.totals;
        let elapsed = if compact { compact_duration } else { duration };
        if compact && self.week.is_some() && totals.sessions < 100 && totals.turns < 10_000 {
            rows.push(format!(
                "Sessions {}   Turns {}",
                totals.sessions, totals.turns
            ));
        } else {
            count(rows, compact, "Sessions", totals.sessions);
            count(rows, compact, "Page turns", totals.turns);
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
            let total = sinopia_statistics::PeriodStats::week(week).active_ms;
            let label = super::statistics::week_label(self.sources.is_some(), compact);
            rows.push(format!("{label}   {}", elapsed(total)));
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
                let value = elapsed(entry.active_ms);
                let gap = if compact && value.len() > 7 {
                    " "
                } else {
                    "   "
                };
                rows.push(format!("{label}{gap}{value}"));
            }
        }
    }

    fn heading(&self) -> &'static str {
        match self.page {
            Page::Book => "Book     ↓ This session",
            Page::Session => "This session     ↑ Book",
        }
    }

    // Keep the book title prefix and full totals for native window tools.
    pub fn title(&self) -> String {
        let (scope, hint) = match self.page {
            Page::Book => ("", "↓ This session"),
            Page::Session => ("This session  •  ", "↑ Book"),
        };
        format!(
            "Reading statistics  •  {scope}{}  •  {hint}  •  Esc to return",
            self.rows(false).join("  •  ")
        )
    }

    pub fn draw(&self, frame: &mut Frame) -> Result<(), TextError> {
        let labels = self.rows(true);
        let mut rows = labels.iter().map(String::as_str).collect::<Vec<_>>();
        rows.push("Back to reading");
        draw_list(frame, DEFAULT_FONT, self.heading(), &rows, rows.len() - 1)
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
                "Book average per session   20m 41s",
                "Not saved to disk"
            ]
        );
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(300), "< 1s");
    }

    #[test]
    fn session_distinguishes_an_uncounted_opening_from_zero_active_time() {
        let mut summary = Summary::new(Totals::default(), false);
        assert_eq!(summary.navigate(Command::Down), Change::Redraw);
        assert_eq!(
            summary.rows(true),
            [
                "Active time   0s",
                "Page turns   0",
                "Average for this book",
                "No sessions yet",
                "Not saved to disk",
            ]
        );
        assert!(
            summary
                .title()
                .contains("Book average per session   Unavailable")
        );
        summary.totals.sessions = 1;
        assert!(summary.rows(true).iter().any(|s| s == "0s per session"));
    }

    #[test]
    fn large_numbers_fit_both_statistics_pages() {
        use sinopia_core::PixelFormat;
        let day = (time::Date::from_calendar_date(2026, time::Month::May, 20).unwrap()
            - OffsetDateTime::UNIX_EPOCH.date())
        .whole_days() as i32;
        for (sessions, turns, ms) in [
            (1, 9_999_999_999, 999 * 3_600_000),
            (1, 9_999_999_999, 999_900_000 * 3_600_000),
            (10_000_000_000, 10_000_000_000, 999_999_999 * 3_600_000),
            (u64::MAX, u64::MAX, u64::MAX),
        ] {
            let mut summary = Summary::new(
                Totals {
                    sessions,
                    turns,
                    active_ms: ms,
                    undated_ms: ms,
                    today_ms: Some(ms),
                },
                false,
            )
            .with_week(Some(std::array::from_fn(|i| DailyTime {
                day: day - i as i32,
                active_ms: ms,
            })));
            summary.session_ms = ms;
            summary.session_turns = turns;
            for page in [Page::Book, Page::Session] {
                summary.page = page;
                let rows = summary.rows(true);
                assert!(rows.iter().any(|row| row.ends_with(&turns.to_string())));
                assert!(summary.title().contains(&duration(ms)));
                assert!(summary.title().contains("Not saved to disk"));
                assert!(rows.len() <= 15);
                for (w, h, format, budget) in [
                    (480, 800, PixelFormat::Mono1, 48_000),
                    (800, 480, PixelFormat::Mono1, 48_000),
                    (480, 800, PixelFormat::Gray8, 384_000),
                ] {
                    let mut frame = Frame::with_format(w, h, format, budget).unwrap();
                    summary.draw(&mut frame).unwrap();
                    // draw_list clips rows at six units right of centre.
                    let n = rows.len() + 1;
                    let unit = 24.min(frame.height() / (2 * n + 5));
                    let top = (frame.height() - (2 * n + 4) * unit) / 2;
                    let right = frame.width() / 2 + 6 * unit;
                    for (i, row) in rows.iter().enumerate() {
                        let start = top + (3 + 2 * i) * unit;
                        for y in start..start + 2 * unit {
                            assert_eq!(
                                frame.gray_at(right - 1, y),
                                255,
                                "clipped {row} on {w}x{h}"
                            );
                        }
                    }
                }
            }
        }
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
        for (sessions, turns, saved, sources) in [
            (99, 9999, true, None),
            (132, 12491, false, None),
            (
                132,
                12491,
                false,
                crate::progress::statistics::sources(true, true),
            ),
        ] {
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
            .with_sources(sources)
            .with_week(Some(week));
            let labels = summary.rows(true);
            assert!(labels.iter().any(|line| line.contains("Today  15 May")));
            assert!(labels.iter().any(|line| line.contains("09 May")));
            assert!(labels.len() <= 13 + usize::from(sources.is_some()));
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
                        summary.heading(),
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
