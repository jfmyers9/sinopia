//! Resolve account-scoped IDs only from the existing shelf. No additional
//! book scan or authenticated request occurs while browsing this list.
use super::*;
use sinopia_core::BookId;

pub(super) struct Item {
    pub id: BookId,
    pub label: String,
}

fn entries(ids: &[BookId], catalog: &Catalog) -> io::Result<Vec<Item>> {
    let mut rows = Vec::new();
    rows.try_reserve_exact(ids.len())
        .map_err(io::Error::other)?;
    for id in ids {
        rows.push(Item {
            id: *id,
            label: String::new(),
        });
    }
    rows.sort_unstable_by_key(|r| r.id);
    // One pass over in-memory metadata on explicit request. Retain at most
    // one short label per pending position, independent of library size.
    for book in catalog.books() {
        if let Some(id) = book.id
            && let Ok(i) = rows.binary_search_by_key(&id, |row| row.id)
        {
            rows[i].label = book
                .title
                .chars()
                .filter(|c| !c.is_control())
                .take(128)
                .collect();
        }
    }
    for row in &mut rows {
        if row.label.is_empty() {
            row.label = format!("Outside library · {}", row.id);
        }
    }
    rows.sort_unstable_by(|a, b| a.label.cmp(&b.label).then_with(|| a.id.cmp(&b.id)));
    Ok(rows)
}

impl<'a, F: FnMut(&Path, &Frame, u16, Option<BookId>) -> Result<Opened<'a>>> Browser<'a, F> {
    pub(super) fn show_pending(&mut self) -> Change {
        self.shelf.exchange.pending_count = self.pending_books().len();
        match entries(self.pending_books(), &self.catalog) {
            Ok(items) if items.is_empty() => {
                self.shelf.exchange.error = Some("No pending positions.")
            }
            Ok(items) => self.shelf.exchange.page = Page::Pending(items),
            Err(_) => self.shelf.exchange.error = Some("Cannot list pending positions."),
        }
        Change::Redraw
    }

    pub(super) fn reopen_pending(&mut self, index: usize, frame: &Frame) -> Change {
        let Page::Pending(items) = &self.shelf.exchange.page else {
            return Change::None;
        };
        let Some(item) = items.get(index) else {
            return Change::None;
        };
        let expected = item.id;
        if !self.pending_books().contains(&expected) {
            self.shelf.exchange.page = Page::Picker;
            self.shelf.exchange.pending_count = self.pending_books().len();
            self.shelf.exchange.error = Some("Sync changed · check again.");
            return Change::Redraw;
        }
        let Some(book) = self.catalog.books().iter().find(|b| b.id == Some(expected)) else {
            self.shelf.exchange.error = Some("Use Open Book for this EPUB.");
            return Change::Redraw;
        };
        for path in &book.locations {
            if let Ok((id, view)) = (self.open)(path, frame, self.scale_percent, Some(expected))
                && id == expected
            {
                self.adopt_book(path.clone(), id, view);
                return Change::Redraw;
            }
        }
        self.shelf.exchange.error = Some("Book changed · rescan the library.");
        Change::Redraw
    }
}
