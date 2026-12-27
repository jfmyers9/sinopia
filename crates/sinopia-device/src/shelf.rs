//! Shared actions over a bounded shelf. Read storage on input, never on paint.
mod details;
mod sync;
use crate::overview::OverviewScan;
use sinopia_core::{
    Frame, TextError,
    controls::{Change, Command, draw_list},
};
use sinopia_storage::library::{
    EpubShelf,
    marks::{self, Marks},
};
use std::path::{Path, PathBuf};

#[cfg(test)]
type Shelf = EpubShelf<5>;
type Flags<const N: usize> = [Option<Marks>; N];

/// A single user-controlled, publication-wide Library flag.
#[derive(Clone, Copy)]
pub enum Flag {
    Favourite,
    Finished,
}

/// Existing fixed five-slot hosts.
pub type Actions = ShelfActions<5>;

#[derive(Clone, Copy)]
enum Find {
    Favourite,
    Finished,
    Unfinished,
}

impl Find {
    fn matches(self, flags: Marks) -> bool {
        match self {
            Self::Favourite => flags.favourite,
            Self::Finished => flags.finished,
            Self::Unfinished => !flags.finished,
        }
    }
}

#[derive(Clone, Copy)]
enum Item {
    Favourite,
    Finished,
    Statistics,
    Next(Find),
    Overview,
    Sync,
    Back,
}

impl Item {
    fn label(self, flags: Marks) -> &'static str {
        match self {
            Self::Favourite if flags.favourite => "Unfavourite",
            Self::Favourite => "Favourite",
            Self::Finished if flags.finished => "Undo finished",
            Self::Finished => "Mark finished",
            Self::Statistics => "Statistics",
            Self::Next(Find::Favourite) => "Next favourite",
            Self::Next(Find::Finished) => "Next finished",
            Self::Next(Find::Unfinished) => "Next unfinished",
            Self::Overview => "All books",
            Self::Sync => "Sync info",
            Self::Back => "Back",
        }
    }
}

const FULL: [Item; 9] = [
    Item::Favourite,
    Item::Finished,
    Item::Statistics,
    Item::Next(Find::Favourite),
    Item::Next(Find::Finished),
    Item::Next(Find::Unfinished),
    Item::Overview,
    Item::Sync,
    Item::Back,
];
const WITHOUT_SEARCH: [Item; 6] = [
    Item::Favourite,
    Item::Finished,
    Item::Statistics,
    Item::Overview,
    Item::Sync,
    Item::Back,
];

#[derive(Default)]
enum Panel<const N: usize> {
    #[default]
    Closed,
    Menu(usize, &'static [Item]),
    Info(&'static str, Vec<String>),
    Search(Find, Box<EpubShelf<N>>),
    Overview(Box<OverviewScan>),
}

/// Empty hosts can use Default to disable actions until storage is mounted.
pub struct ShelfActions<const N: usize> {
    root: PathBuf,
    fat_progress: bool,
    panel: Panel<N>,
    flags: Flags<N>,
    selected: usize,
}

impl<const N: usize> Default for ShelfActions<N> {
    fn default() -> Self {
        Self {
            root: PathBuf::new(),
            fat_progress: false,
            panel: Panel::Closed,
            flags: [None; N],
            selected: 0,
        }
    }
}

impl<const N: usize> ShelfActions<N> {
    /// Read Sync info from the primary position file, as on Kindle.
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            ..Self::default()
        }
    }

    /// Match a reader using FileProgressStore::on_fat for its progress.
    pub fn on_fat(root: &Path) -> Self {
        Self {
            fat_progress: true,
            ..Self::new(root)
        }
    }

    fn read_flags(&self, shelf: &EpubShelf<N>) -> Flags<N> {
        std::array::from_fn(|i| marks::load(&self.root, shelf.books().get(i)?.id?).ok())
    }

    /// Call on shelf creation and page changes.
    pub fn refresh(&mut self, shelf: &EpubShelf<N>) {
        if !self.root.as_os_str().is_empty() {
            self.flags = self.read_flags(shelf);
        }
    }

    /// Book metadata shown by custom host layouts. Read-only snapshots use
    /// the same storage format and validation as the shared action menu.
    pub fn flags(&self, index: usize) -> Option<Marks> {
        self.flags.get(index).copied().flatten()
    }

    pub fn sync_info(&self, id: sinopia_core::BookId) -> Vec<String> {
        if self.root.as_os_str().is_empty() {
            return vec!["No storage".into()];
        }
        sync::lines(&self.root, id, self.fat_progress)
    }

