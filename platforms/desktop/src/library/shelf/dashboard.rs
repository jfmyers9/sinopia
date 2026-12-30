//! Native desktop statistics. The fixed-panel path keeps its list and input
//! contract. Hit regions belong to the last painted chart at the host scale.
use super::{Canvas, Face, Rect, canvas::mix};
use sinopia_core::controls::{Change, Command};
use sinopia_statistics::{DailyTime, PeriodStats, Totals, duration};
use std::cell::Cell;
use time::OffsetDateTime;

pub(crate) enum Scope {
    Library {
        books: u64,
        skipped: u64,
    },
    Book {
        active: bool,
        saved: bool,
        elapsed: u64,
        turns: u64,
    },
}

pub(crate) enum Content<'a> {
    History(Report<'a>),
    Status(&'a str, bool),
}

pub(crate) struct Report<'a> {
    pub totals: &'a Totals,
    pub week: Option<[DailyTime; 7]>,
    pub sources: Option<&'static str>,
    pub scope: Scope,
}

#[derive(Clone, Copy)]
struct Layout {
    scale: f32,
    back: Rect,
    plot: Rect,
    tabs: Option<[Rect; 2]>,
    dated: bool,
}

pub(crate) enum Action {
    Back,
    Pick,
    Book,
    Session,
    Miss,
}

#[derive(Default)]
pub(crate) struct Dashboard {
    layout: Cell<Option<Layout>>,
    selected: usize, // Today is zero in the history aggregate.
}

impl Dashboard {
    pub fn visible(&self) -> bool {
        self.layout.get().is_some()
    }

    pub fn navigate(&mut self, command: Command) -> Change {
        if !self.layout.get().is_some_and(|l| l.dated) {
            return Change::None;
        }
        match command {
            Command::Left if self.selected < 6 => self.selected += 1,
            Command::Right if self.selected > 0 => self.selected -= 1,
            _ => return Change::None,
        }
        Change::Redraw
    }

    pub fn tap(&mut self, x: u16, y: u16) -> Action {
        let Some(layout) = self.layout.get() else {
            return Action::Back;
        };
        let (x, y) = (
            (x as f32 / layout.scale) as i32,
            (y as f32 / layout.scale) as i32,
        );
        if layout.back.contains(x, y) {
            return Action::Back;
        }
        if let Some([book, session]) = layout.tabs {
            if book.contains(x, y) {
                return Action::Book;
            }
            if session.contains(x, y) {
                return Action::Session;
            }
        }
        if layout.dated && layout.plot.contains(x, y) {
            self.selected = 6 - ((x - layout.plot.0) * 7 / layout.plot.2) as usize;
            return Action::Pick;
        }
        Action::Miss
    }

