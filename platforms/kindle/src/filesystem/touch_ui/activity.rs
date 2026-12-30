//! Touch-only controls. The statistics cursor is independent of Library.
use super::{CONTINUE, Canvas, NEXT, PREV, Rect};
use alloc::{format, string::ToString};
use sinopia_core::Input;
use sinopia_device::{
    activity::{
        self, BookWindow,
        calendar::{self, Period, WEEKDAYS},
        duration,
    },
    overview::OverviewScan,
};
use sinopia_storage::library::views::Origin;
use std::path::Path;

const BEFORE: Rect = Rect(60, 321, 160, 92);
const AFTER: Rect = Rect(980, 321, 160, 92);
fn tab(i: usize) -> Rect {
    Rect(60 + 270 * i, 192, 270, 90)
}
fn cell(monthly: bool, i: usize) -> Rect {
    if monthly {
        Rect(61 + i % 7 * 154, 666 + i / 7 * 91, 148, 86)
    } else {
        Rect(61 + i * 154, 666, 148, 492)
    }
}
fn row(i: usize) -> Rect {
    Rect(60, 407 + i * 135, 1080, 130)
}

pub(super) enum Activity {
    Calendar {
        monthly: bool,
        date: Option<u32>,
        offset: usize,
        period: Option<Period>,
        selected: Option<usize>,
    },
    Books(Option<BookWindow<5>>),
    Totals {
        scan: Option<OverviewScan>,
        done: bool,
    },
}

impl Activity {
    pub fn open(root: &Path) -> Self {
        Self::period(root, calendar::today(), false, 0)
    }
    fn period(root: &Path, date: Option<u32>, monthly: bool, offset: usize) -> Self {
        let period = date.and_then(|d| Period::load(root, d, monthly, offset).ok().flatten());
        let selected = period
            .as_ref()
            .and_then(|p| p.today.or_else(|| p.days.iter().rposition(|d| d.read())));
        Self::Calendar {
            monthly,
            date,
            offset,
            period,
            selected,
        }
    }
    fn advance(&mut self) {
        if let Self::Totals { scan, done } = self
            && !*done
            && let Some(s) = scan
        {
            match s.advance(32) {
                Ok(complete) => *done = complete,
                Err(_) => *scan = None,
            }
        }
    }
    pub fn turn(&mut self, root: &Path, forward: bool) -> bool {
        match self {
            Self::Books(Some(w)) => w
                .turn(
                    root,
                    if forward {
                        Input::Next
                    } else {
                        Input::Previous
                    },
                )
                .unwrap_or(false),
            Self::Calendar {
                monthly,
                date: Some(d),
                offset,
                ..
            } => {
                let next = if forward {
                    let Some(next) = offset.checked_sub(1) else {
                        return false;
                    };
                    next
                } else if Period::can_go_back(*d, *monthly, *offset) {
                    *offset + 1
                } else {
                    return false;
                };
                *self = Self::period(root, Some(*d), *monthly, next);
                true
            }
            _ => false,
        }
    }
    pub fn tap(&mut self, root: &Path, origin: &Origin<5>, x: usize, y: usize) -> bool {
        let hit = |r: Rect| r.contains(x, y);
        if let Some(i) = (0..4).find(|i| hit(tab(*i))) {
            *self = match i {
                0 | 1 => Self::period(root, calendar::today(), i == 1, 0),
                2 => Self::Books(
                    origin
                        .open(None, None)
                        .and_then(|s| BookWindow::new(root, s))
                        .ok(),
                ),
                _ => Self::Totals {
                    scan: OverviewScan::open(root).ok(),
                    done: false,
                },
            };
            self.advance();
            return true;
        }
        match self {
            Self::Calendar { .. } if hit(BEFORE) || hit(AFTER) => self.turn(root, hit(AFTER)),
            Self::Calendar {
                monthly,
                period: Some(p),
                selected,
                ..
            } => {
                let Some(index) = (0..p.days.len()).find(|i| hit(cell(*monthly, *i + p.weekday)))
                else {
                    return false;
                };
                if p.today.is_some_and(|t| index > t) {
                    return false;
                }
                *selected = Some(index);
                true
            }
            Self::Books(_) if hit(PREV) || hit(NEXT) => self.turn(root, hit(NEXT)),
            Self::Books(Some(w)) => (0..w.rows.len())
                .find(|i| hit(row(*i)))
                .is_some_and(|i| w.shelf.focus_row(i)),
            Self::Totals {
                scan: Some(_),
                done: false,
            } if hit(CONTINUE) => {
                self.advance();
                true
            }
            _ => false,
        }
    }

