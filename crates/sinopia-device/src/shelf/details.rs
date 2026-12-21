use crate::history::saved_totals;
use sinopia_core::BookId;
use sinopia_statistics::{Overview, Totals};
use std::path::Path;

/// Snapshot on selection. The shelf caches these rows and adds Back on paint.
pub(super) fn lines(root: &Path, book: BookId) -> Vec<String> {
    match saved_totals(root, book) {
        Ok(Some(totals)) => rows(totals),
        Ok(None) => vec!["No saved totals".into()],
        Err(_) => vec!["Totals unavailable".into()],
    }
}

fn duration(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0 if ms > 0 => "< 1s".into(),
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}

// Long counts and durations get their own line in the fixed-width list.
fn metric(rows: &mut Vec<String>, label: &str, value: String, limit: usize) {
    if value.len() > limit {
        rows.push(label.into());
        rows.push(value);
    } else {
        rows.push(format!("{label}  {value}"));
    }
}

// The two bundled fonts fit 18 digits. Show an explicit approximation
// in millions only when even a dedicated count row would overflow.
fn count(n: u64) -> String {
    if n >= 1_000_000_000_000_000_000 {
        format!("~{}M", n / 1_000_000)
    } else {
        n.to_string()
    }
}

fn activity(rows: &mut Vec<String>, totals: &Totals) {
    metric(rows, "Sessions", count(totals.sessions), 10);
    metric(rows, "Turns", count(totals.turns), 10);
    metric(rows, "Active time", duration(totals.active_ms), 9);
}

fn rows(totals: Totals) -> Vec<String> {
    let mut rows = Vec::with_capacity(4);
    activity(&mut rows, &totals);
    rows
}

