//! One layout drives painting and hit testing on both fluid and panel windows.
use super::{Panel, Tools};
use sinopia_core::{Frame, controls::labels::draw};
use sinopia_fonts::{SANS, SERIF};

pub(super) struct Layout {
    pub unit: usize,
    pub rows: usize,
    pub footer: usize,
}

impl Layout {
    pub fn new(frame: &Frame, scale: u16) -> Self {
        let unit = (usize::from(scale) * 16 / 100)
            .min(frame.width() / 20)
            .min(frame.height() / 15)
            .max(1);
        Self {
            unit,
            rows: ((frame.height() / unit).saturating_sub(10) / 5).max(1),
            footer: frame.height().saturating_sub(3 * unit),
        }
    }

    pub fn row(&self, y: usize) -> Option<usize> {
        let row = y.checked_sub(7 * self.unit)? / (5 * self.unit);
        (row < self.rows && y < self.footer).then_some(row)
    }
}

pub(super) fn fill(frame: &mut Frame, inset: usize, y: usize, h: usize, value: u8) {
    for line in y..(y + h).min(frame.height()) {
        for x in inset..frame.width().saturating_sub(inset) {
            frame.set_gray(x, line, value);
        }
    }
}

fn label(frame: &mut Frame, text: &str, x: usize, y: usize, size: usize, edge: usize) {
    draw(frame, SANS, text, x, y, size, edge);
}

impl Tools {
    pub fn draw(&self, frame: &mut Frame, scale: u16) {
        if let Some(draft) = &self.note {
            return draft.draw(frame, scale, self.message);
        }
        let Some(panel) = self.panel else { return };
        let Layout {
            unit: u,
            rows,
            footer,
        } = Layout::new(frame, scale);
        let edge = frame.width().saturating_sub(u);
        let n = self.count();
        let index = self.index();
        let first = index / rows * rows;
        frame.clear();
        let heading = match panel {
            Panel::Find => "Find in Book",
            Panel::Marks => "Saved Passages",
            Panel::Remove => "Remove passage?",
        };
        draw(
            frame,
            SERIF,
            heading,
            u,
            u,
            2 * u,
            edge.saturating_sub(4 * u),
        );
        label(
            frame,
            if panel == Panel::Remove { "" } else { "Close" },
            edge.saturating_sub(3 * u),
            u + u / 2,
            u,
            edge,
        );
        if self.editing() {
            let find = &self.find;
            fill(frame, u, 3 * u, 2 * u, 233);
            let query = if find.field.query().is_empty() {
                "Type a word or phrase…".to_owned()
            } else if find.replace {
                format!("{}   ·   Type to replace", find.field.query())
            } else {
                find.field
                    .field()
                    .trim_start_matches("Search   ")
                    .to_owned()
            };
            label(frame, &query, u + u / 2, 3 * u + u / 3, 4 * u / 3, edge);
            let status = if let Some(error) = &find.error {
                error.to_string()
            } else if find.running {
                format!("Searching…    {n} matches")
            } else if find.scan.as_ref().is_some_and(|s| s.truncated()) {
                format!("First {n} matches   ·   Refine your search")
            } else if n == 0 && find.scan.is_some() {
                "No matches".to_owned()
            } else if n == 0 {
                String::new()
            } else {
                format!("Match {} of {n}", index + 1)
            };
            label(frame, &status, u, 5 * u + u / 2, u, edge);
        } else {
            let text = if panel == Panel::Remove {
                String::from("This removes the saved mark from this book.")
            } else if let Some(error) = self.marks.error() {
                String::from(error)
            } else if n == 0 {
                String::from("No bookmarks or highlights yet.")
            } else {
                format!("{} of {n}   ·   Bookmarks & highlights", index + 1)
            };
            if panel == Panel::Marks && n > 0 {
                let status = format!(
                    "{} / {n}   ·   {} / 32 for exchange",
                    index + 1,
                    self.marks.shared_count()
                );
                label(frame, &status, u, 4 * u, u, edge.saturating_sub(u * 5));
                #[cfg(target_os = "macos")]
                label(frame, "Export…", edge.saturating_sub(4 * u), 4 * u, u, edge);
            } else {
                label(frame, &text, u, 4 * u, 5 * u / 4, edge);
            }
            if n == 0 {
                label(frame, "Press B to bookmark your place.", u, 7 * u, u, edge);
                label(
                    frame,
                    "Select text and press H to highlight.",
                    u,
                    9 * u,
                    u,
                    edge,
                );
            }
        }
        for i in first..(first + rows).min(n) {
            if panel == Panel::Remove && i != index {
                continue;
            }
            let top = if panel == Panel::Remove {
                7 * u
            } else {
                7 * u + (i - first) * 5 * u
            };
            let (kind, start, excerpt) = if self.editing() {
                let hit = &self.find.hits()[i];
                ("Match", hit.start, hit.excerpt.as_str())
            } else {
                let mark = &self.marks.entries()[i].mark;
                (
                    if mark.end.is_some() {
                        "Highlight"
                    } else {
                        "Bookmark"
                    },
                    mark.start,
                    mark.excerpt.as_str(),
                )
            };
            let mut title = format!("{kind} {}", i + 1);
            if let Some(chapter) = start.chapter {
                title.push_str(&format!("   ·   Chapter {}", u64::from(chapter) + 1));
            }
            if !self.editing() {
                let row = &self.marks.entries()[i];
                let scope = if row.shared { "Exchange" } else { "Local" };
                title.push_str(&format!("   ·   {}   ·   {scope}", row.color.label()));
            }
            if i == index {
                fill(frame, u / 2, top, 5 * u, 224);
                for y in top..(top + 5 * u).min(frame.height()) {
                    for x in u / 2..(u / 2 + (u / 6).max(1)).min(frame.width()) {
                        frame.set_gray(x, y, 0);
                    }
                }
            } else {
                fill(frame, u, top, 1, 200);
            }
            label(frame, &title, u, top + u / 3, u, edge);
            let size = 4 * u / 3;
            let len = draw(frame, SERIF, excerpt, u, top + 3 * u / 2, size, edge);
            draw(
                frame,
                SERIF,
                if !self.editing() && !self.marks.entries()[i].note.is_empty() {
                    &self.marks.entries()[i].note
                } else {
                    excerpt[len..].trim_start()
                },
                u,
                top + 3 * u,
                size,
                edge,
            );
        }
        fill(frame, u, footer, 1, 160);
        if let Some(message) = self.message {
            label(frame, message, u, footer + u, u, edge);
        } else {
            if panel == Panel::Marks && n > 0 {
                let third = frame.width() / 3;
                for (i, text) in ["Open", "N   Edit note", "Remove…"].iter().enumerate() {
                    label(
                        frame,
                        text,
                        i * third + u / 2,
                        footer + u,
                        u,
                        (i + 1) * third,
                    );
                }
                return;
            }
            let (left, right) = match panel {
                Panel::Find => ("↑ ↓   Choose match", "Enter   Open"),
                Panel::Marks => ("Esc   Return", ""),
                Panel::Remove => ("Esc   Cancel", "Enter   Remove"),
            };
            let mid = frame.width() / 2;
            label(frame, left, u, footer + u, u, mid);
            label(
                frame,
                right,
                edge.saturating_sub(8 * u),
                footer + u,
                u,
                edge,
            );
        }
    }
}
