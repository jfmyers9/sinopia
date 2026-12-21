use super::{
    favourites::{self, Favourites},
    recent::Recent,
};
use sinopia_core::{BookId, Frame, Input};
use sinopia_storage::library::{Availability, Book, Folder, PagedSelection};
use std::{
    collections::HashSet,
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
    state: Option<PathBuf>,
    favourites: Favourites,
    pub filtered: bool,
    return_focus: Option<Selection>,
    // The desktop owns the sort/filter index. Navigation only needs its length.
    rows: Vec<usize>,
    navigation: PagedSelection,
    pub order: Order,
    pub scanning: bool,
    pub message: Option<String>,
    // A fresh list starts at the top of the final ordering unless the
    // user already interacted with the incremental results.
    moved: bool,
}

struct Selection {
    key: Option<String>,
    path: PathBuf,
}

impl Catalog {
    pub fn new(root: PathBuf, state: Option<PathBuf>) -> Self {
        let mut message = None;
        let favourites = state
            .as_deref()
            .map(Favourites::load)
            .transpose()
            .unwrap_or_else(|error| {
                eprintln!("sinopia: cannot load favourites: {error}");
                message = Some("Cannot load favourites".into());
                None
            })
            .unwrap_or_default();
        Self {
            folder: Folder::new(root),
            recent: Recent::load(state.clone()),
            state,
            favourites,
            filtered: false,
            return_focus: None,
            rows: Vec::new(),
            order: Order::Continue,
            navigation: PagedSelection::new(0, NonZeroUsize::new(PAGE).unwrap()),
            scanning: true,
            message,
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
        let index = self.navigation.selected()?;
        Some(&self.books()[self.rows[index]])
    }

    fn selection(&self) -> Option<Selection> {
        self.selected().map(|b| Selection {
            key: b
                .id
                .map(|id| id.to_string())
                .or_else(|| self.favourite_key(b).map(str::to_owned)),
            path: b.locations[0].clone(),
        })
    }

    pub fn page(&self) -> impl Iterator<Item = &Book<PathBuf>> {
        self.rows[self.navigation.visible()]
            .iter()
            .map(|&i| &self.books()[i])
    }

    pub fn navigation(&self) -> &PagedSelection {
        &self.navigation
    }

    pub fn is_recent(&self, book: &Book<PathBuf>) -> bool {
        self.recent.rank(book).is_some()
    }

    // A stamp is a display hint only. Opening and toggling always use
    // the reader's actual BookId, including on a renamed text file.
    fn favourite_key(&self, book: &Book<PathBuf>) -> Option<&str> {
        let hint = self
            .recent
            .text_hint(&book.locations[0], self.folder.library().is_empty());
        self.favourites.key(book.id, hint)
    }

    pub fn is_favourite(&self, book: &Book<PathBuf>) -> bool {
        self.favourite_key(book).is_some()
    }

    pub fn toggle_filter(&mut self) {
        self.message = None;
        self.moved = true;
        self.filtered = !self.filtered;
        let mut selected = self.selection();
        if self.filtered {
            if self.selected().is_some_and(|b| !self.is_favourite(b)) {
                self.return_focus = selected.take();
            }
        } else if let Some(original) = self.return_focus.take() {
            selected = Some(original);
        }
        self.reorder(selected, 0);
    }

    pub fn toggle_favourite(&mut self, frame: &Frame) {
        let Some(book) = self.selected() else { return };
        let (id, hint) = match favourites::identity(book, frame) {
            Ok(value) => value,
            Err(error) => {
                eprintln!("sinopia: cannot identify book: {error}");
                self.message = Some("Cannot identify book. R to rescan".into());
                return;
            }
        };
        let path = book.locations[0].clone();
        let Some(dir) = &self.state else {
            self.message = Some("No directory for favourites".into());
            return;
        };
        if let Err(error) = self.favourites.toggle(dir, id, hint.as_deref()) {
            eprintln!("sinopia: could not save favourites: {error}");
            self.message = Some("Favourite not saved. F to retry".into());
            return;
        }
        if let Some(hint) = hint {
            self.recent
                .remember_text(&path, hint, self.folder.library().is_empty());
        }
        self.message = None;
        self.moved = true;
        if self.filtered {
            // Removal selects the successor, or the preceding book at EOF.
            self.reorder(None, self.navigation.selected().unwrap_or(0));
            self.return_focus = self.rows.is_empty().then_some(Selection {
                key: Some(id.to_string()),
                path,
            });
        }
    }

    fn reorder(&mut self, selection: Option<Selection>, fallback: usize) {
        let books = self.books();
        // A rescan can retain the old, identified text row as missing
        // until its newly named copy is opened and resolved by the reader.
        let live_text: HashSet<_> = books
            .iter()
            .filter(|b| b.availability == Availability::Unchecked)
            .filter_map(|b| self.favourite_key(b))
            .collect();
        let mut rows: Vec<_> = (0..books.len())
            .filter(|&i| {
                books[i].availability != Availability::Missing
                    || !self
                        .favourite_key(&books[i])
                        .is_some_and(|key| live_text.contains(key))
            })
            .filter(|&i| !self.filtered || self.is_favourite(&books[i]))
            .collect();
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
                .key
                .and_then(|key| {
                    rows.iter().position(|&i| {
                        books[i].id.map_or_else(
                            || self.favourite_key(&books[i]) == Some(&key),
                            |id| id.to_string() == key,
                        )
                    })
                })
                .or_else(|| {
                    rows.iter()
                        .position(|&i| books[i].locations.contains(&selected.path))
                })
        });
        self.navigation
            .restore(rows.len(), focus.unwrap_or(fallback));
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
                    self.recent.observe(
                        &preview.page(0, preview.len())[seen..],
                        self.favourites.has_text(),
                    );
                }
                // Previews append in discovery order. A rescan leaves the
                // complete, navigable list in place until it commits.
                if self.folder.library().is_empty() {
                    for i in seen..self.books().len() {
                        if !self.filtered || self.is_favourite(&self.books()[i]) {
                            self.rows.push(i);
                        }
                    }
                    self.navigation.resize(self.rows.len());
                }
                return true;
            }
            Ok(true) => {
                // The last batch is already sorted into the committed index.
                // Only its previously unseen text paths still need a stamp.
                let library = self.folder.library();
                self.recent
                    .observe(library.page(0, library.len()), self.favourites.has_text());
                self.recent.commit_scan();
            }
            Err(error) => {
                self.recent.cancel_scan();
                eprintln!("sinopia: library scan failed: {error}");
                self.message = Some("Scan failed. R to retry".into());
            }
        }
        self.scanning = false;
        self.reorder(selected, 0);
        true
    }

    pub fn rescan(&mut self) {
        self.folder.cancel();
        self.recent.cancel_scan();
        self.rows.truncate(self.folder.library().len());
        self.navigation.resize(self.rows.len());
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
        self.reorder(self.selection(), 0);
    }

    pub fn step(&mut self, input: Input) -> bool {
        let changed = self.navigation.step(input);
        self.after_move(changed)
    }

    pub fn turn_page(&mut self, input: Input) -> bool {
        let changed = self.navigation.turn_page(input);
        self.after_move(changed)
    }

    fn after_move(&mut self, changed: bool) -> bool {
        self.moved = true;
        if changed {
            self.return_focus = None;
        }
        let cleared = self.message.take().is_some();
        changed || cleared
    }

    pub fn opened(&mut self, path: &Path, id: BookId) {
        self.return_focus = None;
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
        self.reorder(
            Some(Selection {
                key: Some(id.to_string()),
                path: path.to_owned(),
            }),
            0,
        );
    }
}
