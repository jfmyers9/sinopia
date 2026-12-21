//! Five file slots per window, including duplicate copies and damaged EPUBs.
use super::{Card, Result, Session, book_dir, card_tools, open_epub};
use crate::{
    FONT,
    waveshare::{Button, render_screen},
};
use alloc::{format, string::String, vec::Vec};
use sinopia_core::{
    Display, Frame, Input, ProgressStore, TextError,
    controls::{Change, LibraryRow, draw_library},
};
use sinopia_storage::library::{Availability, EpubShelf};
use std::{path::Path, println};

const WINDOW: usize = 5;
pub type Shelf = EpubShelf<WINDOW>;

#[derive(Default)]
pub(super) struct Browser {
    pub shelf: Option<Shelf>,
    resumable: [bool; WINDOW],
    message: Option<&'static str>,
}

// Snapshot one marker per distinct row. Never open chapter text to check
// an anchor here. The reader validates it when the user selects the book.
fn resume_flags(shelf: &Shelf, card: &Card<'_>, current: Option<&Path>) -> [bool; WINDOW] {
    let mut flags = [false; WINDOW];
    for (flag, book) in flags.iter_mut().zip(shelf.books()) {
        if let Some(id) = book.id
            && !current.is_some_and(|path| book.locations.iter().any(|p| p == path))
        {
            *flag = matches!(card.progress.load(id), Ok(Some(pos)) if pos.chapter.is_some());
        }
    }
    flags
}

impl Browser {
    pub fn open(card: Option<&Card<'_>>, current: Option<&Path>) -> Self {
        let Some(card) = card else {
            return Self {
                message: Some("No SD card mounted"),
                ..Self::default()
            };
        };
        match Shelf::open(&book_dir(card.root), current) {
            Ok(shelf) => Self {
                resumable: resume_flags(&shelf, card, current),
                shelf: Some(shelf),
                message: None,
            },
            Err(error) => {
                println!("SD library unavailable {error}");
                Self {
                    message: Some("Cannot read the SD card"),
                    ..Self::default()
                }
            }
        }
    }

    pub fn render(
        &self,
        frame: &mut Frame,
        current: Option<&Path>,
    ) -> core::result::Result<(), TextError> {
        let Some(shelf) = self.shelf.as_ref().filter(|s| !s.books().is_empty()) else {
            let row = LibraryRow {
                title: self.message.unwrap_or("No EPUBs found"),
                detail: "Add EPUB files to /Books on a FAT32 card.",
                status: "",
            };
            return draw_library(frame, FONT, &[row], None, "", "Hold Middle to return");
        };
        let details: Vec<String> = shelf
            .books()
            .iter()
            .map(|book| {
                let path = book
                    .locations
                    .iter()
                    .find(|p| Some(p.as_path()) == current)
                    .unwrap_or(&book.locations[0]);
                let name = path.file_name().unwrap().to_string_lossy();
                if book.availability != Availability::Available {
                    String::from("Could not read EPUB metadata")
                } else if book.author.is_empty() {
                    name.into_owned()
                } else {
                    format!("{}    ·    {name}", book.author)
                }
            })
            .collect();
        let rows: Vec<_> = shelf
            .books()
            .iter()
            .zip(&details)
            .zip(self.resumable)
            .map(|((book, detail), resume)| {
                let status = if current.is_some_and(|p| book.locations.iter().any(|l| l == p)) {
                    "Reading"
                } else if book.availability != Availability::Available {
                    "Unavailable"
                } else if resume && book.locations.len() > 1 {
                    "Resume · Copies"
                } else if resume {
                    "Resume"
                } else if book.locations.len() > 1 {
                    "Copies"
                } else {
                    ""
                };
                LibraryRow {
                    title: &book.title,
                    detail,
                    status,
                }
            })
            .collect();
        let page = format!(
            "Page {}{}",
            shelf.page_number(),
            if shelf.has_next_page() { "    ↓" } else { "" }
        );
        let footer = self.message.unwrap_or(
            "Up / Down to browse         Tap Middle to open         Hold Middle to return",
        );
        draw_library(frame, FONT, &rows, Some(shelf.focus()), &page, footer)
    }

    fn step(&mut self, input: Input, card: Option<&Card<'_>>, current: Option<&Path>) -> bool {
        let (Some(shelf), Some(card)) = (&mut self.shelf, card) else {
            return false;
        };
        let page = shelf.page_number();
        match shelf.step(input) {
            Ok(false) => false,
            Ok(true) => {
                if page != shelf.page_number() {
                    self.resumable = resume_flags(shelf, card, current);
                }
                self.message = None;
                true
            }
            Err(error) => {
                println!("SD library scan failed {error}");
                self.message = Some("Cannot read this page. Hold Middle to return.");
                true
            }
        }
    }
}

impl Session<'_> {
    pub fn library_open(&self) -> bool {
        self.browser.is_some()
    }

    pub fn shelf(&self) -> Option<&Shelf> {
        self.browser.as_ref()?.shelf.as_ref()
    }

    pub(super) fn browse<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        button: Button,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        let Some(browser) = &mut self.browser else {
            let browser = Browser::open(self.card.as_ref(), self.path());
            browser.render(frame, self.path())?;
            display.present(frame)?;
            self.browser = Some(browser);
            let effects = self.policy.changed(Change::Opened);
            self.acknowledge(self.screen.anchor(), effects);
            return Ok(Change::Opened);
        };
        let selected = browser.shelf.as_ref().and_then(Shelf::selected);
        let current = selected.is_some_and(|book| {
            self.path
                .as_ref()
                .is_some_and(|p| book.locations.contains(p))
        });
        match button {
            Button::Tools => return Ok(Change::None),
            Button::Page(input) => {
                if !browser.step(input, self.card.as_ref(), self.path.as_deref()) {
                    return Ok(Change::None);
                }
            }
            Button::Middle if !current => {
                let (Some(book), Some(card)) = (selected, &self.card) else {
                    return Ok(Change::None);
                };
                if book.id.is_some() {
                    for path in &book.locations {
                        match open_epub(path, frame, card, |id| book.id == Some(id)) {
                            Ok(Some(screen)) => {
                                render_screen(&screen, frame)?;
                                display.present(frame)?;
                                let root = card.root;
                                self.path = Some(path.clone());
                                self.browser = None;
                                self.close_book();
                                self.screen = screen;
                                self.policy = Default::default();
                                self.tools = card_tools(root);
                                self.presented();
                                return Ok(Change::Closed);
                            }
                            Ok(None) => println!("SD book changed {}", path.display()),
                            Err(error) => println!("SD cannot open {} {error}", path.display()),
                        }
                    }
                }
                let message = "Cannot open this book. Choose another or hold Middle to return.";
                if browser.message == Some(message) {
                    return Ok(Change::None);
                }
                browser.message = Some(message);
            }
            Button::HoldMiddle | Button::Middle => {
                render_screen(&self.screen, frame)?;
                display.present(frame)?;
                self.browser = None;
                let effects = self.policy.changed(Change::Closed);
                self.acknowledge(self.screen.anchor(), effects);
                return Ok(Change::Closed);
            }
        }
        browser.render(frame, self.path.as_deref())?;
        display.present(frame)?;
        Ok(Change::Redraw)
    }
}
