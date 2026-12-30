mod query;
mod resume;
#[cfg(test)]
mod tests;
use super::{
    collections::{Collection, Collections},
    marks::{self, Mark, Marks},
    recent::Recent,
    search::Search,
    sources::{Edit, Sources},
};
use sinopia_core::{BookId, Frame, Input};
use sinopia_storage::library::{Availability, Book, Folder, PagedSelection, search};
use sinopia_storage::library::{marks::Marks as BookMarks, views::Filter};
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
    root: PathBuf,
    folder: Folder,
    pub sources: Sources,
    recent: Recent,
    progress: Option<(PathBuf, Option<PathBuf>)>,
    lookup: Option<resume::Lookup>,
    saved: Option<resume::Saved>,
    state: Option<PathBuf>,
    favourites: Marks,
    finished: Marks,
    collections: Collections,
    active_collection: Option<usize>,
    pub continue_only: bool,
    pub favourites_only: bool,
    pub finished_only: bool,
    pub search: Search,
    return_focus: Option<Selection>,
    query: Option<query::Query>,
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

/// A grouped local book can have several KOReader fingerprints. Keep every
/// EPUB path and label it from the first folder component that differs.
/// Derive the shared prefix once, without canonicalizing or reading files.
pub(in crate::library) fn epub_copies(
    book: &Book<PathBuf>,
) -> impl Iterator<Item = (&PathBuf, String)> {
    let paths = book.locations.iter().filter(|p| {
        p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
    });
    let mut iter = paths.clone();
    let first = iter
        .next()
        .and_then(|path| path.parent())
        .unwrap_or(Path::new(""));
    let mut shared = first.components().count();
    let mut count = 1;
    for path in iter {
        count += 1;
        shared = first
            .components()
            .take(shared)
            .zip(path.components())
            .take_while(|(a, b)| a == b)
            .count();
    }
    paths.enumerate().map(move |(i, path)| {
        if count == 1 {
            return (path, book.title.clone());
        }
        let mut parts = path.components();
        if shared != 0 {
            parts.nth(shared - 1);
        }
        let name = parts.as_path().to_string_lossy();
        let mut title = format!("{}/{count} · ", i + 1);
        let limit = 128 - title.len();
        title.extend(
            name.chars()
                .chain(" · ".chars())
                .chain(book.title.chars())
                .filter(|c| !c.is_control())
                .take(limit),
        );
        (path, title)
    })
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
        let collections = state.as_deref().map_or_else(Collections::default, |dir| {
            Collections::load(dir).unwrap_or_else(|err| {
                message = Some(err.into());
                Collections::default()
            })
        });
        // An explicitly chosen alias may point to a library. Child
        // symlinks remain outside the scanner's scope.
        let root = if root.is_symlink() {
            root.canonicalize().unwrap_or(root)
        } else {
            std::path::absolute(&root).unwrap_or(root)
        };
        let sources = Sources::load(state.as_deref(), &root).unwrap_or_else(|_| {
            message = Some("Cannot load watched folders".into());
            Sources::default()
        });
        let mut folder = Folder::new(root.clone());
        folder.configure(sources.folders.clone(), sources.recursive);
        let recent = Recent::load(state.clone());
        if let Some(error) = recent.history_error() {
            message.get_or_insert_with(|| error.to_owned());
        }
        Self {
            root,
            folder,
            sources,
            recent,
            #[cfg(not(test))]
            progress: crate::progress::progress_dirs(),
            #[cfg(test)]
            progress: None,
            lookup: None,
            saved: None,
            state,
            favourites,
            finished,
            collections,
            active_collection: None,
            continue_only: false,
            favourites_only: false,
            finished_only: false,
            search: Search::default(),
            ordered: Vec::new(),
            return_focus: None,
            query: None,
            rows: Vec::new(),
            order: Order::Continue,
            navigation: PagedSelection::new(0, NonZeroUsize::new(PAGE).unwrap()),
            scanning: true,
            message,
            moved: false,
        }
    }

    pub fn edit_sources(&mut self, edit: Edit) -> Result<(), &'static str> {
        self.sources = self
            .sources
            .edited(edit, self.state.as_deref(), &self.root)?;
        self.rescan();
        self.folder
            .configure(self.sources.folders.clone(), self.sources.recursive);
        Ok(())
    }

    pub fn changed_on_disk(&mut self) -> bool {
        !self.scanning && self.folder.poll_changes(NonZeroUsize::new(32).unwrap())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    #[cfg(feature = "networking")]
    pub fn epub_books(&self) -> Vec<(PathBuf, String, Option<BookId>)> {
        let selected = self.selected();
        selected
            .into_iter()
            .chain(
                self.books()
                    .iter()
                    .filter(|book| !selected.is_some_and(|current| std::ptr::eq(current, *book))),
            )
            .filter(|book| {
                !matches!(
                    book.availability,
                    Availability::Missing | Availability::Unreadable(_)
                )
            })
            .flat_map(|book| epub_copies(book).map(|(path, label)| (path.clone(), label, book.id)))
            .collect()
    }

    pub(super) fn books(&self) -> &[Book<PathBuf>] {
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

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn set_page_size(&mut self, size: usize) {
        let selected = self.navigation.selected().unwrap_or(0);
        self.navigation = PagedSelection::new(
            self.len(),
            NonZeroUsize::new(size).unwrap_or(NonZeroUsize::MIN),
        );
        self.navigation.restore(self.len(), selected);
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
        self.recent.rank(book, self.hint(book)).is_some()
    }

    fn continue_rank(&self, book: &Book<PathBuf>) -> Option<usize> {
        self.recent
            .continue_rank(book, self.hint(book))
            .or_else(|| {
                self.saved
                    .as_ref()?
                    .contains(book)
                    .then_some(usize::MAX - 1)
            })
    }

    pub fn book_marks(&self, book: &Book<PathBuf>) -> BookMarks {
        BookMarks {
            favourite: self.is_favourite(book),
            finished: self.is_finished(book),
        }
    }

    pub fn resumable(&self, book: &Book<PathBuf>) -> bool {
        matches!(
            book.availability,
            Availability::Available | Availability::Unchecked
        ) && self.continue_rank(book).is_some()
    }

    pub fn toggle_continue(&mut self) {
        self.continue_only = !self.continue_only;
        self.refilter();
    }

    pub fn clear_filters(&mut self) {
        self.active_collection = None;
        self.continue_only = false;
        self.favourites_only = false;
        self.finished_only = false;
        self.search = Search::default();
        self.refilter();
    }

    pub fn collections(&self) -> &[Collection] {
        self.collections.entries()
    }

    pub fn active_collection(&self) -> Option<usize> {
        self.active_collection
    }

    pub fn set_collection(&mut self, index: Option<usize>) {
        self.active_collection = index.filter(|&i| i < self.collections().len());
        self.refilter();
    }

    pub fn in_collection(&self, index: usize, book: &Book<PathBuf>) -> bool {
        let Some(collection) = self.collections().get(index) else {
            return false;
        };
        book.id
            .or_else(|| BookId::from_key(self.collections.key(self.hint(book))?))
            .is_some_and(|id| collection.contains(id))
    }

    fn collection_member(&self, frame: &Frame) -> Result<(BookId, Option<String>), &'static str> {
        let book = self.selected().ok_or("Select a book first")?;
        marks::identity(book, frame).map_err(|_| "Cannot identify book. R to rescan")
    }

    fn remember_member(&mut self, hint: Option<String>) {
        if let Some(hint) = hint
            && let Some(book) = self.selected()
        {
            let path = book.locations[0].clone();
            self.recent
                .remember_text(&path, hint, self.folder.library().is_empty());
        }
        self.message = None;
        self.moved = true;
    }

    pub fn create_collection(
        &mut self,
        name: &str,
        add_selected: bool,
        frame: &Frame,
    ) -> Result<usize, &'static str> {
        let member = add_selected
            .then(|| self.collection_member(frame))
            .transpose()?;
        let index = self.collections.edit(self.state.as_deref(), |next| {
            let index = next.create(name)?;
            if let Some((id, hint)) = &member {
                next.toggle(index, *id, hint.as_deref())?;
            }
            Ok(index)
        })?;
        self.remember_member(member.and_then(|(_, hint)| hint));
        Ok(index)
    }

    pub fn rename_collection(&mut self, index: usize, name: &str) -> Result<(), &'static str> {
        self.collections
            .edit(self.state.as_deref(), |next| next.rename(index, name))?;
        self.message = None;
        Ok(())
    }

    pub fn delete_collection(&mut self, index: usize) -> Result<(), &'static str> {
        self.collections
            .edit(self.state.as_deref(), |next| next.delete(index))?;
        self.message = None;
        if let Some(active) = self.active_collection {
            if active == index {
                self.set_collection(None);
            } else if active > index {
                self.active_collection = Some(active - 1);
            }
        }
        Ok(())
    }

    pub fn toggle_collection(&mut self, index: usize, frame: &Frame) -> Result<bool, &'static str> {
        let (id, hint) = self.collection_member(frame)?;
        let path = self.selected().ok_or("Select a book first")?.locations[0].clone();
        let added = self.collections.edit(self.state.as_deref(), |next| {
            next.toggle(index, id, hint.as_deref())
        })?;
        self.remember_member(hint);
        if self.active_collection == Some(index) {
            self.refocus_after_removal(id, path);
        }
        Ok(added)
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
            .or_else(|| self.collections.key(hint))
    }

    pub fn is_favourite(&self, book: &Book<PathBuf>) -> bool {
        self.favourites.key(book.id, self.hint(book)).is_some()
    }

    pub fn is_finished(&self, book: &Book<PathBuf>) -> bool {
        self.finished.key(book.id, self.hint(book)).is_some()
    }

    fn in_filters(&self, book: &Book<PathBuf>) -> bool {
        if self
            .active_collection
            .is_some_and(|i| !self.in_collection(i, book))
        {
            return false;
        }
        if !(self.favourites_only || self.finished_only || self.continue_only) {
            return true;
        }
        let marks = self.book_marks(book);
        (!self.favourites_only || Filter::Favourites.matches(marks, false))
            && (!self.finished_only || Filter::Finished.matches(marks, false))
            && (!self.continue_only || Filter::Continue.matches(marks, self.resumable(book)))
    }

    fn matches(&self, book: &Book<PathBuf>) -> bool {
        self.in_filters(book)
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
        if !self.continue_only {
            self.lookup = None;
        }
        self.message = if self.continue_only {
            self.saved
                .as_ref()
                .and_then(|s| s.warning)
                .map(str::to_owned)
        } else {
            None
        };
        self.moved = true;
        let wanted = self
            .return_focus
            .take()
            .or_else(|| self.query.take().and_then(|query| query.wanted))
            .or_else(|| self.selection());
        self.filter_rows(wanted, 0, true);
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
                self.finished_only || self.continue_only,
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
            self.refocus_after_removal(id, path);
        }
        if matches!(mark, Mark::Finished) && self.order == Order::Continue {
            self.reorder(self.selection());
        }
    }

    fn refocus_after_removal(&mut self, id: BookId, path: PathBuf) {
        // Removal selects the successor, or the preceding book at EOF.
        self.filter_rows(None, self.navigation.selected().unwrap_or(0), false);
        self.return_focus = self.rows.is_empty().then_some(Selection {
            key: Some(id.to_string()),
            path,
        });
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
                    || !books[i]
                        .id
                        .is_some_and(|id| live_text.contains(id.to_string().as_str()))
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
                    if self.is_finished(book) {
                        usize::MAX
                    } else {
                        self.continue_rank(book).unwrap_or(usize::MAX)
                    },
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
        self.filter_rows(selection, 0, false);
    }

    #[cfg(test)]
    pub(super) fn set_progress_dir(&mut self, dir: PathBuf) {
        self.progress = Some((dir, None));
    }

    pub fn pending_work(&self) -> bool {
        self.searching() || self.lookup.as_ref().is_some_and(resume::Lookup::working)
    }

    fn check_saved(&mut self) -> bool {
        let Some(dirs) = &self.progress else {
            return false;
        };
        if !self.continue_only || self.saved.is_some() {
            return false;
        }
        let was_working = self.pending_work();
        let mut lookup = self.lookup.take().unwrap_or_default();
        let changed = self.message.is_none();
        self.message
            .get_or_insert_with(|| resume::LOADING.to_owned());
        let saved = match lookup.advance(self, dirs) {
            Ok(None) => {
                self.lookup = Some(lookup);
                return changed || !was_working;
            }
            Ok(Some(saved)) => saved,
            Err(warning) => resume::Saved {
                warning: Some(warning),
                ..Default::default()
            },
        };
        if self.message.as_deref() == Some(resume::LOADING) {
            self.message = saved.warning.map(str::to_owned);
        }
        self.saved = Some(saved);
        let wanted = self.return_focus.take().or_else(|| self.selection());
        self.reorder(wanted);
        true
    }

    pub fn advance(&mut self) -> bool {
        if self.searching() {
            self.filter_more();
            return true;
        }
        if !self.scanning {
            return self.check_saved();
        }
        let selected = if self.moved { self.selection() } else { None };
        let seen = self.folder.preview().map_or(0, |p| p.len());
        match self.folder.advance(BATCH) {
            Ok(false) => {
                if let Some(preview) = self.folder.preview() {
                    self.recent.observe(
                        &preview.page(0, preview.len())[seen..],
                        self.favourites.has_text()
                            || self.finished.has_text()
                            || self.collections.has_text(),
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
                    self.favourites.has_text()
                        || self.finished.has_text()
                        || self.collections.has_text(),
                );
                self.recent.commit_scan();
                self.saved = None;
            }
            Err(error) => {
                self.recent.cancel_scan();
                eprintln!("sinopia: library scan failed: {error}");
                self.message = Some(if error.kind() == std::io::ErrorKind::QuotaExceeded {
                    error.to_string()
                } else {
                    "Scan failed. R to retry".into()
                });
            }
        }
        self.scanning = false;
        self.reorder(selected);
        true
    }

    pub fn rescan(&mut self) {
        self.lookup = None;
        self.query = None;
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
            if let Some(query) = &mut self.query {
                query.wanted = None;
                query.path_match = None;
                query.fallback = self.navigation.selected().unwrap_or(0);
            }
            self.return_focus = None;
        }
        let cleared = self.message.take().is_some();
        changed || cleared
    }

    pub fn opened(&mut self, path: &Path, id: BookId) {
        self.lookup = None;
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
