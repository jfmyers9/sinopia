//! A read-only snapshot independent of the shelf filters. Match EPUBs by
//! publication ID. Plain text must be identified from bytes, never a path.
use super::super::super::{Catalog, reading};
use crate::notebook::{self, Entry, MAX_QUOTE_BYTES, Notebook};
use sinopia_core::{BookId, Publication, location};
use sinopia_storage::library::Availability;
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

const MAX_ROWS: usize = 16384;
const SNAPSHOT_BYTES: usize = 32 << 20;
const PATH_BYTES: usize = 8 << 20;
const BATCH: usize = 64;

pub(super) struct Volume {
    pub id: BookId,
    pub title: String,
    pub path: Option<PathBuf>,
    pub entries: Vec<Entry>,
}

#[derive(Default)]
pub(super) struct Snapshot {
    pub books: Vec<Volume>,
    pub skipped: usize,
}

struct Candidate {
    id: Option<BookId>,
    title: String,
    path: PathBuf,
}

pub(super) struct Scan {
    root: PathBuf,
    candidates: Vec<Candidate>,
    cursor: usize,
    budget: usize,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<io::Result<Snapshot>>>,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn limit() -> io::Error {
    io::Error::other("Notebook scan limit reached")
}

impl Scan {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            candidates: Vec::new(),
            cursor: 0,
            budget: PATH_BYTES,
            stop: Arc::default(),
            worker: None,
        }
    }
    pub fn pending(&self) -> bool {
        self.worker.is_some()
    }
    // Copy at most one batch of metadata per UI tick. The one background
    // worker owns all source reads. No book or decoder reaches the UI.
    pub fn advance(&mut self, catalog: &Catalog) -> io::Result<Option<Snapshot>> {
        if let Some(worker) = &self.worker {
            if !worker.is_finished() {
                return Ok(None);
            }
            return self
                .worker
                .take()
                .unwrap()
                .join()
                .map_err(|_| io::Error::other("Notebook worker stopped"))?
                .map(Some);
        }
        let books = catalog.books();
        let end = (self.cursor + BATCH).min(books.len());
        for book in &books[self.cursor..end] {
            if !matches!(
                book.availability,
                Availability::Unchecked | Availability::Available
            ) {
                continue;
            }
            if let Some(path) = book.locations.first() {
                self.budget = self
                    .budget
                    .checked_sub(path.as_os_str().len() + book.title.len())
                    .ok_or_else(limit)?;
                self.candidates.try_reserve(1).map_err(|_| limit())?;
                self.candidates.push(Candidate {
                    id: book.id,
                    title: book.title.clone(),
                    path: path.clone(),
                });
            }
        }
        self.cursor = end;
        if end == books.len() {
            let root = self.root.clone();
            let candidates = std::mem::take(&mut self.candidates);
            let stop = self.stop.clone();
            self.worker = Some(
                thread::Builder::new()
                    .name("sinopia-notebook".into())
                    .spawn(move || load(&root, candidates, || stop.load(Ordering::Relaxed)))?,
            );
        }
        Ok(None)
    }
}

