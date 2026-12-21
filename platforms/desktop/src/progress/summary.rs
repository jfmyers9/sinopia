//! Read-only per-book overlay. The only focused action returns to the page.
use crate::DEFAULT_FONT;
use sinopia_core::{Frame, TextError, controls::draw_list};
use sinopia_statistics::Totals;

pub struct Summary {
    rows: Vec<String>,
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
        let today = totals
            .today_ms
            .map_or_else(|| "Unavailable".into(), duration);
        let mut rows = vec![
            format!("Sessions   {}", totals.sessions),
            format!("Page turns   {}", totals.turns),
            format!("Active time   {}", duration(totals.active_ms)),
            format!("Today   {today}"),
            format!("Undated   {}", duration(totals.undated_ms)),
        ];
        if !saved {
            rows.push("Not saved to disk".into());
        }
        rows.push("Back to reading".into());
        Self { rows }
    }

    // Also expose the values to desktop tools that read native window titles.
    pub fn title(&self) -> String {
        format!(
            "Reading statistics  •  {}  •  Esc to return",
            self.rows[..self.rows.len() - 1].join("  •  ")
        )
    }

    pub fn draw(&self, frame: &mut Frame) -> Result<(), TextError> {
        let rows = self.rows.iter().map(String::as_str).collect::<Vec<_>>();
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
            summary.rows,
            [
                "Sessions   3",
                "Page turns   17",
                "Active time   1h 02m 03s",
                "Today   Unavailable",
                "Undated   2m 01s",
                "Not saved to disk",
                "Back to reading"
            ]
        );
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(300), "< 1s");
    }
}
