//! Layout-bounded file windows, including duplicate copies and damaged EPUBs.
mod details;
mod grid;
mod portrait;
mod preference;
#[cfg(test)]
mod tests;
mod views;

use super::{Card, Result, Session, book_dirs, card_tools, open_epub, render_screen_with_footer};
use crate::{FONT, waveshare::Button};
use alloc::{format, string::String, vec::Vec};
use preference::Layout;
use sinopia_core::{
    BookId, Display, Frame, ProgressStore, TextError,
    controls::{Change, LibraryRow, draw_library},
};
use sinopia_device::shelf::ShelfActions as Actions;
use sinopia_reader::app::{Intent, Return, Route, Selection, Surface, navigate};
use sinopia_storage::library::{Availability, Book, EpubShelf};
use std::{
    io,
    path::{Path, PathBuf},
    println,
};

const WINDOW: usize = 8;
pub type Shelf = EpubShelf<WINDOW>;

/// The host supplies the shortcuts it actually handles. The board defaults
/// use the same three physical buttons throughout the shelf.
pub struct ShelfLabels {
    /// Use full-height rows, Home and paging controls on 480 × 800 screens.
    pub daily: bool,
    pub browse: &'static str,
    pub actions: &'static str,
    pub empty: &'static str,
    pub scan_error: &'static str,
    pub open_error: &'static str,
}

impl ShelfLabels {
    /// The daily host opts into portrait browsing and handles the Home tap.
    pub const DAILY_BROWSE: &str = "";

    fn portrait(&self, frame: &Frame) -> bool {
        (frame.width(), frame.height()) == (480, 800) && self.daily
    }

    const HINT: &str = "Tap Mid to open     Hold Mid to return     Hold Up+Down for actions";
    pub const BUTTONS: Self = Self {
        daily: false,
        browse: Self::HINT,
        actions: Self::HINT,
        empty: "Hold Middle to return",
        scan_error: "Cannot read this page. Hold Middle to return.",
        open_error: "Cannot open this book. Choose another or hold Middle to return.",
    };
}

// Retain presentation across book changes, without keeping any paths or
// applying an old collection filter to a freshly opened Library.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Preference {
    order: views::Order,
    layout: Layout,
}

#[derive(Default)]
pub(super) struct Browser {
    pub shelf: Option<Shelf>,
    actions: Actions<WINDOW>,
    details: Option<alloc::boxed::Box<details::Details>>,
    layout: Layout,
    views: views::Views,
    grid: Option<grid::Grid>,
    cover_failures: u16,
    rows: [Row; WINDOW],
    message: Option<&'static str>,
}

#[derive(Default)]
struct Row {
    detail: String,
    filename_start: usize,
    fallback: &'static str,
    progress: Option<u16>,
}

// A copy on another page shares progress but is a separate file choice.
// Conversely, a different publication can occupy the retained file's name.
#[derive(Clone, Copy)]
struct Current<'a> {
    path: Option<&'a Path>,
    id: BookId,
    progress: u16,
}

impl Current<'_> {
    fn location(self, book: &Book<PathBuf>) -> Option<&PathBuf> {
        if book.id != Some(self.id) {
            return None;
        }
        book.locations
            .iter()
            .find(|path| Some(path.as_path()) == self.path)
    }

    fn selection(self, selected: Option<&Book<PathBuf>>) -> Selection {
        match selected {
            Some(book) if book.availability == Availability::Available && book.id.is_some() => {
                if self.location(book).is_some() {
                    Selection::Retained
                } else {
                    Selection::Book
                }
            }
            _ => Selection::Unavailable,
        }
    }
}

