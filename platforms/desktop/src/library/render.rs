//! Share the Waveshare list renderer, including its five-row landscape limit.
use super::catalog::{Catalog, Order};
use crate::DEFAULT_FONT;
use sinopia_core::{
    Frame, Input, View,
    controls::{LibraryRow, draw_library},
};
use sinopia_storage::library::Availability;

impl View for Catalog {
    fn handle(&mut self, input: Input) -> bool {
        self.turn_page(input)
    }

    fn render(&self, frame: &mut Frame) {
        let mut rows: Vec<_> = self
            .page()
            .map(|book| LibraryRow {
                title: &book.title,
                detail: if book.author.is_empty()
                    && book.locations[0]
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("txt"))
                {
                    "Plain text"
                } else if book.author.is_empty() {
                    book.locations[0]
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                } else {
                    &book.author
                },
                status: match (
                    &book.availability,
                    self.is_favourite(book),
                    self.is_finished(book),
                ) {
                    (Availability::Unreadable(_), _, _) => "Broken",
                    (Availability::Missing, true, true) => "Fav · Done · Missing",
                    (Availability::Missing, true, _) => "Fav · Missing",
                    (Availability::Missing, _, true) => "Done · Missing",
                    (Availability::Missing, _, _) => "Missing",
                    (_, true, true) => "Fav · Finished",
                    (_, true, _) => "Favourite",
                    (_, _, true) => "Finished",
                    _ if self.order == Order::Continue && self.is_recent(book) => "Recent",
                    _ => "",
                },
            })
            .collect();
        let filters = match (self.favourites_only, self.finished_only) {
            (true, true) => "Fav + Done",
            (true, false) => "Fav",
            (false, true) => "Done",
            _ => "",
        };
        if rows.is_empty() {
            let (title, detail) = if self.searching() {
                ("Searching…", "")
            } else if self.scanning {
                ("Scanning…", "")
            } else if !self.search.query().is_empty() {
                ("No matches", "Esc clears the search")
            } else if self.favourites_only && self.finished_only {
                ("No finished favourites", "V or C removes a filter")
            } else if self.favourites_only {
                ("No favourites", "V shows all books")
            } else if self.finished_only {
                ("No finished books", "C shows all books")
            } else {
                ("No EPUB or TXT files", "R rescans the folder")
            };
            rows.push(LibraryRow {
                title,
                detail,
                status: "",
            });
        }
        let nav = self.navigation();
        let focus = nav.focus_in_page();
        let label = if filters.is_empty() && nav.page_count() <= 9 {
            self.order.label()
        } else {
            match self.order {
                Order::Continue => "Recent",
                Order::Title => "Title",
                Order::Author => "Author",
            }
        };
        let page = format!(
            "{filters} {label}   {}/{}",
            nav.page_number(),
            nav.page_count()
        );
        let field;
        let status = if self.search.focused()
            || (self.message.is_none() && !self.search.query().is_empty())
        {
            field = self.search.field();
            &field
        } else {
            self.message.as_deref().unwrap_or(if self.scanning {
                "Scanning…"
            } else {
                "Tap for options   ·   Hold a book for actions"
            })
        };
        if let Err(error) = draw_library(frame, DEFAULT_FONT, &rows, focus, &page, status) {
            eprintln!("sinopia: cannot draw library: {error}");
        }
    }
}
