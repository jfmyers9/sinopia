//! Five file slots per window, including duplicate copies and damaged EPUBs.
use super::{Card, Result, Session, book_dir, card_tools, open_epub};
use crate::{
    FONT,
    waveshare::{Button, render_screen},
};
use alloc::{format, string::String, vec::Vec};
use sinopia_core::{
    Display, Frame, ProgressStore, TextError,
    controls::{Change, LibraryRow, draw_library},
};
use sinopia_device::shelf::Actions;
use sinopia_storage::library::{Availability, EpubShelf};
use std::{path::Path, println};

const WINDOW: usize = 5;
pub type Shelf = EpubShelf<WINDOW>;

/// The host supplies the shortcuts it actually handles. The board defaults
/// use the same three physical buttons throughout the shelf.
pub struct ShelfLabels {
    pub browse: &'static str,
    pub actions: &'static str,
    pub empty: &'static str,
    pub scan_error: &'static str,
    pub open_error: &'static str,
}

impl ShelfLabels {
    const HINT: &str = "Tap Mid to open     Hold Mid to return     Hold Up+Down for actions";
    pub const BUTTONS: Self = Self {
        browse: Self::HINT,
        actions: Self::HINT,
        empty: "Hold Middle to return",
        scan_error: "Cannot read this page. Hold Middle to return.",
        open_error: "Cannot open this book. Choose another or hold Middle to return.",
    };
}

#[derive(Default)]
pub(super) struct Browser {
    pub shelf: Option<Shelf>,
    actions: Actions,
    rows: [Row; WINDOW],
    message: Option<&'static str>,
}

#[derive(Default)]
struct Row {
    detail: String,
    fallback: &'static str,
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
            Ok(shelf) => {
                let mut browser = Self {
                    actions: Actions::on_fat(&card.root.join("Sinopia")),
                    shelf: Some(shelf),
                    ..Self::default()
                };
                browser.refresh(card, current);
                browser
            }
            Err(error) => {
                println!("SD library unavailable {error}");
                Self {
                    message: Some("Cannot read the SD card"),
                    ..Self::default()
                }
            }
        }
    }

    // Read only the visible window. Marks can change in place, so keep the
    // fallback status separately and let Actions resolve it at paint time.
    fn refresh(&mut self, card: &Card<'_>, current: Option<&Path>) {
        let Some(shelf) = &self.shelf else { return };
        self.actions.refresh(shelf);
        self.rows = Default::default();
        for (row, book) in self.rows.iter_mut().zip(shelf.books()) {
            if book.availability != Availability::Available {
                row.detail = String::from("Could not read EPUB metadata");
                row.fallback = "Unavailable";
                continue;
            }
            let reading = book.locations.iter().find(|p| Some(p.as_path()) == current);
            let path = reading.unwrap_or(&book.locations[0]);
            let name = path.file_name().unwrap().to_string_lossy();
            row.detail = if book.author.is_empty() {
                name.into_owned()
            } else {
                format!("{}    ·    {name}", book.author)
            };
            if reading.is_some() {
                row.fallback = "Reading";
                continue;
            }
            let resume = book.id.is_some_and(
                |id| matches!(card.progress.load(id), Ok(Some(pos)) if pos.chapter.is_some()),
            );
            row.fallback = match (resume, book.locations.len() > 1) {
                (true, true) => "Resume · Copies",
                (true, false) => "Resume",
                (false, true) => "Copies",
                (false, false) => "",
            };
        }
    }

    fn render(
        &self,
        frame: &mut Frame,
        labels: &ShelfLabels,
    ) -> core::result::Result<(), TextError> {
        let Some(shelf) = self.shelf.as_ref().filter(|s| !s.books().is_empty()) else {
            let row = LibraryRow {
                title: self.message.unwrap_or("No EPUBs found"),
                detail: "Add EPUB files to /Books on a FAT32 card.",
                status: "",
            };
            return draw_library(frame, FONT, &[row], None, "", labels.empty);
        };
        let rows: Vec<_> = shelf
            .books()
            .iter()
            .enumerate()
            .map(|(i, book)| LibraryRow {
                title: &book.title,
                detail: &self.rows[i].detail,
                status: self.actions.status(i, self.rows[i].fallback),
            })
            .collect();
        let page = format!(
            "Page {}{}",
            shelf.page_number(),
            if shelf.has_next_page() { "    ↓" } else { "" }
        );
        let footer = self.message.unwrap_or(if self.actions.active() {
            labels.actions
        } else {
            labels.browse
        });
        draw_library(frame, FONT, &rows, Some(shelf.focus()), &page, footer)?;
        if self.actions.active() {
            self.actions.draw(frame, FONT)?;
        }
        Ok(())
    }

    fn navigate(
        &mut self,
        button: Button,
        card: Option<&Card<'_>>,
        current: Option<&Path>,
        labels: &ShelfLabels,
    ) -> bool {
        let (Some(shelf), Some(card)) = (&mut self.shelf, card) else {
            return false;
        };
        let page = shelf.page_number();
        let changed = if self.actions.active() {
            self.actions.command(button.menu_command(), shelf) != Change::None
        } else if button == Button::Tools {
            self.actions.open(shelf) != Change::None
        } else if let Button::Page(input) = button {
            match shelf.step(input) {
                Ok(moved) => moved,
                Err(error) => {
                    println!("SD library scan failed {error}");
                    self.message = Some(labels.scan_error);
                    return true;
                }
            }
        } else {
            return false;
        };
        self.after_navigation(page, changed, card, current)
    }

    fn after_navigation(
        &mut self,
        page: usize,
        changed: bool,
        card: &Card<'_>,
        current: Option<&Path>,
    ) -> bool {
        let moved = self.shelf.as_ref().is_some_and(|s| page != s.page_number());
        if moved {
            self.refresh(card, current);
        }
        if moved || changed {
            self.message = None;
        }
        moved || changed
    }
}

