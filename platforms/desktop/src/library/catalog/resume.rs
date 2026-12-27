//! Recover saves made before an older-title history existed. Only the
//! Continue Reading filter requests this work. Never migrate or write saves.
use super::*;
use crate::{library::reading, progress::LocalProgress};
use sinopia_core::ProgressStore;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

type Dirs = (PathBuf, Option<PathBuf>);
type Result<T> = std::result::Result<T, &'static str>;
const BATCH_SIZE: usize = 64;
const MEMORY: &str = "Not enough memory to check older positions";
const FAILED: &str = "Could not check older positions. R to retry";
pub(super) const LOADING: &str = "Checking older positions…";

#[derive(Default)]
pub(super) struct Saved {
    pub epub: Vec<BookId>,
    pub text: HashSet<PathBuf>,
    pub warning: Option<&'static str>,
}

impl Saved {
    pub fn contains(&self, book: &Book<PathBuf>) -> bool {
        match book.id {
            Some(id) => self.epub.binary_search(&id).is_ok(),
            None => self.text.contains(&book.locations[0]),
        }
    }
}

#[derive(Default)]
struct Candidates {
    known: Vec<BookId>,
    epub: Vec<BookId>,
    text: Vec<PathBuf>,
}

#[derive(Default)]
pub(super) struct Lookup {
    candidates: Candidates,
    cursor: usize,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<Saved>>>,
}

impl Drop for Lookup {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Lookup {
    pub fn working(&self) -> bool {
        self.worker.is_some()
    }

    // Folder already limits all paths to 16 MiB and 16,384 files. Copy
    // one batch per frame. Filtering, sorting and searching use no I/O.
    pub fn advance(&mut self, catalog: &Catalog, dirs: &Dirs) -> Result<Option<Saved>> {
        if let Some(worker) = &self.worker {
            if !worker.is_finished() {
                return Ok(None);
            }
            return self
                .worker
                .take()
                .unwrap()
                .join()
                .map_err(|_| FAILED)?
                .map(Some);
        }
        let books = catalog.books();
        let end = (self.cursor + BATCH_SIZE).min(books.len());
        let candidates = &mut self.candidates;
        for b in &books[self.cursor..end] {
            if let Some(rank) = catalog.recent.continue_rank(b, catalog.hint(b)) {
                if let Some(id) = catalog.recent.at_rank(rank) {
                    candidates.known.try_reserve(1).map_err(|_| MEMORY)?;
                    candidates.known.push(id);
                }
                continue;
            }
            match (&b.availability, b.id) {
                (Availability::Available, Some(id)) => {
                    candidates.epub.try_reserve(1).map_err(|_| MEMORY)?;
                    candidates.epub.push(id);
                }
                (Availability::Unchecked, _) => {
                    candidates.text.try_reserve(1).map_err(|_| MEMORY)?;
                    candidates.text.push(b.locations[0].clone());
                }
                _ => {}
            }
        }
        self.cursor = end;
        if end == books.len() {
            if candidates.epub.is_empty() && candidates.text.is_empty() {
                return Ok(Some(Saved::default()));
            }
            let list = std::mem::take(candidates);
            let stop = self.stop.clone();
            let dirs = dirs.clone();
            self.worker = Some(
                thread::Builder::new()
                    .name("sinopia-continue".into())
                    .spawn(move || list.find(dirs, || stop.load(Ordering::Relaxed)))
                    .map_err(|_| FAILED)?,
            );
        }
        Ok(None)
    }
}

impl Candidates {
    fn find(self, (root, old): Dirs, stopped: impl Fn() -> bool) -> Result<Saved> {
        let store = LocalProgress::from_dirs(root.clone(), old.clone());
        let mut found = Saved::default();
        for id in self.epub {
            if stopped() {
                return Err(FAILED);
            }
            if store
                .load(id)
                .is_ok_and(|p| p.is_some_and(|p| p.chapter.is_some()))
            {
                found.epub.try_reserve(1).map_err(|_| MEMORY)?;
                found.epub.push(id);
            }
        }
        found.epub.sort_unstable();
        if self.text.is_empty() {
            return Ok(found);
        }
        // Do not touch TXT contents unless a plain-text save actually exists.
        // Ignore unreadable records. Only the reader can authorize a new save.
        let mut known = self.known;
        known.sort_unstable();
        let mut remaining = 65_536usize;
        let mut targets = Vec::new();
        for dir in Some(root).into_iter().chain(old) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries {
                if stopped() {
                    return Err(FAILED);
                }
                if remaining == 0 {
                    found.warning = Some("Older TXT positions limited to 65,536 directory entries");
                    break;
                }
                remaining -= 1;
                if let Ok(entry) = entry
                    && let Some(key) = entry
                        .file_name()
                        .to_str()
                        .and_then(|s| s.strip_suffix(".position"))
                        .and_then(BookId::from_key)
                    && known.binary_search(&key).is_err()
                    && let Ok(Some(pos)) = store.load(key)
                    && pos.chapter.is_none()
                {
                    targets.try_reserve(1).map_err(|_| MEMORY)?;
                    targets.push((key, pos.byte_offset));
                }
            }
        }
        if targets.is_empty() {
            return Ok(found);
        }
        targets.sort_unstable();
        let mut budget = 256u64 << 20;
        for path in self.text {
            if stopped() {
                return Err(FAILED);
            }
            if let Ok(meta) = path.symlink_metadata() {
                if meta.len() > 16 << 20 {
                    found.warning = Some("Older TXT positions skip files over 16 MiB");
                    continue;
                }
                if meta.len() > budget {
                    found.warning = Some("Older TXT position check reached 256 MiB");
                    continue;
                }
            }
            if let Some(text) = reading::notebook_text(&path, &mut budget, &stopped)
                && let Ok(i) = targets.binary_search_by_key(&BookId::for_text(&text), |r| r.0)
                && usize::try_from(targets[i].1)
                    .is_ok_and(|at| at < text.len() && text.is_char_boundary(at))
            {
                found.text.try_reserve(1).map_err(|_| MEMORY)?;
                found.text.insert(path);
            }
        }
        Ok(found)
    }
}
