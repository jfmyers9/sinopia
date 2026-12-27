//! One worker, no work queue. Each step chooses one missing visible book.
//! Keep at most two full pages of thumbnails, never the source documents.
use super::super::{Catalog, artwork, reading};
use sinopia_storage::library::{Availability, Book};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, TryRecvError},
    },
};

pub(super) const MAX_PAGE: usize = 16;
#[derive(Default)]
pub(super) struct Preview {
    pub reading: reading::Reading,
    pub cover: Option<artwork::Thumbnail>,
    pub bytes: Option<u64>,
    pub source: Option<PathBuf>,
}

struct Pending {
    path: PathBuf,
    copy: usize,
    result: mpsc::Receiver<Preview>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(in crate::library) struct Cache {
    items: VecDeque<(PathBuf, Preview)>,
    pending: Option<Pending>,
    #[cfg(test)]
    pub progress: Option<PathBuf>,
}

impl Cache {
    pub(super) fn get(&self, path: &Path) -> Option<&Preview> {
        self.items
            .iter()
            .find(|(key, _)| key == path)
            .map(|(_, p)| p)
    }
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub fn stop(&self) {
        if let Some(p) = &self.pending {
            p.cancelled.store(true, Ordering::Relaxed);
        }
    }
    pub fn clear(&mut self) {
        self.stop();
        self.items.clear();
    }
    pub fn forget(&mut self, path: &Path, id: sinopia_core::BookId) {
        self.items
            .retain(|(key, p)| key != path && p.reading.id != Some(id));
        if self.pending.as_ref().is_some_and(|p| p.path == path) {
            self.stop();
        }
    }

    fn insert(&mut self, path: PathBuf, preview: Preview, catalog: &Catalog) {
        if self.items.len() >= 2 * MAX_PAGE {
            // Protect the visible page from eviction even on a partial cache hit.
            if let Some(index) = self
                .items
                .iter()
                .position(|(key, _)| !catalog.page().any(|b| b.locations[0] == *key))
            {
                self.items.remove(index);
            }
        }
        self.items.push_back((path, preview));
    }
    pub fn advance(&mut self, catalog: &Catalog) -> bool {
        let mut changed = false;
        if let Some(job) = &self.pending {
            if !catalog.page().any(|b| b.locations[0] == job.path) {
                self.stop();
            }
            let preview = match job.result.try_recv() {
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => Preview::default(),
                Ok(preview) => preview,
            };
            let job = self.pending.take().unwrap();
            if !job.cancelled.load(Ordering::Relaxed) {
                // Keep one location in flight, even for a shelf full of
                // copies. Recheck visibility before trying another path.
                if preview.reading.id.is_none()
                    && let Some(book) = catalog.page().find(|b| b.locations[0] == job.path)
                    && book.id.is_some()
                    && book.locations.len() > job.copy + 1
                {
                    self.start(book, job.copy + 1);
                    return false;
                }
                self.insert(job.path.clone(), preview, catalog);
                changed = true;
            }
        }
        let wanted = |book: &&Book<PathBuf>| {
            matches!(
                book.availability,
                Availability::Available | Availability::Unchecked
            ) && self.get(&book.locations[0]).is_none()
        };
        let Some(book) = catalog
            .selected()
            .into_iter()
            .chain(catalog.page())
            .find(wanted)
        else {
            return changed;
        };
        self.start(book, 0);
        changed
    }

    fn start(&mut self, book: &Book<PathBuf>, copy: usize) {
        let path = book.locations[0].clone();
        let source = book.locations[copy].clone();
        let id = book.id;
        let (tx, result) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        #[cfg(test)]
        let progress = self.progress.clone();
        let _ = std::thread::Builder::new()
            .name("sinopia-shelf".into())
            .spawn(move || {
                #[cfg(not(test))]
                let store = crate::progress::local_store();
                #[cfg(test)]
                let store = progress.map(sinopia_storage::FileProgressStore::new);
                let (reading, cover) = reading::inspect_in(
                    &source,
                    id,
                    || stop.load(Ordering::Relaxed),
                    artwork::thumbnail,
                    store.as_ref(),
                );
                let source = reading.id.map(|_| source);
                let bytes = source
                    .as_ref()
                    .and_then(|p| p.symlink_metadata().ok())
                    .map(|m| m.len());
                let _ = tx.send(Preview {
                    reading,
                    cover,
                    bytes,
                    source,
                });
            });
        self.pending = Some(Pending {
            path,
            copy,
            result,
            cancelled,
        });
    }
}