    pub fn statistics(&self, id: sinopia_core::BookId) -> Vec<String> {
        if self.root.as_os_str().is_empty() {
            return vec!["No storage".into()];
        }
        details::lines(&self.root, id)
    }

    /// Refresh the selected book before changing a single flag. On failure
    /// leave the last presented state intact, including all visible copies.
    pub fn toggle(&mut self, shelf: &EpubShelf<N>, flag: Flag) -> Result<(), &'static str> {
        if self.root.as_os_str().is_empty() {
            return Err("No storage");
        }
        let id = shelf.selected().and_then(|b| b.id).ok_or("No book ID")?;
        let mut flags = marks::load(&self.root, id).map_err(|_| "Read failed")?;
        match flag {
            Flag::Favourite => flags.favourite = !flags.favourite,
            Flag::Finished => flags.finished = !flags.finished,
        }
        marks::save(&self.root, id, flags).map_err(|_| "Save failed")?;
        for (book, cached) in shelf.books().iter().zip(&mut self.flags) {
            if book.id == Some(id) {
                *cached = Some(flags);
            }
        }
        Ok(())
    }

    pub fn active(&self) -> bool {
        !matches!(self.panel, Panel::Closed)
    }

    pub fn status(&self, index: usize, fallback: &'static str) -> &'static str {
        match self.flags.get(index).copied().flatten() {
            Some(Marks {
                favourite: true,
                finished: true,
            }) => "Fav · Done",
            Some(Marks {
                favourite: true, ..
            }) => "Favourite",
            Some(Marks { finished: true, .. }) => "Finished",
            _ => fallback,
        }
    }

    pub fn open(&mut self, shelf: &EpubShelf<N>) -> Change {
        self.open_menu(shelf, &FULL)
    }

    /// Keep touch, keys and rendering on the same list when the host omits search.
    pub fn open_without_search(&mut self, shelf: &EpubShelf<N>) -> Change {
        self.open_menu(shelf, &WITHOUT_SEARCH)
    }

    fn open_menu(&mut self, shelf: &EpubShelf<N>, items: &'static [Item]) -> Change {
        if self.root.as_os_str().is_empty() || shelf.selected().is_none() || self.active() {
            return Change::None;
        }
        self.selected = shelf.focus();
        self.panel = Panel::Menu(0, items);
        Change::Opened
    }

    fn message(&mut self, text: &str) -> Change {
        self.panel = Panel::Info("Book actions", vec![text.into()]);
        Change::Redraw
    }

    fn close(&mut self) -> Change {
        self.panel = Panel::Closed;
        Change::Closed
    }

    /// Examine the rest of this window, then at most one new window per
    /// Select. Skip unreadable records and other copies of the current book.
    /// Only a hit replaces the original view. Back drops the scan cursor.
    fn find(&mut self, kind: Find, shelf: &mut EpubShelf<N>) -> Change {
        let current = shelf.selected().and_then(|book| book.id);
        let matches = |page: &EpubShelf<N>, flags: &Flags<N>, i: usize| {
            page.books()[i].id != current && flags[i].is_some_and(|f| kind.matches(f))
        };
        let origin = shelf.page_number();
        // A directory that shrinks during the scan can lose the original
        // window. After wrapping, never restart a second time.
        let returns_to_origin = |page: &EpubShelf<N>| {
            if page.has_next_page() {
                page.page_number() + 1 == origin
            } else {
                origin == 1 || page.page_number() < origin
            }
        };
        let cursor = if let Panel::Search(_, cursor) = &mut self.panel {
            cursor.as_mut()
        } else {
            if let Some(i) =
                (shelf.focus() + 1..shelf.books().len()).find(|&i| matches(shelf, &self.flags, i))
            {
                shelf.focus_row(i);
                return self.close();
            }
            &mut *shelf
        };
        if !returns_to_origin(cursor) {
            let Ok(mut next) = cursor.next_window() else {
                return self.message("Scan failed");
            };
            let flags = self.read_flags(&next);
            if let Some(i) = (0..next.books().len()).find(|&i| matches(&next, &flags, i)) {
                next.focus_row(i);
                *shelf = next;
                self.flags = flags;
                return self.close();
            }
            if !returns_to_origin(&next) {
                self.panel = Panel::Search(kind, Box::new(next));
                return Change::Redraw;
            }
        }
        if let Some(i) = (0..shelf.focus()).find(|&i| matches(shelf, &self.flags, i)) {
            shelf.focus_row(i);
            return self.close();
        }
        self.message("No other match")
    }

    fn advance_overview(&mut self) -> Change {
        let Panel::Overview(scan) = &mut self.panel else {
            return Change::None;
        };
        match scan.advance(16) {
            Ok(false) => return Change::Redraw,
            Err(_) => return self.message("Scan failed"),
            Ok(true) => {}
        }
        self.panel = Panel::Info(
            "All books",
            details::overview(scan.overview(), scan.skipped()),
        );
        Change::Redraw
    }

    fn select(&mut self, item: Item, shelf: &mut EpubShelf<N>) -> Change {
        match item {
            Item::Next(kind) => return self.find(kind, shelf),
            Item::Overview => {
                let Ok(scan) = OverviewScan::open(&self.root) else {
                    return self.message("Scan failed");
                };
                self.panel = Panel::Overview(Box::new(scan));
                return self.advance_overview();
            }
            Item::Back => return self.close(),
            Item::Favourite | Item::Finished | Item::Statistics | Item::Sync => {}
        }
        let Some(id) = shelf.selected().and_then(|b| b.id) else {
            return self.message("No book ID");
        };
        if matches!(item, Item::Statistics) {
            self.panel = Panel::Info("Book details", details::lines(&self.root, id));
            return Change::Redraw;
        }
        if matches!(item, Item::Sync) {
            self.panel = Panel::Info("Sync info", sync::lines(&self.root, id, self.fat_progress));
            return Change::Redraw;
        }
        let flag = if matches!(item, Item::Favourite) {
            Flag::Favourite
        } else {
            Flag::Finished
        };
        match self.toggle(shelf, flag) {
            Ok(()) => self.close(),
            Err(message) => self.message(message),
        }
    }

    /// Only activate controls rendered by the current panel. A scan
    /// advances one bounded batch per deliberate tap on Continue.
    pub fn touch(
        &mut self,
        gesture: sinopia_core::touch::Gesture,
        frame: &Frame,
        shelf: &mut EpubShelf<N>,
    ) -> Change {
        let sinopia_core::touch::Gesture::Tap(x, y) = gesture else {
            return Change::None;
        };
        let hit = |count| sinopia_core::touch::list_row(frame, count, x, y);
        match &self.panel {
            Panel::Closed => Change::None,
            Panel::Menu(_, items) => match hit(items.len()) {
                Some(row) => self.select(items[row], shelf),
                None => Change::None,
            },
            Panel::Info(_, rows) if hit(rows.len() + 1) == Some(rows.len()) => self.close(),
            Panel::Info(..) => Change::None,
            Panel::Overview(_) | Panel::Search(..) => match hit(3) {
                Some(1) => self.command(Command::Select, shelf),
                Some(2) => self.close(),
                _ => Change::None,
            },
        }
    }

    pub fn command(&mut self, key: Command, shelf: &mut EpubShelf<N>) -> Change {
        match (&self.panel, key) {
            (Panel::Closed, _) => return Change::None,
            (_, Command::Back | Command::Menu) | (Panel::Info(..), Command::Select) => {
                return self.close();
            }
            (Panel::Overview(_), Command::Select) => return self.advance_overview(),
            (Panel::Search(kind, _), Command::Select) => return self.find(*kind, shelf),
            (Panel::Menu(i, items), Command::Up) if *i > 0 => {
                self.panel = Panel::Menu(i - 1, items)
            }
            (Panel::Menu(i, items), Command::Down) if i + 1 < items.len() => {
                self.panel = Panel::Menu(i + 1, items)
            }
            (Panel::Menu(i, items), Command::Select) => return self.select(items[*i], shelf),
            _ => return Change::None,
        }
        Change::Redraw
    }

    pub fn draw(&self, frame: &mut Frame, font: &[u8]) -> Result<(), TextError> {
        match &self.panel {
            Panel::Closed => Ok(()),
            Panel::Info(title, info) => {
                let mut rows: Vec<_> = info.iter().map(String::as_str).collect();
                rows.push("Back");
                draw_list(frame, font, title, &rows, rows.len() - 1)
            }
            Panel::Overview(scan) => draw_list(
                frame,
                font,
                "All books",
                &[
                    &format!("{} books so far", scan.overview().books),
                    "Continue",
                    "Back to cancel",
                ],
                1,
            ),
            Panel::Search(_, page) => draw_list(
                frame,
                font,
                "Searching",
                &[
                    &format!("Page {} checked", page.page_number()),
                    "Continue",
                    "Back to cancel",
                ],
                1,
            ),
            Panel::Menu(i, items) => {
                let flags = self.flags[self.selected].unwrap_or_default();
                let mut labels = [""; FULL.len()];
                for (label, item) in labels.iter_mut().zip(*items) {
                    *label = item.label(flags);
                }
                draw_list(frame, font, "Book actions", &labels[..items.len()], *i)
            }
        }
    }
}
