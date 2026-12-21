//! Shared actions over a five-file shelf. Read storage on input, never on paint.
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

type Shelf = EpubShelf<5>;
type Flags = [Option<Marks>; 5];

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

#[derive(Default)]
enum Panel {
    #[default]
    Closed,
    Menu(usize),
    Info(&'static str, Vec<String>),
    Search(Find, Box<Shelf>),
    Overview(Box<OverviewScan>),
}

/// Empty hosts can use Default to disable actions until storage is mounted.
#[derive(Default)]
pub struct Actions {
    root: PathBuf,
    fat_progress: bool,
    panel: Panel,
    flags: Flags,
    selected: usize,
}

impl Actions {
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

    fn read_flags(&self, shelf: &Shelf) -> Flags {
        std::array::from_fn(|i| marks::load(&self.root, shelf.books().get(i)?.id?).ok())
    }

    /// Call on shelf creation and page changes.
    pub fn refresh(&mut self, shelf: &Shelf) {
        if !self.root.as_os_str().is_empty() {
            self.flags = self.read_flags(shelf);
        }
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

    pub fn open(&mut self, shelf: &Shelf) -> Change {
        if self.root.as_os_str().is_empty() || shelf.selected().is_none() || self.active() {
            return Change::None;
        }
        self.selected = shelf.focus();
        self.panel = Panel::Menu(0);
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
    fn find(&mut self, kind: Find, shelf: &mut Shelf) -> Change {
        let current = shelf.selected().and_then(|book| book.id);
        let matches = |page: &Shelf, flags: &Flags, i: usize| {
            page.books()[i].id != current && flags[i].is_some_and(|f| kind.matches(f))
        };
        let origin = shelf.page_number();
        // A directory that shrinks during the scan can lose the original
        // window. After wrapping, never restart a second time.
        let returns_to_origin = |page: &Shelf| {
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

    fn select(&mut self, i: usize, shelf: &mut Shelf) -> Change {
        match i {
            3 => return self.find(Find::Favourite, shelf),
            4 => return self.find(Find::Finished, shelf),
            5 => return self.find(Find::Unfinished, shelf),
            6 => {
                let Ok(scan) = OverviewScan::open(&self.root) else {
                    return self.message("Scan failed");
                };
                self.panel = Panel::Overview(Box::new(scan));
                return self.advance_overview();
            }
            8 => return self.close(),
            _ => {}
        }
        let Some(id) = shelf.selected().and_then(|b| b.id) else {
            return self.message("No book ID");
        };
        if i == 2 {
            self.panel = Panel::Info("Book details", details::lines(&self.root, id));
            return Change::Redraw;
        }
        if i == 7 {
            self.panel = Panel::Info("Sync info", sync::lines(&self.root, id, self.fat_progress));
            return Change::Redraw;
        }
        let Ok(mut flags) = marks::load(&self.root, id) else {
            return self.message("Read failed");
        };
        if i == 0 {
            flags.favourite = !flags.favourite;
        } else {
            flags.finished = !flags.finished;
        }
        if marks::save(&self.root, id, flags).is_err() {
            return self.message("Save failed");
        }
        self.flags[self.selected] = Some(flags);
        self.close()
    }

    /// Only activate controls rendered by the current panel. A scan
    /// advances one bounded batch per deliberate tap on Continue.
    pub fn touch(
        &mut self,
        gesture: sinopia_core::touch::Gesture,
        frame: &Frame,
        shelf: &mut Shelf,
    ) -> Change {
        let sinopia_core::touch::Gesture::Tap(x, y) = gesture else {
            return Change::None;
        };
        let hit = |count| sinopia_core::touch::list_row(frame, count, x, y);
        match &self.panel {
            Panel::Closed => Change::None,
            Panel::Menu(_) => match hit(9) {
                Some(row) => self.select(row, shelf),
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

    pub fn command(&mut self, key: Command, shelf: &mut Shelf) -> Change {
        match (&self.panel, key) {
            (Panel::Closed, _) => return Change::None,
            (_, Command::Back | Command::Menu) | (Panel::Info(..), Command::Select) => {
                return self.close();
            }
            (Panel::Overview(_), Command::Select) => return self.advance_overview(),
            (Panel::Search(kind, _), Command::Select) => return self.find(*kind, shelf),
            (Panel::Menu(i), Command::Up) if *i > 0 => self.panel = Panel::Menu(i - 1),
            (Panel::Menu(i), Command::Down) if *i < 8 => self.panel = Panel::Menu(i + 1),
            (Panel::Menu(i), Command::Select) => return self.select(*i, shelf),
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
            Panel::Menu(i) => {
                let flags = self.flags[self.selected].unwrap_or_default();
                draw_list(
                    frame,
                    font,
                    "Book actions",
                    &[
                        if flags.favourite {
                            "Unfavourite"
                        } else {
                            "Favourite"
                        },
                        if flags.finished {
                            "Undo finished"
                        } else {
                            "Mark finished"
                        },
                        "Statistics",
                        "Next favourite",
                        "Next finished",
                        "Next unfinished",
                        "All books",
                        "Sync info",
                        "Back",
                    ],
                    *i,
                )
            }
        }
    }
}
