//! Share the Waveshare list renderer, including its five-row landscape limit.
use super::catalog::{Catalog, Order, PAGE};
use crate::DEFAULT_FONT;
use sinopia_core::{
    Frame, Input, View,
    controls::{LibraryRow, draw_library},
};
use sinopia_storage::library::Availability;

impl View for Catalog {
    fn handle(&mut self, input: Input) -> bool {
        self.step(input, PAGE)
    }

    fn render(&self, frame: &mut Frame) {
        let mut rows: Vec<_> = self
            .page()
            .map(|book| LibraryRow {
                title: &book.title,
                detail: if book.author.is_empty() {
                    book.locations[0]
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                } else {
                    &book.author
                },
                status: match book.availability {
                    Availability::Unreadable(_) => "Broken",
                    Availability::Missing => "Missing",
                    _ if self.order == Order::Continue && self.is_recent(book) => "Recent",
                    _ => "",
                },
            })
            .collect();
        let focus = if rows.is_empty() {
            rows.push(LibraryRow {
                title: if self.scanning {
                    "Scanning…"
                } else {
                    "No EPUB or TXT files"
                },
                detail: "",
                status: "",
            });
            None
        } else {
            Some(self.focus % PAGE)
        };
        let page = format!("{}/{}", self.focus / PAGE + 1, self.pages());
        let footer = format!("{}    ·    Tab  Sort    R  Rescan", self.order.label());
        let status = self.message.as_deref().unwrap_or(if self.scanning {
            "Scanning…"
        } else {
            &footer
        });
        if let Err(error) = draw_library(frame, DEFAULT_FONT, &rows, focus, &page, status) {
            eprintln!("sinopia: cannot draw library: {error}");
        }
    }
}