    pub fn paint(
        &self,
        content: Content<'_>,
        pixels: &mut [u32],
        width: usize,
        scale: f32,
        paper: u32,
        ink: u32,
    ) {
        self.layout.set(None);
        if width == 0
            || (width as f32) < scale * 620.
            || ((pixels.len() / width) as f32) < scale * 480.
        {
            return;
        }
        let c = &mut Canvas::new(pixels, width, scale, paper, ink);
        let margin = (c.w / 24).clamp(22, 56);
        let left = margin.max((c.w - 1240) / 2);
        let right = c.w - left;
        let split = right - ((right - left) * 31 / 100).clamp(212, 360);
        let side = split + margin / 2;
        let span = right - side;
        let main = split - left - margin / 2;
        let top = ((c.h - 800) / 2).max(0) + 24;
        let bottom = c.h - top;
        let back = Rect(right - 152, top, 152, 36);
        c.text(
            Rect(left, top, right - left - 160, 40),
            "Reading statistics",
            32,
            Face::Serif,
            c.ink,
            false,
        );
        c.rect(back, 7, c.fill);
        let report = match content {
            Content::History(report) => report,
            Content::Status(text, scanning) => {
                c.text(
                    back,
                    if scanning {
                        "Cancel"
                    } else {
                        "Back to library"
                    },
                    14,
                    Face::Strong,
                    c.accent,
                    true,
                );
                c.rect(Rect(left, top + 80, right - left, 1), 0, c.line);
                c.text(
                    Rect(left, c.h / 2 - 24, right - left, 48),
                    text,
                    22,
                    Face::Serif,
                    c.ink,
                    true,
                );
                self.layout.set(Some(Layout {
                    scale,
                    back,
                    plot: Rect(0, 0, 0, 0),
                    tabs: None,
                    dated: false,
                }));
                return;
            }
        };
        let (title, return_to) = match report.scope {
            Scope::Library { .. } => ("All books", "Back to library"),
            Scope::Book { .. } => ("This book", "Back to reading"),
        };
        c.text(back, return_to, 14, Face::Strong, c.accent, true);
        let mut subtitle = match report.scope {
            Scope::Library { skipped, .. } if skipped > 0 => {
                format!("{title}   ·   {skipped} unreadable records skipped")
            }
            Scope::Library { .. } => "All books   ·   All library folders".into(),
            Scope::Book { saved: false, .. } => "This book   ·   Not saved to disk".into(),
            _ => title.to_owned(),
        };
        if let Some(source) = report.sources {
            subtitle.push_str("   ·   ");
            subtitle.push_str(source);
        }
        c.label(
            Rect(left, top + 44, right - left, 23),
            &subtitle,
            14,
            c.muted,
        );
        c.rect(Rect(left, top + 80, right - left, 1), 0, c.line);
        let y = top + 102;
        c.rect(Rect(split, y, 1, bottom - y), 0, c.line);
        let tabs = Self::sidebar(c, &report, side, span, y, bottom);
        let plot = Rect(left, y + 94, main, bottom - y - 184);
        self.layout.set(Some(Layout {
            scale,
            back,
            plot,
            tabs,
            dated: report.week.is_some(),
        }));
        self.chart(c, &report, plot);
    }

    fn sidebar(
        c: &mut Canvas,
        report: &Report<'_>,
        side: i32,
        span: i32,
        y: i32,
        bottom: i32,
    ) -> Option<[Rect; 2]> {
        let session = matches!(report.scope, Scope::Book { active: true, .. });
        let t = report.totals;
        let mut tabs = None;
        let mut rows = Vec::with_capacity(6);
        if let Scope::Book {
            active,
            elapsed,
            turns,
            ..
        } = report.scope
        {
            let r = [
                Rect(side, y, span / 2, 32),
                Rect(side + span / 2, y, span - span / 2, 32),
            ];
            tabs = Some(r);
            for (rect, name, on) in [(r[0], "Book", !active), (r[1], "Session", active)] {
                c.rect(rect, 5, if on { c.accent } else { c.fill });
                c.text(
                    rect,
                    name,
                    14,
                    Face::Strong,
                    if on { c.paper } else { c.ink },
                    true,
                );
            }
            if active {
                rows.push(("Active time", duration(elapsed)));
                rows.push(("Page turns", turns.to_string()));
                rows.push(("Book average", average(t.average_session_ms())));
            }
        } else if let Scope::Library { books, .. } = report.scope {
            c.text(
                Rect(side, y, span, 32),
                "All time",
                25,
                Face::Serif,
                c.ink,
                false,
            );
            rows.push(("Books", books.to_string()));
        }
        if !session {
            rows.push(("Active time", duration(t.active_ms)));
            rows.push(("Sessions", t.sessions.to_string()));
            rows.push(("Page turns", t.turns.to_string()));
            rows.push(("Avg. session", average(t.average_session_ms())));
            rows.push(("Undated", duration(t.undated_ms)));
        }
        let step = ((bottom - y - 45) / rows.len() as i32).min(90);
        for (i, (name, value)) in rows.into_iter().enumerate() {
            let cy = y + 45 + i as i32 * step;
            c.rect(Rect(side, cy, span, 1), 0, c.line);
            if step >= 62 {
                c.label(Rect(side, cy + 5, span, 20), name, 14, c.muted);
                c.text(
                    Rect(side, cy + 26, span, 31),
                    &value,
                    25,
                    Face::Serif,
                    c.ink,
                    false,
                );
            } else {
                c.label(Rect(side, cy, span / 2, step), name, 13, c.muted);
                c.text(
                    Rect(side + span / 2, cy, span / 2, step),
                    &value,
                    15,
                    Face::Strong,
                    c.ink,
                    true,
                );
            }
        }
        tabs
    }