    pub fn draw(&self, c: &mut Canvas) {
        let active = match self {
            Self::Calendar { monthly, .. } => usize::from(*monthly),
            Self::Books(_) => 2,
            Self::Totals { .. } => 3,
        };
        for (i, label) in ["Week", "Month", "Books", "All time"]
            .into_iter()
            .enumerate()
        {
            c.button(tab(i), label, i == active)
        }
        match self {
            Self::Calendar {
                monthly,
                date,
                offset,
                period,
                selected,
            } => {
                if date.is_some_and(|d| Period::can_go_back(d, *monthly, *offset)) {
                    c.button(BEFORE, "←", false);
                }
                if *offset > 0 {
                    c.button(AFTER, "→", false);
                }
                if let Some(p) = period {
                    Self::calendar(c, p, *monthly, *selected);
                } else {
                    c.label(
                        40,
                        if date.is_none() {
                            "Date unavailable"
                        } else {
                            "Cannot read this period"
                        },
                        230..970,
                        367,
                        true,
                    );
                }
            }
            Self::Books(Some(w)) => Self::books(c, w),
            Self::Books(None) => c.label(40, "Library unavailable", 60..1140, 600, true),
            Self::Totals { scan, done } => Self::totals(c, scan.as_ref(), *done),
        }
    }

    fn totals(c: &mut Canvas, scan: Option<&OverviewScan>, complete: bool) {
        let Some(scan) = scan else {
            c.label(40, "Cannot read saved activity.", 60..1140, 510, false);
            return;
        };
        let o = scan.overview();
        let t = &o.totals;
        c.label(
            32,
            if complete {
                "SAVED ON THIS DEVICE"
            } else {
                "PARTIAL TOTALS"
            },
            60..1140,
            363,
            false,
        );
        c.title(110, &activity::duration(t.active_ms), 60..1140, 506, false);
        c.label(36, "Active reading time", 60..1140, 625, false);
        c.fill(Rect(60, 708, 1080, 3), 0);
        for (i, (name, value)) in [
            ("Books", o.books.to_string()),
            ("Page turns", t.turns.to_string()),
            ("Sessions", t.sessions.to_string()),
            (
                "Average session",
                t.average_session_ms()
                    .map_or_else(|| "—".into(), activity::duration),
            ),
        ]
        .iter()
        .enumerate()
        {
            let x = 60 + i % 2 * 552;
            let y = 800 + i / 2 * 182;
            c.label(34, name, x..x + 506, y, false);
            c.title(60, value, x..x + 506, y + 70, false);
        }
        if !complete {
            c.button(CONTINUE, "Load more activity", false);
        }
        if scan.skipped() != 0 {
            c.label(
                34,
                &format!("Skipped {} unreadable records", scan.skipped()),
                60..1140,
                1320,
                false,
            );
        }
    }