impl Session<'_> {
    pub fn library_open(&self) -> bool {
        self.browser.is_some()
    }

    pub fn shelf(&self) -> Option<&Shelf> {
        self.browser.as_ref()?.shelf.as_ref()
    }

    #[cfg(not(target_os = "espidf"))]
    pub(super) fn touch_shelf<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        gesture: sinopia_core::touch::Gesture,
        labels: &ShelfLabels,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        use sinopia_core::{
            Input,
            touch::{Direction, Gesture, library_row},
        };

        let (Some(browser), Some(card)) = (&mut self.browser, &self.card) else {
            return Ok(Change::None);
        };
        let Some(shelf) = &mut browser.shelf else {
            return Ok(Change::None);
        };
        let button = match gesture {
            // Swipe one item at a time. While actions are open the same
            // controls move only their focus, never the underlying shelf.
            Gesture::Swipe(Direction::Left | Direction::Up) => Button::Page(Input::Next),
            Gesture::Swipe(Direction::Right | Direction::Down) => Button::Page(Input::Previous),
            _ if browser.actions.active() => {
                let page = shelf.page_number();
                let changed = browser.actions.touch(gesture, frame, shelf) != Change::None;
                if !browser.after_navigation(page, changed, card, self.path.as_deref()) {
                    return Ok(Change::None);
                }
                browser.render(frame, labels)?;
                display.present(frame)?;
                return Ok(Change::Redraw);
            }
            Gesture::Tap(x, y) | Gesture::Hold(x, y) => {
                let Some(row) = library_row(frame, shelf.books().len(), x, y) else {
                    return Ok(Change::None);
                };
                if row != shelf.focus() {
                    shelf.focus_row(row);
                    browser.message = None;
                }
                if matches!(gesture, Gesture::Hold(..)) {
                    Button::Tools
                } else {
                    Button::Middle
                }
            }
        };
        self.browse(frame, display, button, labels)
    }

    pub(super) fn browse<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        button: Button,
        labels: &ShelfLabels,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        let Some(browser) = &mut self.browser else {
            let browser = Browser::open(self.card.as_ref(), self.path());
            browser.render(frame, labels)?;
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
            Button::Middle if !browser.actions.active() && !current => {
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
                let message = labels.open_error;
                if browser.message == Some(message) {
                    return Ok(Change::None);
                }
                browser.message = Some(message);
            }
            Button::HoldMiddle | Button::Middle if !browser.actions.active() => {
                render_screen(&self.screen, frame)?;
                display.present(frame)?;
                self.browser = None;
                let effects = self.policy.changed(Change::Closed);
                self.acknowledge(self.screen.anchor(), effects);
                return Ok(Change::Closed);
            }
            _ => {
                // The reader remains hidden for the entire shelf visit,
                // including opening, closing and navigating book actions.
                if !browser.navigate(button, self.card.as_ref(), self.path.as_deref(), labels) {
                    return Ok(Change::None);
                }
            }
        }
        browser.render(frame, labels)?;
        display.present(frame)?;
        Ok(Change::Redraw)
    }
}
