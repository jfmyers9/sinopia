//! Mirror only cached rows and the painted slice of the current detail.
//! Selecting a result previews it. Only Open passage enters a book.
use super::{Command, Entry, Hit, Input, Layout, NamedKey, Panel, Rect, excerpt, location};
use crate::window::accessibility::{Action, Page, label};

impl Layout {
    fn tap(&self, Rect(x, y, w, h): Rect) -> Action {
        let px = |v| (v as f32 * self.scale).round() as u16;
        Action::Tap(px(x + w / 2), px(y + h / 2))
    }
}

impl Panel {
    pub(in crate::library) fn accessible(&self) -> Page {
        let layout = self.layout.borrow();
        let mut page = Page::overlay("notebook", format!("Notebook, {}", self.status()));
        let focused = self.search.focused();
        page.field(
            "Search titles, notes and passages",
            self.search.accessible(),
            Some(Action::Search),
            focused,
        );
        if !self.search.query().is_empty() {
            if focused {
                page.button("Clear search", Action::Key(NamedKey::Clear));
            } else if let Some(&(rect, _)) = layout.hits.iter().find(|(_, h)| *h == Hit::Clear) {
                page.button("Clear search", layout.tap(rect));
            }
        }
        if self.data.skipped > 0
            && let Some(&(rect, _)) = layout.hits.iter().find(|(_, h)| *h == Hit::Manage(0))
        {
            page.button("Recover notes", layout.tap(rect));
        }

        for &(rect, hit) in &layout.hits {
            let Hit::Item(i) = hit else { continue };
            let Some((book, e)) = self.row(i) else {
                continue;
            };
            if !focused && i == self.selected {
                page.selected = page.items.len();
            }
            let preview = if e.note.is_empty() {
                excerpt(e)
            } else {
                &e.note
            };
            page.button(
                format!("{}, {}, {}", i + 1, label(&book.title), label(preview)),
                layout.tap(rect),
            );
        }
        if self.selected > 0 {
            page.command("Previous result", Command::Up);
        }
        if self.selected + 1 < self.data.len {
            page.command("Next result", Command::Down);
        }
        if self.selected >= layout.rows && layout.rows > 1 {
            page.command("Previous results page", Command::Turn(Input::Previous));
        }
        if layout.rows > 1 && (self.selected / layout.rows + 1) * layout.rows < self.data.len {
            page.command("Next results page", Command::Turn(Input::Next));
        }

        if let Some((book, e)) = self.row(self.selected) {
            page.anchor = Some((book.id, e.mark.start));
            if page.selected == usize::MAX {
                page.selected = page.items.len();
            }
            let kind = if e.mark.end.is_none() {
                "Bookmark".into()
            } else if e.quote.is_empty() {
                "Preview only".into()
            } else {
                format!("{} highlight", e.color.label())
            };
            page.text(format!("{}, {kind}, {}", label(&book.title), location(e)));
            detail(&mut page, e, self.detail, layout.detail_end);
            if !layout.pages.is_empty() {
                page.command("Previous detail page", Command::Left);
            }
            if layout.next.is_some_and(|end| end > self.detail) {
                page.command("Next detail page", Command::Right);
            }
            if book.path.is_some() {
                page.command("Open passage", Command::Select);
            } else {
                page.text("Outside this library");
            }
        } else if self.data.len == 0 && !self.searching() && self.error.is_none() {
            page.text(if self.query.is_empty() {
                "Save a highlight or bookmark while reading."
            } else {
                "Try another search."
            });
        }
        if self.exporting() {
            page.command("Stop export", Command::Back);
        } else if !self.searching() && self.data.len > 0 {
            page.button("Export results", Action::Export);
        }
        if !self.exporting() {
            page.command("Done", Command::Back);
        }
        page
    }
}

// Paint joins a nonempty note and its quote with two newlines. Avoid
// assembling the whole quotation again just to expose a single page.
fn detail(page: &mut Page, e: &Entry, start: usize, end: usize) {
    let length = e.note.len();
    if let Some(note) = e.note.get(start..end.min(length)).map(str::trim)
        && !note.is_empty()
    {
        page.text(format!("Note, {note}"));
    }
    let offset = if length == 0 { 0 } else { length + 2 };
    if let Some(quote) = excerpt(e)
        .get(start.saturating_sub(offset)..end.saturating_sub(offset))
        .map(str::trim)
        && !quote.is_empty()
    {
        page.text(format!("Passage, {quote}"));
    }
}
