//! One cancellable worker per shelf notebook. Each query reads one book
//! at a time and filters before any aggregate result limit is applied.
use super::{
    super::super::{Catalog, reading},
    results::{Builder, MEMORY, Result, Snapshot, Volume},
};
use crate::notebook::{self, Entry, MAX_QUOTE_BYTES, Notebook};
use sinopia_core::{BookId, Publication, location};
use sinopia_storage::library::Availability;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

const PATH_BYTES: usize = 8 << 20;
const BATCH: usize = 64;
const LEGACY_BYTES: usize = 8 << 20;

pub(super) struct Candidate {
    id: Option<BookId>,
    title: String,
    path: PathBuf,
}

pub(super) struct Scan {
    root: PathBuf,
    candidates: Vec<Candidate>,
    cursor: usize,
    location: usize,
    budget: usize,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<Snapshot>>>,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Scan {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            candidates: Vec::new(),
            cursor: 0,
            location: 0,
            budget: PATH_BYTES,
            stop: Arc::default(),
            worker: None,
        }
    }
    pub fn pending(&self) -> bool {
        self.worker.is_some()
    }
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
    // At most 64 locations per tick, including duplicates. All filesystem
    // reads, filtering, temporary writes and initial paging run off-thread.
    pub fn advance(&mut self, catalog: &Catalog, query: &str) -> Result<Option<Snapshot>> {
        if let Some(worker) = &self.worker {
            if !worker.is_finished() {
                return Ok(None);
            }
            let data = self.worker.take().unwrap().join();
            if self.stop.load(Ordering::Relaxed) {
                // Coalesce every edit made before this worker stopped. Never
                // publish its results or run multiple scans for one panel.
                *self = Self::new(self.root.clone());
                return Ok(None);
            }
            return data.map_err(|_| "Notebook worker stopped")?.map(Some);
        }
        let books = catalog.books();
        for _ in 0..BATCH {
            let Some(book) = books.get(self.cursor) else {
                break;
            };
            if matches!(
                book.availability,
                Availability::Unchecked | Availability::Available
            ) && let Some(path) = book.locations.get(self.location)
            {
                self.budget = self
                    .budget
                    .checked_sub(path.as_os_str().len() + book.title.len())
                    .ok_or("Book paths and titles exceed 8 MiB")?;
                self.candidates.try_reserve(1).map_err(|_| MEMORY)?;
                self.candidates.push(Candidate {
                    id: book.id,
                    title: book.title.clone(),
                    path: path.clone(),
                });
                self.location += 1;
                if self.location < book.locations.len() {
                    continue;
                }
            }
            self.cursor += 1;
            self.location = 0;
        }
        if self.cursor >= books.len() {
            let root = self.root.clone();
            let candidates = std::mem::take(&mut self.candidates);
            let stop = self.stop.clone();
            let query = query.to_owned();
            self.worker = Some(
                thread::Builder::new()
                    .name("sinopia-notebook".into())
                    .spawn(move || load(&root, candidates, &query, || stop.load(Ordering::Relaxed)))
                    .map_err(|_| "Cannot start notebook search")?,
            );
        }
        Ok(None)
    }
}

pub(super) fn load(
    root: &Path,
    candidates: Vec<Candidate>,
    query: &str,
    cancelled: impl Fn() -> bool,
) -> Result<Snapshot> {
    let ids = notebook::book_ids_while(root, &cancelled).map_err(|err| match err.kind() {
        io::ErrorKind::FileTooLarge => "Over 65,536 files in notebook and annotations folders",
        io::ErrorKind::OutOfMemory => MEMORY,
        _ => "Cannot read notebook folders",
    })?;
    let mut result = Builder::default();
    let mut paths = Vec::new();
    paths
        .try_reserve_exact(candidates.len())
        .map_err(|_| MEMORY)?;
    paths.extend(
        candidates
            .iter()
            .enumerate()
            .filter_map(|(i, c)| Some((c.id?, i))),
    );
    paths.sort_unstable();
    let mut text_budget = 256u64 << 20;
    let mut identified_text = false;
    for id in ids {
        if cancelled() {
            return Err("Search cancelled");
        }
        let Ok(data) = Notebook::load(root, id) else {
            result.data.skipped += 1;
            continue;
        };
        let mut entries = data.into_entries();
        if entries.is_empty() {
            continue;
        }

        // Only identify loose TXT files if a text notebook needs them. ZIP
        // editions already have an ID. A filename alone never identifies text.
        if !identified_text && entries.iter().any(|e| e.mark.start.chapter.is_none()) {
            identified_text = true;
            for (i, c) in candidates
                .iter()
                .enumerate()
                .filter(|(_, c)| c.id.is_none())
            {
                if cancelled() {
                    return Err("Search cancelled");
                }
                if let Some(text) = reading::notebook_text(&c.path, &mut text_budget, &cancelled) {
                    paths.push((BookId::for_text(&text), i));
                }
            }
            paths.sort_unstable();
        }

        let start = paths.partition_point(|(key, _)| *key < id);
        let copies = paths[start..]
            .iter()
            .take_while(|(key, _)| *key == id)
            .map(|&(_, i)| &candidates[i]);
        let source = resolve(id, copies, &mut entries, &mut text_budget, &cancelled)?;
        result.data.previews += entries
            .iter()
            .filter(|e| e.quote.is_empty() && e.mark.end.is_some())
            .count();
        let book = if let Some(c) = source {
            Volume::new(id, c.title.clone(), Some(c.path.clone()))
        } else {
            Volume::new(id, format!("Book {id}"), None)
        };
        result.include(book, entries, query, &cancelled)?;
    }
    result.finish()
}

fn resolve<'a>(
    id: BookId,
    copies: impl Iterator<Item = &'a Candidate>,
    entries: &mut [Entry],
    text_budget: &mut u64,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<&'a Candidate>> {
    let mut source = None;
    let mut remaining = LEGACY_BYTES;
    let recover = entries.iter().any(needs_quote)
        && entries.iter().filter(|e| needs_quote(e)).all(|e| {
            let len = (e.mark.end.unwrap() - e.mark.start.byte_offset) as usize;
            if len > remaining {
                return false;
            }
            remaining -= len;
            true
        });
    for candidate in copies {
        if cancelled() {
            return Err("Search cancelled");
        }
        let path = &candidate.path;
        if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
            continue;
        }
        if !recover {
            source = Some(candidate);
            break;
        }
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
        {
            let Some(text) = reading::notebook_text(path, text_budget, cancelled)
                .filter(|text| BookId::for_text(text) == id)
            else {
                continue;
            };
            for e in entries.iter_mut().filter(|e| needs_quote(e)) {
                if let Some(value) =
                    text.get(e.mark.start.byte_offset as usize..e.mark.end.unwrap() as usize)
                {
                    e.quote.try_reserve_exact(value.len()).map_err(|_| MEMORY)?;
                    e.quote.push_str(value);
                }
            }
        } else {
            let (reading, quotes) = reading::inspect_in(
                path,
                Some(id),
                cancelled,
                |publication| legacy(publication, entries, LEGACY_BYTES, cancelled),
                None::<&sinopia_storage::FileProgressStore>,
            );
            if reading.id != Some(id) {
                continue;
            }
            source.get_or_insert(candidate);
            let Some(quotes) = quotes else {
                continue;
            };
            for (index, value) in quotes {
                entries[index].quote = value;
            }
        }
        source = Some(candidate);
        break;
    }
    Ok(source)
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
