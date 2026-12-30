//! Rebuildable, in-memory index for one collection. Locations belong to
//! the host. Only a reader's BookId is suitable for looking up progress.
use alloc::{
    collections::{BTreeMap, BTreeSet},
    string::String,
    vec,
    vec::Vec,
};
use sinopia_core::{BookId, Publication};

#[cfg(feature = "filesystem")]
pub mod marks;
pub mod search;
mod selection;
pub use selection::PagedSelection;

#[cfg(feature = "filesystem")]
mod folder;
#[cfg(feature = "filesystem")]
pub use folder::Folder;
#[cfg(feature = "filesystem")]
mod shelf;
#[cfg(feature = "filesystem")]
pub use shelf::{EpubFiles, EpubShelf, views};

#[derive(Debug, PartialEq, Eq)]
pub enum Availability {
    /// Metadata was readable. A chapter may still fail at read time.
    Available,
    /// Plain text is listed by name until the host opens it as UTF-8.
    Unchecked,
    Unreadable(String),
    Missing,
}

/// A row in the list. Copies with a known identity share a row.
#[derive(Debug, PartialEq, Eq)]
pub struct Book<L> {
    pub id: Option<BookId>,
    pub title: String,
    pub author: String,
    pub locations: Vec<L>,
    pub availability: Availability,
}

impl<L> Book<L> {
    fn add_copies(&mut self, locations: impl IntoIterator<Item = L>, title: String) {
        self.locations.extend(locations);
        // Filename fallbacks can differ between copies. Keep the same
        // display title regardless of enumeration or opening order.
        if title < self.title {
            self.title = title;
        }
    }
}

pub struct Library<L> {
    books: Vec<Book<L>>,
}

impl<L> Default for Library<L> {
    fn default() -> Self {
        Self { books: Vec::new() }
    }
}

impl<L> Library<L> {
    pub fn len(&self) -> usize {
        self.books.len()
    }

    pub fn is_empty(&self) -> bool {
        self.books.is_empty()
    }

    /// Zero-based pages. Empty for zero size or a page beyond the end.
    pub fn page(&self, index: usize, size: usize) -> &[Book<L>] {
        let start = index.saturating_mul(size).min(self.len());
        &self.books[start..start.saturating_add(size).min(self.len())]
    }
}

impl<L: Ord> Library<L> {
    fn sort(&mut self) {
        self.books.sort_unstable_by(|a, b| {
            a.title
                .cmp(&b.title)
                .then_with(|| a.author.cmp(&b.author))
                .then_with(|| a.locations.cmp(&b.locations))
        });
    }

    /// Resolve an unchecked text file after the host opens it. Pass the
    /// TextReader's book_id or the UTF-8 / I/O error. Never infer a key
    /// from a filename, even if this path was indexed on a previous scan.
    /// Returns false if the location is absent or already resolved.
    pub fn resolve_text(&mut self, location: &L, result: Result<BookId, String>) -> bool {
        let Some(i) = self
            .books
            .iter()
            .position(|b| b.availability == Availability::Unchecked && b.locations[0] == *location)
        else {
            return false;
        };
        let id = match result {
            Ok(id) => id,
            Err(error) => {
                self.books[i].availability = Availability::Unreadable(error);
                return true;
            }
        };
        let mut book = self.books.swap_remove(i);
        book.id = Some(id);
        book.availability = Availability::Available;
        if let Some(other) = self.books.iter_mut().find(|b| b.id == Some(id)) {
            if other.availability == Availability::Missing {
                *other = book;
            } else {
                other.add_copies(book.locations, book.title);
                other.locations.sort_unstable();
            }
        } else {
            self.books.push(book);
        }
        self.sort();
        true
    }
}

/// A separate, append-only preview. Drop to cancel. Only finish after
/// successfully enumerating the entire collection.
pub struct Scan<L> {
    preview: Library<L>,
    seen: BTreeSet<L>,
    ids: BTreeMap<BookId, usize>,
}

impl<L> Default for Scan<L> {
    fn default() -> Self {
        Self {
            preview: Library::default(),
            seen: BTreeSet::new(),
            ids: BTreeMap::new(),
        }
    }
}

impl<L: Ord + Clone> Scan<L> {
    /// Discovery order, so later batches do not shift earlier pages.
    pub fn preview(&self) -> &Library<L> {
        &self.preview
    }

