//! Keep only the ordered result indices and a cursor into the next
//! location. A single title can have thousands of alternate filenames.
use super::{Catalog, Selection, search};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Query {
    row: usize,
    copy: usize,
    pub wanted: Option<Selection>,
    pub fallback: usize,
    remember: bool,
    pub path_match: Option<usize>,
}

impl Catalog {
    pub fn searching(&self) -> bool {
        self.query.is_some()
    }

    pub(super) fn filter_rows(
        &mut self,
        wanted: Option<Selection>,
        fallback: usize,
        remember: bool,
    ) {
        self.rows.clear();
        self.navigation.resize(0);
        self.query = None;
        if self.rows.try_reserve(self.ordered.len()).is_err() {
            self.message = Some("Not enough memory to filter the library".into());
            return;
        }
        self.query = Some(Query {
            wanted,
            fallback,
            remember,
            ..Default::default()
        });
        self.filter_more();
    }

    pub(super) fn filter_more(&mut self) {
        let Some(mut cursor) = self.query.take() else {
            return;
        };
        let start = Instant::now();
        let query = self.search.query();
        let mut steps = 0usize;
        let mut focus = None;
        while let Some(&index) = self.ordered.get(cursor.row) {
            // Empty searches restore the existing in-memory order at once.
            if !query.is_empty()
                && (steps == 512
                    || (steps.is_multiple_of(32)
                        && steps > 0
                        && start.elapsed() >= Duration::from_millis(4)))
            {
                break;
            }
            steps += 1;
            let book = &self.books()[index];
            if cursor.copy == 0 && !self.in_filters(book) {
                cursor.row += 1;
                continue;
            }
            if !query.is_empty() {
                let name = book.locations[cursor.copy]
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                if !search::matches(query, &book.title, &book.author, &name) {
                    cursor.copy += 1;
                    if cursor.copy == book.locations.len() {
                        cursor.row += 1;
                        cursor.copy = 0;
                    }
                    continue;
                }
            }
            if let Some(wanted) = &cursor.wanted {
                // A renamed book outranks a different edition at its old path.
                let same_key = wanted.key.as_deref().is_some_and(|key| {
                    book.id.map_or_else(
                        || self.mark_key(book) == Some(key),
                        |id| sinopia_core::BookId::from_key(key) == Some(id),
                    )
                });
                if same_key {
                    cursor.wanted = None;
                    cursor.path_match = None;
                    focus = Some(self.rows.len());
                } else if book.locations.contains(&wanted.path) {
                    cursor.path_match = Some(self.rows.len());
                }
            }
            self.rows.push(index);
            cursor.row += 1;
            cursor.copy = 0;
        }
        if let Some(index) = focus {
            cursor.fallback = index;
        }
        self.navigation.restore(
            self.rows.len(),
            cursor.path_match.unwrap_or(cursor.fallback),
        );
        if cursor.row < self.ordered.len() {
            self.query = Some(cursor);
        } else if cursor.remember && cursor.wanted.is_some() && cursor.path_match.is_none() {
            self.return_focus = cursor.wanted;
        }
    }
}
