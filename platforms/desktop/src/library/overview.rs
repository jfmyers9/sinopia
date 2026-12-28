//! Read-only summary of all saved desktop history. The folder, its filters
//! and the currently selected book never constrain this scan.
use super::dashboard::{Content, Dashboard, Report, Scope};
use crate::{
    DEFAULT_FONT,
    progress::statistics::{sources, week_label},
};
use sinopia_core::{Frame, controls::draw_list};
use sinopia_statistics::{Device, Overview, OverviewScan};
use std::io;
use time::OffsetDateTime;

const BATCH: usize = 16;
const HEADING: &str = "All books · Saved history";

pub(super) struct AllBooks {
    scan: Option<Box<OverviewScan>>,
    pub(super) dashboard: Dashboard,
    snapshot: Option<Box<Snapshot>>,
    rows: Vec<String>,
    details: String,
    sources: Option<&'static str>,
}

struct Snapshot {
    totals: sinopia_statistics::Totals,
    week: Option<[sinopia_statistics::DailyTime; 7]>,
    books: u64,
    skipped: u64,
}

impl AllBooks {
    pub(super) fn paint(&self, pixels: &mut [u32], width: usize, scale: f32, paper: u32, ink: u32) {
        let content = match &self.snapshot {
            Some(data) => Content::History(Report {
                totals: &data.totals,
                week: data.week,
                sources: self.sources,
                scope: Scope::Library {
                    books: data.books,
                    skipped: data.skipped,
                },
            }),
            None => Content::Status(&self.details, self.scan.is_some()),
        };
        self.dashboard
            .paint(content, pixels, width, scale, paper, ink);
    }

    pub(super) fn open(result: io::Result<Option<OverviewScan>>) -> Self {
        match result {
            Ok(Some(scan)) => Self {
                scan: Some(Box::new(scan)),
                ..Self::message("Scanning history…")
            },
            Ok(None) => Self::message("Statistics disabled"),
            Err(error) => Self::failed(error),
        }
    }

    fn message(text: &str) -> Self {
        Self {
            scan: None,
            dashboard: Dashboard::default(),
            snapshot: None,
            rows: vec![text.into()],
            details: text.into(),
            sources: None,
        }
    }

    fn failed(error: io::Error) -> Self {
        eprintln!("sinopia: cannot read saved statistics: {error}");
        Self::message("Cannot read history")
    }

    /// One batch per event-loop iteration. Drop the cursor on completion,
    /// cancellation or error. Redraw once more on the transition to idle.
    pub(super) fn advance(&mut self) -> bool {
        let Some(scan) = &mut self.scan else {
            return false;
        };
        match scan.advance(BATCH) {
            Ok(false) => {
                let books = scan.overview().books;
                self.rows = vec![
                    "Scanning history…".into(),
                    format!("Books   {}", count(books, true)),
                ];
                self.details = format!("Scanning history…  •  Books   {books}");
            }
            Ok(true) => {
                *self = Self::complete(
                    scan.overview(),
                    scan.skipped(),
                    sources(scan.includes(Device::X4Pro), scan.includes(Device::Kindle)),
                )
            }
            Err(error) => *self = Self::failed(error),
        }
        true
    }

    fn complete(overview: &Overview, skipped: u64, sources: Option<&'static str>) -> Self {
        Self {
            scan: None,
            dashboard: Dashboard::default(),
            snapshot: (overview.books > 0).then(|| {
                Box::new(Snapshot {
                    totals: overview.totals.clone(),
                    week: overview.last_seven_days(),
                    books: overview.books,
                    skipped,
                })
            }),
            sources,
            rows: rows(overview, skipped, true, sources.is_some()),
            details: rows(overview, skipped, false, sources.is_some()).join("  •  "),
        }
    }

    pub(super) fn title(&self) -> String {
        format!(
            "All books  •  Saved history from all folders  •  Filters ignored  •  {}{}  •  Esc to {}",
            self.sources
                .map_or_else(String::new, |label| format!("{label}  •  ")),
            self.details,
            if self.scan.is_some() {
                "cancel"
            } else {
                "return"
            }
        )
    }

    fn lines(&self) -> Vec<&str> {
        let mut lines = vec![self.sources.unwrap_or("All folders · No filters")];
        lines.extend(self.rows.iter().map(String::as_str));
        lines.push(if self.scan.is_some() {
            "Cancel"
        } else {
            "Back to library"
        });
        lines
    }

    pub(super) fn back_at(&self, frame: &Frame, x: u16, y: u16) -> bool {
        let count = self.rows.len() + 2; // Scope, data, Cancel/Back.
        sinopia_core::touch::list_row(frame, count, x, y) == Some(count - 1)
    }

    pub(super) fn draw(&self, frame: &mut Frame) {
        frame.clear();
        let lines = self.lines();
        if let Err(error) = draw_list(frame, DEFAULT_FONT, HEADING, &lines, lines.len() - 1) {
            eprintln!("sinopia: cannot draw saved statistics: {error}");
        }
    }
}

