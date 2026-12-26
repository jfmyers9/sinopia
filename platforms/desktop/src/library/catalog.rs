use super::{
    marks::{self, Mark, Marks},
    recent::Recent,
    search::Search,
};
use sinopia_core::{BookId, Frame, Input};
use sinopia_storage::library::{Availability, Book, Folder, PagedSelection, search};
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
    #[cfg(any(feature = "networking", target_os = "macos"))]
    root: PathBuf,
    folder: Folder,
    recent: Recent,
    state: Option<PathBuf>,
    favourites: Marks,
    finished: Marks,
    pub favourites_only: bool,
    pub finished_only: bool,
    pub search: Search,
    return_focus: Option<Selection>,
    // The desktop owns the sort/filter index. Navigation only needs its length.
    // Search edits filter this order without sorting or accessing the disk.
    ordered: Vec<usize>,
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
        let mut load = |mark, label| {
            let Some(dir) = state.as_deref() else {
                return Marks::default();
            };
            Marks::load(dir, mark).unwrap_or_else(|error| {
                eprintln!("sinopia: cannot load {label}: {error}");
                message = Some(format!("Cannot load {label}"));
                Marks::default()
            })
        };
        let favourites = load(Mark::Favourite, "favourites");
        let finished = load(Mark::Finished, "finished books");
        Self {
            #[cfg(any(feature = "networking", target_os = "macos"))]
            root: root.clone(),
            folder: Folder::new(root),
            recent: Recent::load(state.clone()),
            state,
            favourites,
            finished,
            favourites_only: false,
            finished_only: false,
            search: Search::default(),
            ordered: Vec::new(),
            return_focus: None,
            rows: Vec::new(),
            order: Order::Continue,
            navigation: PagedSelection::new(0, NonZeroUsize::new(PAGE).unwrap()),
            scanning: true,
            message,
            moved: false,
        }
    }

    #[cfg(any(feature = "networking", target_os = "macos"))]
    pub fn root(&self) -> &Path {
        &self.root
    }

    #[cfg(feature = "networking")]
    pub fn epub_books(&self) -> Vec<(PathBuf, String, Option<BookId>)> {
        let mut out = Vec::new();
        let selected_path = self.selected().and_then(|b| {
            b.locations
                .iter()
                .find(|p| {
                    p.extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("epub"))
                })
                .cloned()
        });
        for book in self.books() {
            if matches!(
                book.availability,
                Availability::Missing | Availability::Unreadable(_)
            ) {
                continue;
            }
            if let Some(path) = book.locations.iter().find(|p| {
                p.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("epub"))
            }) {
                out.push((path.clone(), book.title.clone(), book.id));
            }
        }
        if let Some(preferred) = selected_path
            && let Some(pos) = out.iter().position(|(p, _, _)| p == &preferred)
            && pos > 0
        {
            let chosen = out.remove(pos);
            out.insert(0, chosen);
        }
        out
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
                .or_else(|| self.mark_key(b).map(str::to_owned)),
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

    pub fn focus_row(&mut self, row: usize) -> bool {
        let Some(index) = self.navigation.visible().nth(row) else {
            return false;
        };
        let changed = self.navigation.selected() != Some(index);
        self.navigation.restore(self.rows.len(), index);
        self.after_move(changed);
        true
    }

    pub fn is_recent(&self, book: &Book<PathBuf>) -> bool {
        self.recent.rank(book).is_some()
    }

    // A stamp is a display hint only. Opening and toggling always use
    // the reader's actual BookId, including on a renamed text file.
    fn hint(&self, book: &Book<PathBuf>) -> Option<&str> {
        self.recent
            .text_hint(&book.locations[0], self.folder.library().is_empty())
    }

    fn mark_key(&self, book: &Book<PathBuf>) -> Option<&str> {
        let hint = self.hint(book);
        self.favourites
            .key(book.id, hint)
            .or_else(|| self.finished.key(book.id, hint))
    }

    pub fn is_favourite(&self, book: &Book<PathBuf>) -> bool {
        self.favourites.key(book.id, self.hint(book)).is_some()
    }

    pub fn is_finished(&self, book: &Book<PathBuf>) -> bool {
        self.finished.key(book.id, self.hint(book)).is_some()
    }

    fn matches(&self, book: &Book<PathBuf>) -> bool {
        (!self.favourites_only || self.is_favourite(book))
            && (!self.finished_only || self.is_finished(book))
            && (self.search.query().is_empty()
                || book.locations.iter().any(|path| {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    search::matches(self.search.query(), &book.title, &book.author, &name)
                }))
    }

    pub fn toggle_filter(&mut self, mark: Mark) {
        match mark {
            Mark::Favourite => self.favourites_only = !self.favourites_only,
            Mark::Finished => self.finished_only = !self.finished_only,
        }
        self.refilter();
    }

    pub fn refilter(&mut self) {
        self.message = None;
        self.moved = true;
        let wanted = self.return_focus.take().or_else(|| self.selection());
        if !self.filter_rows(wanted.as_ref(), 0) {
            self.return_focus = wanted;
        }
    }

    pub fn toggle_mark(&mut self, mark: Mark, frame: &Frame) {
        let Some(book) = self.selected() else { return };
        let (id, hint) = match marks::identity(book, frame) {
            Ok(value) => value,
            Err(error) => {
                eprintln!("sinopia: cannot identify book: {error}");
                self.message = Some("Cannot identify book. R to rescan".into());
                return;
            }
        };
        let path = book.locations[0].clone();
        let Some(dir) = &self.state else {
            self.message = Some("No library state directory".into());
            return;
        };
        let (set, filtered, retry) = match mark {
            Mark::Favourite => (
                &mut self.favourites,
                self.favourites_only,
                "Favourite not saved. F to retry",
            ),
            Mark::Finished => (
                &mut self.finished,
                self.finished_only,
                "Finished not saved. X to retry",
            ),
        };
        if let Err(error) = set.toggle(dir, mark, id, hint.as_deref()) {
            eprintln!("sinopia: {retry}: {error}");
            self.message = Some(retry.into());
            return;
        }
        if let Some(hint) = hint {
            self.recent
                .remember_text(&path, hint, self.folder.library().is_empty());
        }
        self.message = None;
        self.moved = true;
        if filtered {
            // Removal selects the successor, or the preceding book at EOF.
            self.filter_rows(None, self.navigation.selected().unwrap_or(0));
            self.return_focus = self.rows.is_empty().then_some(Selection {
                key: Some(id.to_string()),
                path,
            });
        }
    }

    fn reorder(&mut self, selection: Option<Selection>) {
        let books = self.books();
        // A rescan can retain the old, identified text row as missing
        // until its newly named copy is opened and resolved by the reader.
        let live_text: HashSet<_> = books
            .iter()
            .filter(|b| b.availability == Availability::Unchecked)
            .filter_map(|b| self.mark_key(b))
            .collect();
        let mut rows: Vec<_> = (0..books.len())
            .filter(|&i| {
                books[i].availability != Availability::Missing
                    || !self
                        .mark_key(&books[i])
                        .is_some_and(|key| live_text.contains(key))
            })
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
        self.ordered = rows;
        self.filter_rows(selection.as_ref(), 0);
    }

    fn filter_rows(&mut self, selection: Option<&Selection>, fallback: usize) -> bool {
        let mut rows = std::mem::take(&mut self.rows);
        let books = self.books();
        rows.clear();
        rows.extend(
            self.ordered
                .iter()
                .copied()
                .filter(|&i| self.matches(&books[i])),
        );
        let focus = selection.and_then(|selected| {
            selected
                .key
                .as_deref()
                .and_then(|key| {
                    rows.iter().position(|&i| {
                        books[i].id.map_or_else(
                            || self.mark_key(&books[i]) == Some(key),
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
        focus.is_some()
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
                        self.favourites.has_text() || self.finished.has_text(),
                    );
                }
                // Previews append in discovery order. A rescan leaves the
                // complete, navigable list in place until it commits.
                if self.folder.library().is_empty() {
                    for i in seen..self.books().len() {
                        self.ordered.push(i);
                        if self.matches(&self.books()[i]) {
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
                self.recent.observe(
                    library.page(0, library.len()),
                    self.favourites.has_text() || self.finished.has_text(),
                );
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
        self.ordered.truncate(self.folder.library().len());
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
        self.reorder(self.selection());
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
        self.reorder(Some(Selection {
            key: Some(id.to_string()),
            path: path.to_owned(),
        }));
    }
}
