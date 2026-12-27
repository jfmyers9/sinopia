//! A bounded MRU list. Only a freshly opened reader supplies a progress key.
//! Text has no ID at discovery time, so a file stamp is a sorting hint only.
mod older;
use super::state::{save_records, stamp};
use older::Older;
use sinopia_core::BookId;
use sinopia_storage::library::{Availability, Book};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

const LIMIT: usize = 64;

pub struct Recent {
    directory: Option<PathBuf>,
    older: io::Result<Older>,
    entries: Vec<(String, String)>,
    stamps: HashMap<PathBuf, String>,
    pending: HashMap<PathBuf, String>,
}

const NAME: &str = "library-recent-v1";

impl Recent {
    pub fn load(directory: Option<PathBuf>) -> Self {
        let mut data = String::new();
        if let Some(dir) = &directory
            && let Ok(file) = fs::File::open(dir.join(NAME))
        {
            let _ = file.take(8192).read_to_string(&mut data);
        }
        let entries = data
            .lines()
            .filter_map(|line| {
                let (id, hint) = line.split_once(' ')?;
                (BookId::from_key(id).is_some()
                    && hint.len() <= 100
                    && hint.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
                .then(|| (id.to_owned(), hint.to_owned()))
            })
            .take(LIMIT)
            .collect();
        Self {
            older: Older::load(directory.as_deref()),
            directory,
            entries,
            stamps: HashMap::new(),
            pending: HashMap::new(),
        }
    }

    pub fn history_error(&self) -> Option<&'static str> {
        self.older
            .is_err()
            .then_some("Cannot load older Continue Reading titles")
    }

    pub fn cancel_scan(&mut self) {
        self.pending.clear();
    }

    pub fn commit_scan(&mut self) {
        self.stamps = std::mem::take(&mut self.pending);
    }

    // Gather text metadata alongside each batch. Sorting and rendering
    // must never stat an entire folder in response to a key press.
    pub fn observe(&mut self, books: &[Book<PathBuf>], include_text: bool) {
        if !include_text
            && !self.older.as_ref().is_ok_and(Older::has_text)
            && !self.entries.iter().any(|(_, hint)| !hint.is_empty())
        {
            return;
        }
        for book in books {
            if book.availability == Availability::Unchecked {
                let path = &book.locations[0];
                if !self.pending.contains_key(path) {
                    self.pending
                        .insert(path.clone(), stamp(path).unwrap_or_default());
                }
            }
        }
    }

    pub fn text_hint(&self, path: &Path, preview: bool) -> Option<&str> {
        let stamps = if preview { &self.pending } else { &self.stamps };
        stamps.get(path).map(String::as_str)
    }

    pub fn remember_text(&mut self, path: &Path, hint: String, preview: bool) {
        let stamps = if preview {
            &mut self.pending
        } else {
            &mut self.stamps
        };
        stamps.insert(path.to_owned(), hint);
    }

    pub fn rank(&self, book: &Book<PathBuf>, hint: Option<&str>) -> Option<usize> {
        if let Some(id) = book.id {
            let id = id.to_string();
            return self.entries.iter().position(|(key, _)| *key == id);
        }
        let hint = hint.filter(|v| !v.is_empty())?;
        self.entries.iter().position(|(_, saved)| saved == hint)
    }

    pub fn continue_rank(&self, book: &Book<PathBuf>, hint: Option<&str>) -> Option<usize> {
        self.rank(book, hint)
            .or_else(|| Some(LIMIT + self.older.as_ref().ok()?.rank(book.id, hint)?))
    }

    pub fn at_rank(&self, rank: usize) -> Option<BookId> {
        if rank < LIMIT {
            BookId::from_key(&self.entries.get(rank)?.0)
        } else {
            Some(self.older.as_ref().ok()?.id(rank - LIMIT))
        }
    }

    pub fn opened(&mut self, id: BookId, text: Option<&Path>) -> io::Result<()> {
        let id = id.to_string();
        let hint = text.and_then(stamp).unwrap_or_default();
        if let Some(path) = text {
            self.stamps.insert(path.to_owned(), hint.clone());
        }
        self.entries.retain(|(key, _)| *key != id);
        self.entries.insert(0, (id, hint));
        let overflow = if self.entries.len() > LIMIT {
            let evicted = self.entries.pop().unwrap();
            match &mut self.older {
                Ok(older) => older.push(evicted, self.directory.as_deref()),
                Err(_) => Err(io::Error::other("Cannot extend Continue Reading history")),
            }
        } else {
            Ok(())
        };
        if let Some(dir) = &self.directory {
            save_records(dir, NAME, self.entries.iter().map(|(id, hint)| (id, hint)))?;
        }
        overflow
    }
}