// Keep full counts and seconds in the native title. Limit label widths
// on the shared list even if a saved counter has reached u64::MAX.
fn count(n: u64, compact: bool) -> String {
    if compact && n >= 100_000_000 {
        format!("{:.2e}", n as f64)
    } else {
        n.to_string()
    }
}

fn duration(ms: u64, compact: bool) -> String {
    let seconds = ms / 1000;
    let minutes = seconds / 60;
    let hours = minutes / 60;
    match seconds {
        0 if ms != 0 => "< 1s".into(),
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{minutes}m {:02}s", seconds % 60),
        _ if compact && hours >= 1000 => format!("{}h", count(hours, true)),
        _ if compact => format!("{hours}h {:02}m", minutes % 60),
        _ => format!("{hours}h {:02}m {:02}s", minutes % 60, seconds % 60),
    }
}

fn rows(overview: &Overview, skipped: u64, compact: bool, combined: bool) -> Vec<String> {
    let elapsed = |ms| duration(ms, compact);
    let totals = &overview.totals;
    let mut lines = Vec::new();
    if overview.books == 0 {
        lines.push(
            if skipped == 0 {
                "No saved history"
            } else {
                "No readable history"
            }
            .into(),
        );
    } else {
        lines.push(format!("Books   {}", count(overview.books, compact)));
        lines.push(format!("Sessions   {}", count(totals.sessions, compact)));
        lines.push(format!("Page turns   {}", count(totals.turns, compact)));
        lines.push(format!("Active time   {}", elapsed(totals.active_ms)));
        let label = if compact {
            "Avg/session"
        } else {
            "Average per session"
        };
        let average = totals
            .average_session_ms()
            .map_or_else(|| "—".into(), elapsed);
        lines.push(format!("{label}   {average}"));
        lines.push(format!("Undated   {}", elapsed(totals.undated_ms)));
        if let Some(week) = overview.last_seven_days() {
            let sum = sinopia_statistics::PeriodStats::week(&week).active_ms;
            let label = week_label(combined, compact);
            lines.push(format!("{label}   {}", elapsed(sum)));
            let epoch = OffsetDateTime::UNIX_EPOCH.date();
            for (index, day) in week.iter().enumerate() {
                let Some(date) = epoch.checked_add(time::Duration::days(day.day.into())) else {
                    continue;
                };
                let label = if !compact {
                    date.to_string()
                } else if index == 0 {
                    "Today".into()
                } else {
                    format!(
                        "{:.3}  {:02} {:.3}",
                        date.weekday(),
                        date.day(),
                        date.month()
                    )
                };
                lines.push(format!("{label}   {}", elapsed(day.active_ms)));
            }
        } else {
            lines.push("Local date unavailable".into());
        }
    }
    if skipped > 0 {
        let label = if compact {
            "Skipped"
        } else {
            "Skipped records"
        };
        lines.push(format!("{label}   {}", count(skipped, compact)));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::PixelFormat;
    use sinopia_statistics::{DailyTime, Totals};

    #[test]
    fn week_and_large_totals_fit_both_mono1_panels() {
        let today = time::Date::from_calendar_date(2026, time::Month::May, 15).unwrap();
        let day = (today - OffsetDateTime::UNIX_EPOCH.date()).whole_days() as i32;
        for n in [99_999_999, 99_999_999 * 3_600_000, u64::MAX] {
            let mut overview = Overview::new(Some(day));
            let week = std::array::from_fn(|i| DailyTime {
                day: day - i as i32,
                active_ms: n,
            });
            overview.push(
                &Totals {
                    sessions: n,
                    turns: n,
                    active_ms: n,
                    undated_ms: n,
                    today_ms: Some(n),
                },
                Some(week),
            );
            let page = AllBooks::complete(&overview, n, sources(n == u64::MAX, n == u64::MAX));
            assert!(page.title().contains(&format!("Page turns   {n}")));
            assert!(page.title().contains("2026-05-09"));
            assert!(page.title().contains("2026-05-15"));
            for (w, h) in [(480, 800), (800, 480)] {
                let mut frame = Frame::with_format(w, h, PixelFormat::Mono1, 48_000).unwrap();
                page.draw(&mut frame);
                let original = frame.pixels().to_vec();
                let mut lines = page.lines();
                // A clipped final glyph leaves the frame unchanged when removed.
                for i in 0..lines.len() {
                    let full = lines[i];
                    lines[i] = &full[..full.char_indices().next_back().unwrap().0];
                    draw_list(&mut frame, DEFAULT_FONT, HEADING, &lines, lines.len() - 1).unwrap();
                    assert!(frame.pixels() != original, "clipped on {w}x{h}: {full}");
                    lines[i] = full;
                }
                draw_list(
                    &mut frame,
                    DEFAULT_FONT,
                    &HEADING[..HEADING.char_indices().next_back().unwrap().0],
                    &lines,
                    lines.len() - 1,
                )
                .unwrap();
                assert!(frame.pixels() != original, "clipped heading on {w}x{h}");
            }
        }
    }
}