pub(super) fn overview(summary: &Overview, skipped: u64) -> Vec<String> {
    let mut rows = Vec::with_capacity(12);
    if summary.books == 0 {
        rows.push("No saved activity".into());
    } else {
        rows.push("Saved activity".into());
        metric(&mut rows, "Books", count(summary.books), 10);
        activity(&mut rows, &summary.totals);
        if let Some(ms) = summary.totals.average_session_ms() {
            metric(&mut rows, "Avg/session", duration(ms), 8);
        }
    }
    if skipped > 0 {
        metric(&mut rows, "Skipped", count(skipped), 10);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{history::Tracker, typography::SANS};
    use sinopia_core::{
        Frame, PixelFormat, ReadingPosition, TextReader, TextStyle,
        controls::{Cause, ReadingEvent, draw_list},
    };
    use std::{env, fs, time::Duration};

    const SERIF: &[u8] =
        include_bytes!("../../../../platforms/desktop/assets/fonts/LiberationSerif-Regular.ttf");

    #[test]
    fn details_read_lifetime_totals_without_creating_or_repairing_files() {
        let root = env::temp_dir().join(format!("sinopia-shelf-details-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let frame = Frame::new(320, 480, 153600).unwrap();
        let reader = TextReader::new("Book", SERIF, &frame, TextStyle::new(24)).unwrap();
        let book = reader.book_id();
        assert_eq!(lines(&root, book), ["No saved totals"]);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);

        let path = root.join("statistics").join(format!("{book}.txt"));
        for _ in 0..2 {
            let mut tracker = Tracker::new(Some(&root));
            for (cause, seconds, byte_offset) in [
                (Cause::Open, 0, 0),
                (Cause::Turn, 10, 2),
                (Cause::Close, 31, 2),
            ] {
                tracker.event(ReadingEvent {
                    book,
                    position: ReadingPosition {
                        chapter: None,
                        byte_offset,
                    },
                    elapsed: Duration::from_secs(seconds),
                    cause,
                });
            }
        }
        assert_eq!(
            lines(&root, book),
            ["Sessions  2", "Turns  2", "Active time  1m 02s"]
        );

        // Staging is uncommitted. A damaged primary can still use the
        // preceding published checkpoint without a write on the shelf.
        let backup = path.with_extension("bak");
        let staged = path.with_extension("new");
        let previous = fs::read(&backup).unwrap();
        let latest = fs::read(&path).unwrap();
        fs::rename(&path, &staged).unwrap();
        fs::write(&path, "broken").unwrap();
        assert_eq!(
            lines(&root, book),
            ["Sessions  2", "Turns  2", "Active time  41s"]
        );
        assert_eq!(fs::read(&path).unwrap(), b"broken");
        assert_eq!(fs::read(&backup).unwrap(), previous);
        assert_eq!(fs::read(&staged).unwrap(), latest);
        fs::write(&backup, "broken").unwrap();
        assert_eq!(lines(&root, book), ["Totals unavailable"]);
        assert_eq!(fs::read(&backup).unwrap(), b"broken");
        fs::remove_file(&path).unwrap();
        fs::remove_file(&backup).unwrap();
        assert_eq!(lines(&root, book), ["No saved totals"]);
        assert_eq!(fs::read(&staged).unwrap(), latest);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn durations_distinguish_subsecond_reading_and_keep_large_totals() {
        for (ms, text) in [
            (0, "0s"),
            (1, "< 1s"),
            (59_999, "59s"),
            (60_000, "1m 00s"),
            (3_599_999, "59m 59s"),
            (3_600_000, "1h 00m"),
        ] {
            let info = rows(Totals {
                active_ms: ms,
                ..Totals::default()
            });
            assert_eq!(info[2], format!("Active time  {text}"));
        }
        let info = rows(Totals {
            sessions: u32::MAX.into(),
            turns: u32::MAX.into(),
            active_ms: u64::MAX,
            ..Totals::default()
        });
        assert_eq!(
            info,
            [
                "Sessions  4294967295",
                "Turns  4294967295",
                "Active time",
                "5124095576030h 25m",
            ]
        );
    }

    #[test]
    fn overview_labels_saved_scope_and_separates_empty_from_damaged() {
        let mut sum = Overview::new(None);
        assert_eq!(overview(&sum, 0), ["No saved activity"]);
        assert_eq!(overview(&sum, 2), ["No saved activity", "Skipped  2"]);
        for turns in [3, 5] {
            sum.push(
                &Totals {
                    sessions: 2,
                    turns,
                    active_ms: 65000,
                    undated_ms: 65000,
                    today_ms: None,
                },
                None,
            );
        }
        assert_eq!(
            overview(&sum, 0),
            [
                "Saved activity",
                "Books  2",
                "Sessions  4",
                "Turns  8",
                "Active time  2m 10s",
                "Avg/session  32s"
            ]
        );
    }

    #[test]
    fn longest_rows_fit_the_shared_list_with_back_on_both_devices() {
        for ms in [9_999 * 3_600_000 + 59 * 60_000, u64::MAX] {
            let info = rows(Totals {
                sessions: u32::MAX.into(),
                turns: u32::MAX.into(),
                active_ms: ms,
                ..Totals::default()
            });
            check_ink(&info);
        }
        let mut sum = Overview::new(None);
        sum.books = u64::MAX;
        sum.totals = Totals {
            sessions: u64::MAX,
            turns: u64::MAX,
            active_ms: u64::MAX,
            ..Totals::default()
        };
        check_ink(&overview(&sum, u64::MAX));
        sum.books = 999_999_999_999_999_999;
        sum.totals.sessions = 1;
        check_ink(&overview(&sum, 1));
    }

    fn check_ink(info: &[String]) {
        let mut labels: Vec<_> = info.iter().map(String::as_str).collect();
        labels.push("Back");
        for (w, h, format) in [
            (480, 800, PixelFormat::Mono1),
            (800, 480, PixelFormat::Mono1),
            (1236, 1648, PixelFormat::Gray8),
            (1264, 1680, PixelFormat::Gray8),
        ] {
            let budget = if format == PixelFormat::Mono1 {
                48_000
            } else {
                usize::from(w) * usize::from(h)
            };
            let mut frame = Frame::with_format(w, h, format, budget).unwrap();
            for font in [SERIF, SANS] {
                draw_list(&mut frame, font, "Book details", &labels, info.len()).unwrap();
                // The list reserves twelve units for a row. Check the
                // rendered ink with a clear gutter before the clip edge.
                let unit = (frame.width().min(frame.height()) / 20)
                    .min(frame.height() / (2 * labels.len() + 5));
                let top = (frame.height() - (2 * labels.len() + 4) * unit) / 2;
                let right = frame.width() / 2 + 6 * unit;
                for (row, label) in info.iter().enumerate() {
                    let y = top + (3 + 2 * row) * unit;
                    let mut band = y..y + 2 * unit;
                    assert!(
                        band.clone()
                            .any(|y| (right - 12 * unit..right).any(|x| frame.gray_at(x, y) == 0))
                    );
                    assert!(
                        band.all(|y| (right - unit / 4..right).all(|x| frame.gray_at(x, y) == 255)),
                        "{label} at {w}x{h}"
                    );
                }
            }
        }
    }
}