fn load(
    root: &Path,
    candidates: Vec<Candidate>,
    cancelled: impl Fn() -> bool,
) -> io::Result<Snapshot> {
    let mut result = Snapshot::default();
    let mut table = BTreeMap::new();
    let mut bytes = SNAPSHOT_BYTES;
    let mut rows = MAX_ROWS;
    for id in notebook::book_ids(root)? {
        if cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let Ok(data) = Notebook::load(root, id) else {
            result.skipped += 1;
            continue;
        };
        let entries = data.into_entries();
        if entries.is_empty() {
            continue;
        }
        rows = rows.checked_sub(entries.len()).ok_or_else(limit)?;
        for e in &entries {
            bytes = bytes
                .checked_sub(e.quote.len() + e.note.len() + e.mark.excerpt.len())
                .ok_or_else(limit)?;
        }
        table.insert(
            id,
            Volume {
                id,
                title: format!("Book {id}"),
                path: None,
                entries,
            },
        );
    }
    let mut missing_text = table
        .values()
        .filter(|book| book.entries.iter().any(|e| e.mark.start.chapter.is_none()))
        .count();
    let mut text_budget = 256u64 << 20;
    for candidate in candidates {
        if cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let text = if candidate.id.is_none() && missing_text > 0 {
            reading::notebook_text(&candidate.path, &mut text_budget, &cancelled)
        } else {
            None
        };
        let Some(id) = candidate
            .id
            .or_else(|| text.as_deref().map(BookId::for_text))
        else {
            continue;
        };
        let Some(book) = table.get_mut(&id) else {
            continue;
        };
        if book.path.is_some() {
            continue;
        }
        let path = &candidate.path;
        let plain = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"));
        if plain {
            missing_text = missing_text.saturating_sub(1);
        }
        if book.entries.iter().any(needs_quote) {
            if plain {
                if let Some(source) =
                    text.or_else(|| reading::notebook_text(path, &mut text_budget, &cancelled))
                    && BookId::for_text(&source) == id
                {
                    for e in book.entries.iter_mut().filter(|e| needs_quote(e)) {
                        if let Some(value) = source
                            .get(e.mark.start.byte_offset as usize..e.mark.end.unwrap() as usize)
                        {
                            bytes = bytes.checked_sub(value.len()).ok_or_else(limit)?;
                            e.quote = value.into();
                        }
                    }
                }
            } else {
                let (_, quotes) = reading::inspect_in(
                    path,
                    Some(id),
                    &cancelled,
                    |publication| legacy(publication, &book.entries, bytes, &cancelled),
                    None::<&sinopia_storage::FileProgressStore>,
                );
                if let Some(quotes) = quotes {
                    for (i, value) in quotes {
                        bytes -= value.len();
                        book.entries[i].quote = value;
                    }
                }
            }
        }
        book.title = candidate.title;
        book.path = Some(candidate.path);
    }
    result
        .books
        .try_reserve_exact(table.len())
        .map_err(|_| limit())?;
    result.books.extend(table.into_values());
    result.books.sort_unstable_by(|a, b| {
        a.path
            .is_none()
            .cmp(&b.path.is_none())
            .then(a.title.cmp(&b.title))
            .then(a.id.cmp(&b.id))
    });
    Ok(result)
}

fn needs_quote(e: &Entry) -> bool {
    e.quote.is_empty()
        && e.mark.end.is_some_and(|end| {
            end.saturating_sub(e.mark.start.byte_offset) <= MAX_QUOTE_BYTES as u64
        })
}

// One streaming pass recovers pre-notebook highlights. Accept exact UTF-8
// ranges only after the chapter checksums pass. Never expand bookmarks.
fn legacy(
    book: &Publication<'_>,
    entries: &[Entry],
    mut budget: usize,
    cancelled: &impl Fn() -> bool,
) -> Option<Vec<(usize, String)>> {
    book.spine()
        .iter()
        .try_fold(64u64 << 20, |b, c| b.checked_sub(c.expanded()))?;
    let mut quotes = Vec::new();
    for (i, e) in entries.iter().enumerate().filter(|(_, e)| needs_quote(e)) {
        let len = usize::try_from(e.mark.end?.checked_sub(e.mark.start.byte_offset)?).ok()?;
        budget = budget.checked_sub(len)?;
        let mut value = String::new();
        value.try_reserve_exact(len).ok()?;
        quotes.try_reserve(1).ok()?;
        quotes.push((i, value));
    }
    location::visit(book, |chapter, base, window| {
        if cancelled() {
            return None;
        }
        for (index, value) in &mut quotes {
            let mark = &entries[*index].mark;
            if mark.start.chapter != Some(chapter as u32) {
                continue;
            }
            let start = (mark.start.byte_offset as usize).saturating_sub(base);
            let end = (mark.end? as usize).saturating_sub(base).min(window.len());
            if start < end
                && let Some(part) = window.get(start..end)
            {
                value.push_str(part);
            }
        }
        Some(())
    })?;
    quotes.retain(|(i, s)| {
        let m = &entries[*i].mark;
        m.end == m.start.byte_offset.checked_add(s.len() as u64)
    });
    Some(quotes)
}
