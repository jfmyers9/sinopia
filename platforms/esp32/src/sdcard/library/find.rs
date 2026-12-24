//! Daily Find moves the highlight, never the reader. Search in native shelf
//! order, wrapping once. Keep the original window until a match is found.
use super::{Browser, Button, Card, Current, FONT, Shelf, ShelfLabels, WINDOW, recent::Recent};
use alloc::{boxed::Box, format};
use sinopia_core::{
    BookId, Frame, Input, TextError,
    controls::draw_list,
    touch::{Gesture, list_row},
};
use sinopia_storage::library::marks;
use std::{io, path::Path};

const MENU: [&str; 6] = [
    "Next favourite",
    "Next finished",
    "Next unfinished",
    "Next recent (last 4)",
    "Book actions",
    "Back",
];

#[derive(Default)]
pub(super) enum Finder {
    #[default]
    Closed,
    Menu(usize),
    Searching(Box<Scan>),
}

impl Finder {
    pub(super) fn active(&self) -> bool {
        !matches!(self, Self::Closed)
    }

    pub(super) fn draw(&self, frame: &mut Frame) -> Result<(), TextError> {
        match self {
            Self::Closed => Ok(()),
            Self::Menu(row) => draw_list(frame, FONT, "Find in all folders", &MENU, *row),
            Self::Searching(scan) => draw_list(
                frame,
                FONT,
                "Searching",
                &[
                    &format!(
                        "Folder {} · Page {}",
                        scan.folder + 1,
                        scan.cursor.as_ref().unwrap().page_number()
                    ),
                    "Continue",
                    "Cancel",
                ],
                1,
            ),
        }
    }

    pub(super) fn touch(&mut self, gesture: Gesture, frame: &Frame) -> Option<Button> {
        let Gesture::Tap(x, y) = gesture else {
            return None;
        };
        match self {
            Self::Closed => None,
            Self::Menu(row) => {
                *row = list_row(frame, MENU.len(), x, y)?;
                Some(Button::Middle)
            }
            Self::Searching(_) => match list_row(frame, 3, x, y)? {
                1 => Some(Button::Middle),
                2 => Some(Button::HoldMiddle),
                _ => None,
            },
        }
    }
}

enum Query {
    Favourite,
    Finished,
    Unfinished,
    Recent(Recent),
}

impl Query {
    fn matches(&self, state: &Path, id: BookId) -> bool {
        match self {
            Self::Recent(recent) => recent.contains(id),
            Self::Favourite => marks::load(state, id).is_ok_and(|m| m.favourite),
            Self::Finished => marks::load(state, id).is_ok_and(|m| m.finished),
            Self::Unfinished => marks::load(state, id).is_ok_and(|m| !m.finished),
        }
    }
}

pub(super) struct Scan {
    query: Query,
    folder: usize,
    cursor: Option<Shelf>,
    wrapped: bool,
    windows: usize,
}

impl Scan {
    // Stop before re-reading the starting page, even if the directory
    // shrank. A continuing scan opens at most five new EPUBs per Select.
    fn more(&self, origin: &Shelf, start: usize, folders: usize) -> bool {
        let page = self.cursor.as_ref().unwrap_or(origin);
        if page.has_next_page() {
            return !self.wrapped || page.page_number() + 1 < origin.page_number();
        }
        !self.wrapped && ((self.folder + 1) % folders != start || origin.page_number() > 1)
    }

