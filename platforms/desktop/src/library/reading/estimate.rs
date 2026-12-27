//! One background scan per opening. Two bounded EPUB passes, first to count
//! scalars, then to locate each half-percent rounding threshold. The worker
//! keeps a decoder window or one bounded UTF-8 text buffer, and returns at
//! most 99 locations. No page layout, disk access or scan on repaint.
use super::{
    BookId, File, MAX_EPUB_READS, Path, Publication, ReadingPosition, Source, fs, location,
    read_text, within_budget,
};
use sinopia_core::TextReader;
use std::{
    cell::Cell,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

struct Index {
    thresholds: Vec<ReadingPosition>,
    total: u64,
    consumed: u64,
}

impl Index {
    fn new(total: u64) -> Option<Self> {
        if total == 0 {
            return None;
        }
        let mut thresholds = Vec::new();
        thresholds.try_reserve_exact(99).ok()?;
        Some(Self {
            thresholds,
            total,
            consumed: 0,
        })
    }

    fn append(&mut self, chapter: Option<u32>, base: usize, window: &str) -> Option<()> {
        let end = self.consumed.checked_add(window.chars().count() as u64)?;
        let mut offsets = window.char_indices();
        let mut position = self.consumed;
        let mut offset = 0;
        while self.thresholds.len() < 99 {
            // First scalar at or beyond 0.5%, 1.5%, … 98.5%. Short books
            // can cross multiple thresholds with a single character.
            let n = self.thresholds.len() as u64;
            let target = self.total.checked_mul(2 * n + 1)?.div_ceil(200);
            if target >= end {
                break;
            }
            if target >= position {
                offset = offsets.nth(usize::try_from(target - position).ok()?)?.0;
                position = target + 1;
            }
            self.thresholds.push(ReadingPosition {
                chapter,
                byte_offset: base.checked_add(offset)? as u64,
            });
        }
        self.consumed = end;
        Some(())
    }

    fn permille(&self, anchor: ReadingPosition) -> u16 {
        10 * self.thresholds.partition_point(|at| {
            (at.chapter, at.byte_offset) <= (anchor.chapter, anchor.byte_offset)
        }) as u16
    }
}

fn scan(path: &Path, id: BookId, cancelled: &AtomicBool) -> Option<Index> {
    let stop = || cancelled.load(Ordering::Relaxed);
    let before = fs::symlink_metadata(path).ok()?;
    if stop() || !before.is_file() {
        return None;
    }
    let file = File::open(path).ok()?;
    let index = if path.extension()?.eq_ignore_ascii_case("epub") {
        let book = Publication::open(Source {
            file: file.into(),
            remaining: Cell::new(2 * MAX_EPUB_READS),
            cancelled: &stop,
        })
        .ok()?;
        if book.book_id() != id || !within_budget(&book) {
            return None;
        }
        let mut total = 0u64;
        location::visit(&book, |_, _, text| {
            if stop() {
                return None;
            }
            total = total.checked_add(text.chars().count() as u64)?;
            Some(())
        })?;
        let mut index = Index::new(total)?;
        location::visit(&book, |chapter, base, text| {
            if stop() {
                return None;
            }
            index.append(Some(u32::try_from(chapter).ok()?), base, text)
        })?;
        index
    } else {
        let text = read_text(file, before.len(), stop)?;
        if stop() || BookId::for_text(&text) != id {
            return None;
        }
        let mut index = Index::new(text.chars().count() as u64)?;
        let mut start = 0;
        while start < text.len() {
            if stop() {
                return None;
            }
            let end = text.floor_char_boundary((start + 64 * 1024).min(text.len()));
            index.append(None, start, &text[start..end])?;
            start = end;
        }
        index
    };
    let after = fs::symlink_metadata(path).ok()?;
    (index.total == index.consumed
        && !stop()
        && after.is_file()
        && before.len() == after.len()
        && before.modified().ok() == after.modified().ok())
    .then_some(index)
}

// Even a rapid sequence of Finder opens must not leave a series of
// concurrent workers blocked on slow storage. A new book waits for the
// previous worker's current read to finish. The event loop never waits.
static BUSY: AtomicBool = AtomicBool::new(false);
struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

#[derive(Default)]
pub(crate) struct Estimate {
    id: Option<BookId>,
    waiting: Option<PathBuf>,
    worker: Option<JoinHandle<Option<Index>>>,
    stop: Arc<AtomicBool>,
    index: Option<Index>,
}

impl Drop for Estimate {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Estimate {
    pub fn start(&mut self, path: &Path, id: BookId) {
        *self = Self::default();
        self.id = Some(id);
        self.waiting = Some(path.to_owned());
        self.advance();
    }

    pub fn pending(&self) -> bool {
        self.waiting.is_some() || self.worker.is_some()
    }

    pub fn advance(&mut self) -> bool {
        if let Some(worker) = &self.worker {
            if !worker.is_finished() {
                return false;
            }
            self.index = self.worker.take().unwrap().join().ok().flatten();
            return true;
        }
        let Some(id) = self.id else {
            return false;
        };
        if self.waiting.is_some() && !BUSY.swap(true, Ordering::Acquire) {
            let permit = Permit;
            let path = self.waiting.take().unwrap();
            let stop = self.stop.clone();
            self.worker = thread::Builder::new()
                .name("sinopia-percentage".into())
                .spawn(move || {
                    let _permit = permit;
                    scan(&path, id, &stop)
                })
                .ok();
        }
        false
    }

    /// The Mac footer uses u16::MAX for unknown progress. Preserve page
    /// progress for in-memory readers that have no associated file.
    pub fn permille(&self, reader: &TextReader<'_>, anchor: ReadingPosition) -> u16 {
        let Some(id) = self.id else {
            return reader.progress().book_permille;
        };
        if id != reader.book_id() {
            return u16::MAX;
        }
        self.index
            .as_ref()
            .map_or(u16::MAX, |index| index.permille(anchor))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_matches_shelf_for_every_scalar_across_windows_and_empty_chapters() {
        for repeats in [1, 5, 50, 137] {
            let text = "a船é😀".repeat(repeats);
            let total = text.chars().count() as u64;
            let mut index = Index::new(total).unwrap();
            let (start, rest) = text.split_at(4);
            index.append(Some(0), 0, start).unwrap();
            index.append(Some(0), 4, &rest[..2]).unwrap();
            index.append(Some(1), 0, "").unwrap();
            index.append(Some(2), 0, &rest[2..]).unwrap();
            for (n, (byte, _)) in text.char_indices().enumerate() {
                let (chapter, offset) = if byte < 6 { (0, byte) } else { (2, byte - 6) };
                let anchor = ReadingPosition {
                    chapter: Some(chapter),
                    byte_offset: offset as u64,
                };
                assert_eq!(
                    index.permille(anchor),
                    10 * u16::from(super::super::percent(n as u64, total))
                );
            }
        }
    }
}