// Repeated title/author pairs are indistinguishable in a list. Prefer a
// filename, or the containing folder when the names also match. Avoid
// displaying the generated identity used by catalog downloads.
fn copy_label(shelf: &Shelf, index: usize) -> Option<&str> {
    let book = &shelf.books()[index];
    let path = &book.locations[0];
    let mut duplicate = false;
    let mut same_name = false;
    for (i, other) in shelf.books().iter().enumerate() {
        if i != index && other.title == book.title && other.author == book.author {
            duplicate = true;
            same_name |= other.locations[0].file_name() == path.file_name();
        }
    }
    if !duplicate {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    if !same_name && BookId::from_key(stem).is_none() {
        return Some(stem);
    }
    path.parent()?.file_name()?.to_str()
}

impl Browser {
    fn open(
        card: Option<&Card<'_>>,
        current: Current<'_>,
        focus: Option<&Path>,
        preference: Preference,
        portrait: bool,
    ) -> Self {
        let Some(card) = card else {
            return Self {
                message: Some("No SD card mounted"),
                ..Self::default()
            };
        };
        match Self::rescan(card, focus, preference) {
            Ok(mut browser) => {
                browser.actions = Actions::on_fat(&card.root.join("Sinopia"));
                browser.grid =
                    (portrait && preference.layout != Layout::Compact).then(grid::Grid::default);
                browser.refresh(card, current);
                browser
            }
            Err(error) => {
                println!("SD library unavailable {:?}", error.kind());
                Self {
                    message: Some(if error.kind() == io::ErrorKind::InvalidData {
                        "Card scan limit reached"
                    } else {
                        "Cannot read the SD card"
                    }),
                    ..Self::default()
                }
            }
        }
    }

    // Read only the visible window. Marks can change in place, so keep the
    // fallback status separately and let Actions resolve it at paint time.
    fn refresh(&mut self, card: &Card<'_>, current: Current<'_>) {
        let Some(shelf) = &self.shelf else { return };
        self.actions.refresh(shelf);
        self.rows = Default::default();
        for (row, book) in self.rows.iter_mut().zip(shelf.books()) {
            if book.availability != Availability::Available {
                row.detail = String::from("Could not read EPUB metadata");
                row.fallback = "Unavailable";
                continue;
            }
            let reading = current.location(book);
            let path = reading.unwrap_or(&book.locations[0]);
            let name = path.file_name().unwrap().to_string_lossy();
            let bytes = name.len();
            row.detail = if book.author.is_empty() {
                name.into_owned()
            } else {
                format!("{}    ·    {name}", book.author)
            };
            row.filename_start = row.detail.len() - bytes;
            if reading.is_some() {
                row.fallback = "Reading";
                row.progress = Some(current.progress);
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
        self.refresh_grid();
    }

    fn render(
        &self,
        frame: &mut Frame,
        labels: &ShelfLabels,
        failed_row: Option<usize>,
    ) -> core::result::Result<(), TextError> {
        if labels.portrait(frame) {
            return self.render_portrait(frame, labels, failed_row);
        }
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
        let (focus, footer) = match failed_row {
            Some(row) => (row, labels.open_error),
            None => {
                let hint = if self.actions.active() {
                    labels.actions
                } else {
                    labels.browse
                };
                (shelf.focus(), self.message.unwrap_or(hint))
            }
        };
        draw_library(frame, FONT, &rows, Some(focus), &page, footer)?;
        if self.actions.active() {
            self.actions.draw(frame, FONT)?;
        }
        Ok(())
    }

    fn controls(
        &mut self,
        button: Button,
        card: Option<&Card<'_>>,
        current: Current<'_>,
        labels: &ShelfLabels,
    ) -> bool {
        if self.views.active() {
            return card.is_some_and(|card| self.view_input(button, card, current));
        }
        let (Some(shelf), Some(card)) = (&mut self.shelf, card) else {
            return false;
        };
        let page = shelf.page_number();
        let change = if self.actions.active() {
            self.actions.command(button.menu_command(), shelf)
        } else if button == Button::Tools {
            if labels.daily {
                self.actions.open_without_search(shelf)
            } else {
                self.actions.open(shelf)
            }
        } else if let Button::Page(input) = button {
            match shelf.step(input) {
                Ok(true) => Change::Redraw,
                Ok(false) => Change::None,
                Err(error) => {
                    println!("SD library scan failed {:?}", error.kind());
                    self.message = Some(labels.scan_error);
                    return true;
                }
            }
        } else {
            return false;
        };
        self.after_navigation(page, change, card, current)
    }

    fn after_navigation(
        &mut self,
        previous: usize,
        change: Change,
        card: &Card<'_>,
        current: Current<'_>,
    ) -> bool {
        let moved = self
            .shelf
            .as_ref()
            .is_some_and(|s| previous != s.page_number());
        if moved {
            self.refresh(card, current);
        } else if change == Change::Closed && self.prune(card, current) {
            return true;
        } else if change == Change::Closed
            && let Some(shelf) = &self.shelf
            && let Some(id) = shelf.selected().and_then(|book| book.id)
            && shelf
                .books()
                .iter()
                .filter(|book| book.id == Some(id))
                .count()
                > 1
        {
            // Other folders can now have a separate row for the same ID.
            // Actions updated the chosen row. Update its visible copies too.
            self.actions.refresh(shelf);
        }
        if moved || change != Change::None {
            self.message = None;
            return true;
        }
        false
    }
}

impl Session<'_> {
    pub(crate) fn collection_loading(&self) -> bool {
        self.browser.as_ref().is_some_and(|b| b.views.scanning())
    }

    pub(crate) fn poll_collection<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        labels: &ShelfLabels,
    ) -> Result<()>
    where
        D::Error: core::error::Error + 'static,
    {
        if !self.collection_loading() {
            return Ok(());
        }
        if let (Some(browser), Some(card)) = (&mut self.browser, &self.card) {
            let current = Current {
                path: self.path.as_deref(),
                id: self.screen.reader().book_id(),
                progress: self.screen.reader().progress().book_permille,
            };
            browser.advance_view(0, card, current);
            if !browser.views.scanning() {
                browser.render(frame, labels, None)?;
                display.present(frame)?;
            }
        }
        Ok(())
    }

    pub fn library_open(&self) -> bool {
        self.browser.is_some()
    }

    /// Modal book actions and view options own input, including daily Home.
    pub fn shelf_actions_open(&self) -> bool {
        self.browser
            .as_ref()
            .is_some_and(|b| b.details.is_some() || b.actions.active() || b.views.active())
    }

    pub fn shelf(&self) -> Option<&Shelf> {
        self.browser.as_ref()?.shelf.as_ref()
    }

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
            touch::{Direction, Gesture, ShelfTarget, library_row, portrait_shelf},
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
            Gesture::Tap(x, y) if browser.details.is_some() => {
                if !browser.details.as_mut().unwrap().tap(x, y) {
                    return Ok(Change::None);
                }
                Button::Middle
            }
            _ if browser.details.is_some() => return Ok(Change::None),
            Gesture::Tap(x, y) if browser.views.active() && browser.views.tap(frame, x, y) => {
                Button::Middle
            }
            _ if browser.views.active() => return Ok(Change::None),
            _ if browser.actions.active() => {
                let page = shelf.page_number();
                let change = browser.actions.touch(gesture, frame, shelf);
                let current = Current {
                    path: self.path.as_deref(),
                    id: self.screen.reader().book_id(),
                    progress: self.screen.reader().progress().book_permille,
                };
                if !browser.after_navigation(page, change, card, current) {
                    return Ok(Change::None);
                }
                browser.render(frame, labels, None)?;
                display.present(frame)?;
                return Ok(Change::Redraw);
            }
            Gesture::Tap(x, y) if labels.portrait(frame) && views::Menu::at(x, y).is_some() => {
                browser.views.open(views::Menu::at(x, y).unwrap());
                browser.render(frame, labels, None)?;
                display.present(frame)?;
                return Ok(Change::Redraw);
            }
            Gesture::Tap(x, y) | Gesture::Hold(x, y) => {
                let tap = matches!(gesture, Gesture::Tap(..));
                let mut actions = false;
                let row = if labels.portrait(frame) {
                    let target = if y < 732 {
                        browser.layout.hit(x, y).map(|(i, more)| {
                            actions = more;
                            ShelfTarget::Row(i)
                        })
                    } else {
                        portrait_shelf(x, y)
                    };
                    match target {
                        Some(ShelfTarget::Row(i)) if i < shelf.books().len() => i,
                        Some(ShelfTarget::Page(input)) if tap => {
                            let current = Current {
                                path: self.path.as_deref(),
                                id: self.screen.reader().book_id(),
                                progress: self.screen.reader().progress().book_permille,
                            };
                            if !browser.page(input, card, current, labels) {
                                return Ok(Change::None);
                            }
                            browser.render(frame, labels, None)?;
                            display.present(frame)?;
                            return Ok(Change::Redraw);
                        }
                        _ => return Ok(Change::None),
                    }
                } else if let Some(i) = library_row(frame, shelf.books().len(), x, y) {
                    i
                } else {
                    return Ok(Change::None);
                };
                if tap && !actions {
                    return self.leave_library(frame, display, Some(row), labels);
                }
                if row != shelf.focus() {
                    shelf.focus_row(row);
                    browser.message = None;
                }
                Button::Tools
            }
        };
        self.browse(frame, display, button, labels)
    }

    /// Only while Home covers a modal and the next action switches
    /// between shelf and book. That transition owns presentation and
    /// visibility. Discard the draft or lookup without selecting anything.
    pub(crate) fn dismiss_hidden_modal(&mut self, frame: &Frame) -> Result<()> {
        let back = Button::HoldMiddle.menu_command();
        if let Some(browser) = &mut self.browser {
            browser.views.close();
            browser.details = None;
            if let Some(shelf) = &mut browser.shelf {
                browser.actions.command(back, shelf);
            }
        } else if self.tools.active() {
            self.tools.command(back, self.screen.reader(), frame, FONT);
        } else if self.screen.menu_open() {
            self.screen.handle(back, frame)?;
        }
        Ok(())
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
            return self.show_library(frame, display, Intent::Back, labels);
        };
        if browser.details.is_some()
            || (labels.portrait(frame)
                && button == Button::Tools
                && !browser.views.active()
                && !browser.actions.active())
        {
            return self.details(frame, display, button, labels);
        }
        // Resolve book actions before Back or Select can reach the reader.
        if !browser.actions.active() && !browser.views.active() {
            match button {
                // Previous above the first book reaches the Library heading.
                Button::Page(sinopia_core::Input::Previous)
                    if labels.portrait(frame)
                        && browser
                            .shelf
                            .as_ref()
                            .is_some_and(|s| s.page_number() == 1 && s.focus() == 0) =>
                {
                    browser.views.open(views::Menu::All);
                    browser.render(frame, labels, None)?;
                    display.present(frame)?;
                    return Ok(Change::Redraw);
                }
                Button::Middle => {
                    let Some(shelf) = &browser.shelf else {
                        return Ok(Change::None);
                    };
                    let row = shelf.focus();
                    return self.leave_library(frame, display, Some(row), labels);
                }
                Button::HoldMiddle => {
                    return self.leave_library(frame, display, None, labels);
                }
                _ => {}
            }
        }
        let current = Current {
            path: self.path.as_deref(),
            id: self.screen.reader().book_id(),
            progress: self.screen.reader().progress().book_permille,
        };
        let before = browser.preference();
        if !browser.controls(button, self.card.as_ref(), current, labels) {
            return Ok(Change::None);
        }
        browser.render(frame, labels, None)?;
        display.present(frame)?;
        // Only a confirmed, visible change should write the preference.
        // In particular a large-card fallback is not a change of user intent.
        let after = browser.preference();
        if labels.portrait(frame)
            && before != after
            && let Some(card) = &self.card
        {
            self.library_view = Some(after);
            if after.save(card.root).is_err() {
                browser.message = Some("View saved for this session only");
                browser.render(frame, labels, None)?;
                display.present(frame)?;
            }
        }
        Ok(Change::Redraw)
    }

    pub(super) fn show_library<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        intent: Intent,
        labels: &ShelfLabels,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        // Even without a card the diagnostic has a dismissible empty shelf.
        if navigate(Surface::Reading { library: true }, intent) != Route::Library {
            return Ok(Change::None);
        }
        self.present_library(frame, display, labels)?;
        let effects = self.policy.changed(Change::Opened);
        self.acknowledge(self.screen.anchor(), effects);
        Ok(Change::Opened)
    }

    /// A root shelf has no previous page to acknowledge or hide.
    pub(crate) fn present_library<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        labels: &ShelfLabels,
    ) -> Result<()>
    where
        D::Error: core::error::Error + 'static,
    {
        let preference = if labels.portrait(frame)
            && let Some(card) = &self.card
        {
            *self
                .library_view
                .get_or_insert_with(|| Preference::load(card.root))
        } else {
            Preference::default()
        };
        let current = Current {
            path: self.path(),
            id: self.reader().book_id(),
            progress: self.reader().progress().book_permille,
        };
        let browser = Browser::open(
            self.card.as_ref(),
            current,
            current.path,
            preference,
            labels.portrait(frame),
        );
        browser.render(frame, labels, None)?;
        display.present(frame)?;
        self.browser = Some(browser);
        Ok(())
    }

    // A row is an explicit selection (possibly unavailable). Back targets
    // the retained reader only if a page was actually presented.
    fn leave_library<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        row: Option<usize>,
        labels: &ShelfLabels,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        let Some(browser) = &mut self.browser else {
            return Ok(Change::None);
        };
        let shelf = browser.shelf.as_ref();
        let selected = row.and_then(|index| shelf?.books().get(index));
        let intent = match row {
            None => Intent::Back,
            Some(_) => {
                let current = Current {
                    path: self.path.as_deref(),
                    id: self.screen.reader().book_id(),
                    progress: self.screen.reader().progress().book_permille,
                };
                Intent::Open(current.selection(selected))
            }
        };
        let back = if self.displayed.is_some() {
            Return::Resume
        } else {
            Return::Stay
        };
        let route = navigate(Surface::Library(back), intent);
        if route == Route::Resume {
            self.render_page(frame)?;
            display.present(frame)?;
            self.browser = None;
            let effects = self.policy.changed(Change::Closed);
            self.acknowledge(self.screen.anchor(), effects);
            return Ok(Change::Closed);
        }
        let (Some(book), Some(card), Some(row)) = (selected, &self.card, row) else {
            return Ok(Change::None);
        };
        if route == Route::Open {
            for path in &book.locations {
                match open_epub(path, frame, card, self.bottom_inset, |id| {
                    book.id == Some(id)
                }) {
                    Ok(Some(mut opened)) => {
                        render_screen_with_footer(
                            &mut opened.screen,
                            frame,
                            opened.footer,
                            self.battery,
                        )?;
                        display.present(frame)?;
                        let root = card.root;
                        self.path = Some(path.clone());
                        self.browser = None;
                        self.close_book();
                        // The new book is now visible. Never replay a failed
                        // save from the old selection against its successor.
                        self.pending = Default::default();
                        self.screen = opened.screen;
                        self.reading_footer = opened.footer;
                        self.policy = Default::default();
                        self.tools = card_tools(root);
                        self.presented();
                        return Ok(Change::Closed);
                    }
                    Ok(None) => println!("SD book changed"),
                    Err(_) => println!("SD cannot open EPUB"),
                }
            }
        }
        // An unreadable row stays on the shelf with local feedback. A tap
        // should not change the visible focus if its presentation fails.
        if shelf.is_some_and(|s| s.focus() == row) && browser.message == Some(labels.open_error) {
            return Ok(Change::None);
        }
        browser.render(frame, labels, Some(row))?;
        display.present(frame)?;
        if let Some(shelf) = &mut browser.shelf {
            shelf.focus_row(row);
        }
        browser.message = Some(labels.open_error);
        Ok(Change::Redraw)
    }
}