    /// Index package metadata only. The caller can drop the publication
    /// and release its source immediately after this call.
    pub fn publication(&mut self, location: L, book: &Publication<'_>, filename: String) {
        self.publication_with_limit(location, book, &filename, usize::MAX);
    }

    fn publication_with_limit(
        &mut self,
        location: L,
        book: &Publication<'_>,
        filename: &str,
        limit: usize,
    ) {
        let title = if book.title().is_empty() {
            filename
        } else {
            book.title()
        };
        let label = |s: &str| String::from(&s[..s.floor_char_boundary(limit)]);
        self.add(
            location,
            Some(book.book_id()),
            label(title),
            label(book.author()),
            Availability::Available,
        );
    }

    pub fn text(&mut self, location: L, filename: String) {
        self.add(
            location,
            None,
            filename,
            String::new(),
            Availability::Unchecked,
        );
    }

    pub fn unreadable(&mut self, location: L, filename: String, error: String) {
        self.add(
            location,
            None,
            filename,
            String::new(),
            Availability::Unreadable(error),
        );
    }

    fn add(
        &mut self,
        location: L,
        id: Option<BookId>,
        title: String,
        author: String,
        availability: Availability,
    ) {
        if !self.seen.insert(location.clone()) {
            return;
        }
        if let Some(key) = id {
            if let Some(&i) = self.ids.get(&key) {
                self.preview.books[i].add_copies([location], title);
                return;
            }
            self.ids.insert(key, self.preview.len());
        }
        self.preview.books.push(Book {
            id,
            title,
            author,
            locations: vec![location],
            availability,
        });
    }

    /// Replace the index, retaining missing books until a copy reappears.
    /// A path now occupied by another file never inherits the old key.
    pub fn finish(self, library: &mut Library<L>) {
        self.finish_bounded(library, usize::MAX);
    }

    // Watched folders can see many renames. Keep missing rows only in
    // the space left after indexing all current files.
    fn finish_bounded(mut self, library: &mut Library<L>, limit: usize) {
        let mut remaining = limit.saturating_sub(self.seen.len());
        for mut old in library.books.drain(..) {
            if remaining == 0 {
                break;
            }
            if old.id.is_some_and(|id| self.ids.contains_key(&id)) {
                continue;
            }
            old.locations
                .retain(|location| !self.seen.contains(location));
            if !old.locations.is_empty() {
                old.locations.truncate(remaining);
                remaining -= old.locations.len();
                old.availability = Availability::Missing;
                self.preview.books.push(old);
            }
        }
        for book in &mut self.preview.books {
            book.locations.sort_unstable();
        }
        self.preview.sort();
        *library = self.preview;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watched_locations_always_take_priority_over_old_missing_copies() {
        let publication =
            Publication::open(&include_bytes!("../../tests/fixtures/the-tide-clock.epub")[..])
                .unwrap();
        let mut library = Library::default();
        let mut scan = Scan::default();
        for handle in 1..=3 {
            scan.publication(handle, &publication, "book.epub".into());
        }
        scan.finish(&mut library);
        let mut next = Scan::default();
        next.text(4, "new.txt".into());
        next.finish_bounded(&mut library, 2);
        let [old, current] = library.page(0, 2) else {
            panic!()
        };
        assert_eq!(old.availability, Availability::Missing);
        assert_eq!(old.locations, [1]);
        assert_eq!(current.locations, [4]);
    }

    #[test]
    fn locations_can_be_host_handles_and_reuse_does_not_transfer_identity() {
        let publication =
            Publication::open(&include_bytes!("../../tests/fixtures/the-tide-clock.epub")[..])
                .unwrap();
        let mut library = Library::default();
        let mut scan = Scan::default();
        for handle in [3, 1, 3] {
            scan.publication(handle, &publication, "book.epub".into());
        }
        scan.finish(&mut library);
        let [book] = library.page(0, 2) else { panic!() };
        assert_eq!(book.locations, [1, 3]);

        let mut scan = Scan::default();
        scan.text(1, "replacement.txt".into());
        scan.finish(&mut library);
        let [missing, new] = library.page(0, 2) else {
            panic!()
        };
        assert_eq!(missing.id, Some(publication.book_id()));
        assert_eq!(missing.availability, Availability::Missing);
        assert_eq!(missing.locations, [3]);
        assert_eq!(new.locations, [1]);
        assert_eq!(new.id, None);
        assert_eq!(new.availability, Availability::Unchecked);
    }
}
