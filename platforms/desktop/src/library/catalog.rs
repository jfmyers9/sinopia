use super::recent::Recent;
use sinopia_core::{BookId, Input};
use sinopia_storage::library::{Availability, Book, Folder};
use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
};

pub const PAGE: usize = 5;
const BATCH: NonZeroUsize = NonZeroUsize::new(8).unwrap();

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Continue,
    Title,
    Author,
}

impl Order {
    pub fn label(self) -> &'static str {
        match self {
            Self::Continue => "Continue Reading",
            Self::Title => "By title",
            Self::Author => "By author",
        }
    }
}

pub struct Catalog {
    folder: Folder,
    recent: Recent,
    rows: Vec<usize>,
    pub order: Order,
    pub focus: usize,
    pub scanning: bool,
    pub message: Option<String>,
    // A fresh list starts at the top of the final ordering unless the
    // user already interacted with the incremental results.
    moved: bool,
}

struct Selection {
    id: Option<BookId>,
    path: PathBuf,
}

impl Catalog {
    pub fn new(root: PathBuf, recent: Recent) -> Self {
        Self {
            folder: Folder::new(root),
            recent,
            rows: Vec::new(),
            order: Order::Continue,
            focus: 0,
            scanning: true,
            message: None,
            moved: false,
        }
    }

    fn books(&self) -> &[Book<PathBuf>] {
        let committed = self.folder.library();
        let library = if committed.is_empty() {
            self.folder.preview().unwrap_or(committed)
        } else {
            committed
        };
        library.page(0, library.len())
    }

    pub fn selected(&self) -> Option<&Book<PathBuf>> {
        self.rows.get(self.focus).map(|&i| &self.books()[i])
    }

    fn selection(&self) -> Option<Selection> {
        self.selected().map(|b| Selection {
            id: b.id,
            path: b.locations[0].clone(),
        })
    }

    pub fn page(&self) -> impl Iterator<Item = &Book<PathBuf>> {
        let first = self.focus / PAGE * PAGE;
        self.rows[first..]
            .iter()
            .take(PAGE)
            .map(|&i| &self.books()[i])
    }

    pub fn pages(&self) -> usize {
        self.rows.len().div_ceil(PAGE).max(1)
    }

    pub fn is_recent(&self, book: &Book<PathBuf>) -> bool {
        self.recent.rank(book).is_some()
    }

    fn reorder(&mut self, selection: Option<Selection>) {
        let books = self.books();
        let mut rows: Vec<_> = (0..books.len()).collect();
        match self.order {
            Order::Continue => rows.sort_by_cached_key(|&i| {
                let book = &books[i];
                let unavailable = matches!(
                    book.availability,
                    Availability::Unreadable(_) | Availability::Missing
                );
                (
                    unavailable,
                    self.recent.rank(book).unwrap_or(usize::MAX),
                    book.title.to_lowercase(),
                )
            }),
            Order::Title => rows.sort_by_cached_key(|&i| books[i].title.to_lowercase()),
            Order::Author => rows.sort_by_cached_key(|&i| {
                let book = &books[i];
                (
                    book.author.is_empty(),
                    book.author.to_lowercase(),
                    book.title.to_lowercase(),
                )
            }),
        }
        let focus = selection.and_then(|selected| {
            selected
                .id
                .and_then(|id| rows.iter().position(|&i| books[i].id == Some(id)))
                .or_else(|| {
                    rows.iter()
                        .position(|&i| books[i].locations.contains(&selected.path))
                })
        });
        self.focus = focus.unwrap_or(0);
        self.rows = rows;
    }

    pub fn advance(&mut self) -> bool {
        if !self.scanning {
            return false;
        }
        let selected = if self.moved { self.selection() } else { None };
        let seen = self.folder.preview().map_or(0, |p| p.len());
        match self.folder.advance(BATCH) {
            Ok(false) => {
                if let Some(preview) = self.folder.preview() {
                    self.recent.observe(&preview.page(0, preview.len())[seen..]);
                }
                // Previews append in discovery order. A rescan leaves the
                // complete, navigable list in place until it commits.
                self.rows.extend(self.rows.len()..self.books().len());
                return true;
            }
            Ok(true) => {
                // The last batch is already sorted into the committed index.
                // Only its previously unseen text paths still need a stamp.
                let library = self.folder.library();
                self.recent.observe(library.page(0, library.len()));
                self.recent.commit_scan();
            }
            Err(error) => {
                self.recent.cancel_scan();
                eprintln!("sinopia: library scan failed: {error}");
                self.message = Some("Scan failed. R to retry".into());
            }
        }
        self.scanning = false;
        self.reorder(selected);
        true
    }

    pub fn rescan(&mut self) {
        self.folder.cancel();
        self.recent.cancel_scan();
        self.rows.truncate(self.folder.library().len());
        if self.rows.is_empty() {
            self.focus = 0;
        }
        self.moved = self.selected().is_some();
        self.scanning = true;
        self.message = None;
    }

    pub fn cycle(&mut self) {
        self.order = match self.order {
            Order::Continue => Order::Title,
            Order::Title => Order::Author,
            Order::Author => Order::Continue,
        };
        self.moved = true;
        self.reorder(self.selection());
    }

    pub fn step(&mut self, input: Input, count: usize) -> bool {
        let previous = self.focus;
        self.focus = match input {
            Input::Previous => self.focus.saturating_sub(count),
            Input::Next => (self.focus + count).min(self.rows.len().saturating_sub(1)),
        };
        self.moved = true;
        let cleared = self.message.take().is_some();
        previous != self.focus || cleared
    }

    pub fn opened(&mut self, path: &Path, id: BookId) {
        let text = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("txt"));
        if text {
            self.folder
                .library_mut()
                .resolve_text(&path.to_owned(), Ok(id));
        }
        self.message = self
            .recent
            .opened(id, text.then_some(path))
            .err()
            .map(|error| {
                eprintln!("sinopia: could not save recent books: {error}");
                "Recent order unsaved".into()
            });
        self.moved = true;
        self.reorder(Some(Selection {
            id: Some(id),
            path: path.to_owned(),
        }));
    }
}
