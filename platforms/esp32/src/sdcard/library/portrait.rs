//! Five fixed touch targets per window. Reuse the existing shelf and cached
//! metadata. Only an explicit page change reads more files.
use super::{Browser, Card, Current, FONT, Shelf, ShelfLabels};
use alloc::format;
use sinopia_core::{
    Frame, Input, TextError,
    controls::{Change, PortraitLibrary, PortraitRow},
};

impl Browser {
    fn can_page(shelf: &Shelf, direction: Input) -> bool {
        !shelf.books().is_empty()
            && match direction {
                Input::Previous => shelf.page_number() > 1,
                Input::Next => shelf.has_next_page(),
            }
    }

    pub(super) fn page(
        &mut self,
        direction: Input,
        card: &Card<'_>,
        current: Current<'_>,
        labels: &ShelfLabels,
    ) -> bool {
        let Some(shelf) = &mut self.shelf else {
            return false;
        };
        if !Self::can_page(shelf, direction) {
            return false;
        }
        let previous = shelf.page_number();
        // Advance once from the window edge, never presenting or opening
        // an intervening row. Roll back temporary focus on a failed scan.
        let focus = shelf.focus();
        shelf.focus_row(match direction {
            Input::Next => shelf.books().len() - 1,
            Input::Previous => 0,
        });
        if matches!(shelf.step(direction), Ok(true)) {
            self.after_navigation(previous, Change::Redraw, card, current)
        } else {
            shelf.focus_row(focus);
            self.message = Some(labels.scan_error);
            true
        }
    }

    pub(super) fn render_portrait(
        &self,
        frame: &mut Frame,
        labels: &ShelfLabels,
        failed_row: Option<usize>,
    ) -> Result<(), TextError> {
        if self.actions.active() {
            // Do not leave an apparently tappable Home or pager behind a modal.
            frame.clear();
            return self.actions.draw(frame, FONT);
        }
        let Some(shelf) = self.shelf.as_ref().filter(|s| !s.books().is_empty()) else {
            return PortraitLibrary {
                folder: "",
                page: "",
                hint: labels.empty,
                previous: false,
                next: false,
            }
            .draw(
                frame,
                FONT,
                &[PortraitRow {
                    title: self.message.unwrap_or("No EPUBs found"),
                    ..PortraitRow::default()
                }],
                None,
            );
        };
        let page = format!("Page {}", shelf.page_number());
        let mut rows = [PortraitRow::default(); super::WINDOW];
        for (i, book) in shelf.books().iter().enumerate() {
            let row = &self.rows[i];
            rows[i] = PortraitRow {
                title: &book.title,
                author: &book.author,
                filename: &row.detail[row.filename_start..],
                status: self.actions.status(i, row.fallback),
            };
        }
        PortraitLibrary {
            folder: "",
            page: &page,
            hint: if failed_row.is_some() {
                labels.open_error
            } else {
                self.message.unwrap_or(labels.browse)
            },
            previous: Self::can_page(shelf, Input::Previous),
            next: Self::can_page(shelf, Input::Next),
        }
        .draw(
            frame,
            FONT,
            &rows[..shelf.books().len()],
            Some(failed_row.unwrap_or(shelf.focus())),
        )
    }
}

impl super::Session<'_> {
    /// After a download, rescan a shelf covered by Home into its retained
    /// frame. The host presents it on wake. Do not switch surfaces, interrupt
    /// a modal action or record a new reading event.
    pub fn refresh_shelf(
        &mut self,
        frame: &mut Frame,
        labels: &ShelfLabels,
    ) -> super::Result<bool> {
        if !self.library_open() || self.shelf_actions_open() {
            return Ok(false);
        }
        // A new file can shift later windows. Re-find the focused path even
        // when the retained reader is in a different folder.
        let focus = self
            .shelf()
            .and_then(Shelf::selected)
            .and_then(|book| book.locations.first())
            .cloned();
        // Release the old cursor and five metadata slots before scanning.
        self.browser = None;
        let current = Current {
            path: self.path(),
            id: self.reader().book_id(),
        };
        let browser = Browser::open(
            self.card.as_ref(),
            current,
            focus.as_deref().or(current.path),
        );
        self.browser.insert(browser).render(frame, labels, None)?;
        Ok(true)
    }
}