    fn advance(&mut self, browser: &mut Browser, state: &Path) -> io::Result<bool> {
        let origin = browser.shelf.as_mut().unwrap();
        let selected = origin.selected().and_then(|book| book.id);
        let matches = |page: &Shelf, i: usize| {
            page.books()[i]
                .id
                .is_some_and(|id| Some(id) != selected && self.query.matches(state, id))
        };
        if self.cursor.is_none()
            && let Some(i) =
                (origin.focus() + 1..origin.books().len()).find(|&i| matches(origin, i))
        {
            origin.focus_row(i);
            return Ok(true);
        }
        let folders = browser.folders.len();
        if self.more(origin, browser.folder, folders) {
            // book_dirs already bounds a mounted card. Cap traversal too
            // in case files are added while the user is in the dialog.
            if self.windows >= 4096usize.div_ceil(WINDOW) + folders {
                return Err(io::ErrorKind::InvalidData.into());
            }
            self.windows += 1;
            if !self.cursor.as_ref().unwrap_or(origin).has_next_page() {
                self.folder = (self.folder + 1) % folders;
                self.wrapped = self.folder == browser.folder;
                self.cursor = None;
                self.cursor = Some(Shelf::open(&browser.folders[self.folder], None)?);
            } else if let Some(cursor) = &mut self.cursor {
                cursor.focus_row(cursor.books().len() - 1);
                if !cursor.step(Input::Next)? {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
            } else {
                self.cursor = Some(origin.next_window()?);
            }
            let page = self.cursor.as_mut().unwrap();
            if page.books().is_empty() {
                return Err(io::ErrorKind::NotFound.into());
            }
            if let Some(i) = (0..page.books().len()).find(|&i| matches(page, i)) {
                page.focus_row(i);
                *origin = self.cursor.take().unwrap();
                browser.folder = self.folder;
                return Ok(true);
            }
            if self.more(origin, browser.folder, folders) {
                return Ok(false);
            }
        }
        if let Some(i) = (0..origin.focus()).find(|&i| matches(origin, i)) {
            origin.focus_row(i);
        } else {
            browser.message = Some("No other match in any folder");
        }
        Ok(true)
    }
}

impl Browser {
    pub(super) fn find(
        &mut self,
        button: Button,
        card: &Card<'_>,
        current: Current<'_>,
        labels: &ShelfLabels,
    ) -> bool {
        let Some(shelf) = &self.shelf else {
            return false;
        };
        let mut scan = match (&mut self.finder, button) {
            (Finder::Closed, Button::Tools) if shelf.selected().is_some() => {
                self.finder = Finder::Menu(0);
                return true;
            }
            (Finder::Closed, _) => return false,
            (_, Button::HoldMiddle | Button::Tools) => {
                self.finder = Finder::Closed;
                return true;
            }
            (Finder::Menu(row), Button::Page(input)) => {
                let previous = *row;
                *row = match input {
                    Input::Previous => row.saturating_sub(1),
                    Input::Next => (*row + 1).min(MENU.len() - 1),
                };
                return previous != *row;
            }
            (Finder::Searching(_), Button::Page(_)) => return false,
            (Finder::Searching(_), Button::Middle) => {
                let Finder::Searching(scan) = core::mem::take(&mut self.finder) else {
                    unreachable!()
                };
                scan
            }
            (Finder::Menu(row), Button::Middle) => {
                let choice = *row;
                self.finder = Finder::Closed;
                let query = match choice {
                    0 => Query::Favourite,
                    1 => Query::Finished,
                    2 => Query::Unfinished,
                    3 => {
                        let Ok(recent) = Recent::load(card.root, current.path.map(|_| current.id))
                        else {
                            self.message = Some("Cannot read recent books");
                            return true;
                        };
                        if !recent.has_other(shelf.selected().and_then(|b| b.id)) {
                            self.message = Some("No other recent book");
                            return true;
                        }
                        Query::Recent(recent)
                    }
                    4 => {
                        self.actions.open(shelf);
                        return true;
                    }
                    _ => return true,
                };
                Box::new(Scan {
                    query,
                    folder: self.folder,
                    cursor: None,
                    wrapped: false,
                    windows: 0,
                })
            }
        };
        let previous = (self.folder, shelf.page_number());
        let focus = shelf.focus();
        match scan.advance(self, &card.root.join("Sinopia")) {
            Ok(false) => self.finder = Finder::Searching(scan),
            Ok(true) => {
                let moved = self.shelf.as_ref().is_some_and(|s| s.focus() != focus);
                self.after_navigation(previous, moved, card, current);
            }
            Err(_) => self.message = Some(labels.scan_error),
        }
        true
    }
}
