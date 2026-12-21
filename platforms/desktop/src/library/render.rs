//! Small adapter for the shared list control.
use super::catalog::{Catalog, Order, PAGE};
use crate::DEFAULT_FONT;
use sinopia_core::{Frame, Input, View, controls::draw_list};
use sinopia_storage::library::Availability;

impl View for Catalog {
    fn handle(&mut self, input: Input) -> bool {
        self.step(input, PAGE)
    }

    fn render(&self, frame: &mut Frame) {
        frame.clear();
        let title = format!(
            "{}   {}/{}",
            self.order.label(),
            self.focus / PAGE + 1,
            self.pages()
        );
        let mut rows: Vec<_> = self
            .page()
            .map(|book| {
                let prefix = match book.availability {
                    Availability::Unreadable(_) => "Broken · ",
                    Availability::Missing => "Missing · ",
                    _ if self.order == Order::Continue && self.is_recent(book) => "•  ",
                    _ => "",
                };
                if self.order == Order::Author && !book.author.is_empty() {
                    format!("{prefix}{} · {}", book.author, book.title)
                } else {
                    format!("{prefix}{}", book.title)
                }
            })
            .collect();
        let focus = if rows.is_empty() {
            rows.push(
                if self.scanning {
                    "Scanning…"
                } else {
                    "No EPUB or TXT files"
                }
                .into(),
            );
            usize::MAX
        } else {
            self.focus % PAGE
        };
        rows.resize(PAGE, String::new());
        let detail = self
            .selected()
            .map(|book| {
                if book.author.is_empty()
                    && book.locations[0]
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("txt"))
                {
                    "Plain text".to_owned()
                } else if book.author.is_empty() || self.order == Order::Author {
                    book.locations[0]
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                } else {
                    book.author.clone()
                }
            })
            .unwrap_or_default();
        rows.push(detail);
        rows.push(self.message.clone().unwrap_or_else(|| {
            if self.scanning {
                "Scanning…"
            } else {
                "Tab  Sort    R  Rescan"
            }
            .into()
        }));
        let labels: Vec<_> = rows.iter().map(String::as_str).collect();
        if let Err(error) = draw_list(frame, DEFAULT_FONT, &title, &labels, focus) {
            eprintln!("sinopia: cannot draw library: {error}");
        }
    }
}