    fn chart(&self, c: &mut Canvas, report: &Report<'_>, plot: Rect) {
        let Rect(left, top, main, height) = plot;
        let y = top - 94;
        let bottom = top + height + 90;
        let Some(days) = report.week else {
            c.label(
                Rect(left, y + 10, main, 32),
                "Local date unavailable",
                18,
                c.muted,
            );
            return;
        };
        let stats = PeriodStats::week(&days);
        let name = if report.sources.is_some() {
            "Last 7 days on desktop"
        } else {
            "Last 7 days"
        };
        c.label(Rect(left, y, main, 24), name, 16, c.muted);
        c.text(
            Rect(left, y + 27, main, 48),
            &duration(stats.active_ms),
            40,
            Face::Serif,
            c.ink,
            false,
        );
        let base = plot.1 + plot.3 - 30;
        let max_height = base - plot.1 - 28;
        for i in 0..=3 {
            c.rect(Rect(left, base - max_height * i / 3, main, 1), 0, c.line);
        }
        for (i, d) in days.iter().enumerate() {
            let w = main / 7;
            let cx = left + main * (13 - 2 * i as i32) / 14;
            let bw = (w * 5 / 9).min(62);
            let h = stats.bar(d.active_ms, max_height as usize) as i32;
            let on = i == self.selected;
            let shade = if on {
                c.accent
            } else {
                mix(c.paper, c.accent, 0.52)
            };
            let h = if d.active_ms == 0 { 2 } else { h.max(4) };
            c.rect(Rect(cx - bw / 2, base - h, bw, h), 3, shade);
            let value = PeriodStats::bar_label(d.active_ms);
            c.text(
                Rect(cx - w / 2, base - h - 24, w, 20),
                &value,
                13,
                Face::Body,
                c.muted,
                true,
            );
            let day = date(d).map_or_else(|| "—".into(), |d| format!("{:.3}", d.weekday()));
            c.text(
                Rect(cx - w / 2, base + 4, w, 23),
                &day,
                14,
                Face::Strong,
                if on { c.accent } else { c.ink },
                true,
            );
            if on {
                c.rect(Rect(cx - 15, base + 27, 30, 2), 0, c.accent);
            }
        }
        let d = &days[self.selected];
        let stamp = date(d).map_or_else(
            || "Day".into(),
            |dt| format!("{} {} {}", dt.weekday(), dt.day(), dt.month()),
        );
        let label = format!("{stamp}   ·   {}", duration(d.active_ms));
        c.text(
            Rect(left, bottom - 78, main, 31),
            &label,
            19,
            Face::Serif,
            c.ink,
            false,
        );
        c.rect(Rect(left, bottom - 39, main, 1), 0, c.line);
        let details = format!(
            "{} of 7 days read    ·    Best streak  {}",
            stats.days_read,
            stats.streak_label()
        );
        c.label(Rect(left, bottom - 31, main, 28), &details, 14, c.muted);
    }
}

fn average(value: Option<u64>) -> String {
    value.map_or_else(|| "—".into(), duration)
}
fn date(d: &DailyTime) -> Option<time::Date> {
    OffsetDateTime::UNIX_EPOCH
        .date()
        .checked_add(time::Duration::days(d.day.into()))
}