    fn calendar(c: &mut Canvas, p: &Period, monthly: bool, selected: Option<usize>) {
        c.title(57, &p.title, 226..974, 365, true);
        let stats = p.summary();
        for (i, (name, value)) in [
            ("Reading time", duration(stats.active_ms)),
            ("Days read", stats.days_read.to_string()),
            ("Best streak", stats.streak_label()),
        ]
        .into_iter()
        .enumerate()
        {
            let x = 60 + i * 360;
            c.title(57, &value, x..x + 360, 493, true);
            c.label(32, name, x..x + 360, 551, true);
            if i > 0 {
                c.fill(Rect(x, 455, 2, 116), 110);
            }
        }
        c.fill(Rect(60, 602, 1080, 3), 0);
        for (i, name) in WEEKDAYS.iter().enumerate() {
            let Rect(x, _, w, _) = cell(monthly, i);
            c.label(32, name, x..x + w, 634, true);
        }
        for (i, day) in p.days.iter().enumerate() {
            let r = cell(monthly, i + p.weekday);
            let Rect(x, y, w, h) = r;
            let future = p.today.is_some_and(|t| i > t);
            if future {
                c.fill(r, 239);
            }
            if monthly {
                c.title(42, &(i + 1).to_string(), x..x + w, y + 35, true);
                if day.read() {
                    let len = stats.bar(day.active_ms, 110).max(10);
                    c.fill(Rect(x + (w - len) / 2, y + 66, len, 8), 0);
                }
            } else if day.read() {
                let len = stats.bar(day.active_ms, 360).max(6);
                c.fill(Rect(x + 30, y + h - len - 18, w - 60, len), 0);
                let label = day.bar_label();
                c.label(30, &label, x..x + w, y + h - len - 55, true);
            }
            if selected == Some(i) && !monthly {
                c.outline(r, 5);
            } else if selected == Some(i) {
                c.invert(r);
            } else if p.today == Some(i) {
                c.outline(r, 3);
            } else {
                c.fill(Rect(x, y + h - 2, w, 2), 155);
            }
        }
        c.fill(Rect(60, 1228, 1080, 3), 0);
        if let Some(i) = selected {
            let d = p.days[i];
            let title = if monthly {
                format!("{} {} UTC", i + 1, p.title)
            } else {
                format!("{} UTC", WEEKDAYS[i])
            };
            c.title(48, &title, 60..550, 1299, false);
            c.label(
                37,
                &format!(
                    "{}   ·   {} {}",
                    duration(d.active_ms),
                    d.turns,
                    if d.turns == 1 { "turn" } else { "turns" }
                ),
                555..1140,
                1299,
                true,
            );
        } else {
            c.label(38, "Tap a day to see its details", 60..1140, 1299, true);
        }
        let avg = stats
            .average_reading_day_ms()
            .map_or_else(|| "—".into(), duration);
        c.label(
            33,
            &format!("{} page turns    ·    {} per reading day", stats.turns, avg),
            60..1140,
            1385,
            true,
        );
    }

    fn books(c: &mut Canvas, w: &BookWindow<5>) {
        if w.rows.is_empty() {
            c.label(40, "No books in the library", 60..1140, 608, true);
            return;
        }
        c.label(32, "Book", 80..643, 356, false);
        c.label(32, "Time", 670..934, 356, true);
        c.label(32, "Turns", 940..1120, 356, true);
        for (i, (book, data)) in w.shelf.books().iter().zip(&w.rows).enumerate() {
            let r = row(i);
            let y = r.1;
            c.fill(Rect(60, y, 1080, 2), 120);
            c.title(45, &book.title, 80..650, y + 44, false);
            c.label(32, &book.author, 80..650, y + 95, false);
            c.label(34, &data.time, 670..934, y + 65, true);
            c.label(34, &data.turns, 940..1120, y + 65, true);
            if w.shelf.focus() == i {
                c.invert(r);
            }
        }
        let data = &w.rows[w.shelf.focus()];
        c.fill(Rect(60, 1105, 1080, 3), 0);
        c.label(33, "Sessions", 60..600, 1164, true);
        c.label(33, "Average session", 600..1140, 1164, true);
        c.title(55, &data.sessions, 60..600, 1232, true);
        c.title(55, &data.average, 600..1140, 1232, true);
        if w.shelf.page_number() > 1 {
            c.button(PREV, "←  Previous", false);
        }
        if w.shelf.has_next_page() {
            c.button(NEXT, "Next  →", false);
        }
        c.label(
            36,
            &format!("Page {}", w.shelf.page_number()),
            350..850,
            1356,
            true,
        );
    }
}
