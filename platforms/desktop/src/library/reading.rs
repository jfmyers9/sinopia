//! Read-only metadata for one visible book. A shelf visit must never call
//! Publication::saved_position, which may migrate and create progress records.
//! A worker shares the opened publication with the cover decoder. No layout,
//! pagination, statistics events or decoder state survive the job.

#[cfg(any(target_os = "macos", test))]
mod estimate;
#[cfg(any(target_os = "macos", test))]
pub(crate) use estimate::Estimate;

use sinopia_core::{BookId, ProgressStore, Publication, ReadAt, ReadingPosition, location};
use sinopia_storage::FileReader;
use std::{
    cell::Cell,
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

// In addition to the core's default ZIP, metadata and per-chapter limits,
// bound total reads and expanded work even when a spine repeats a resource.
// Only a saved EPUB gets a full streaming pass, plus one chapter for the
// excerpt. Cancellation is checked at each source read. A blocking read and
// the current decoder block may still need to complete.
const MAX_EPUB_READS: usize = 128 << 20;
const MAX_SPINE_BYTES: u64 = 64 << 20;
const EXCERPT_CHARS: usize = 96;
// BookId::for_text needs contiguous UTF-8. Avoid loading arbitrary-length
// files for a shelf preview. Reading the book itself has its own policy.
const MAX_TEXT_BYTES: usize = 16 << 20;

#[derive(Clone, Debug, Default)]
pub(super) struct Reading {
    pub id: Option<BookId>,
    /// Percentage strictly before the saved anchor. Reserve 100 for a
    /// user-marked finished book. None means no verified progress.
    pub percent: Option<u8>,
    /// Only an affirmative empty lookup can support "Not started".
    pub no_save: bool,
    pub chapters: Option<usize>,
    pub chapter: Option<usize>, // one-based
    pub location: Option<String>,
}

pub(super) fn inspect_in<T>(
    path: &Path,
    expected: Option<BookId>,
    cancelled: impl Fn() -> bool,
    artwork: impl FnOnce(&Publication<'_>) -> Option<T>,
    store: Option<&impl ProgressStore>,
) -> (Reading, Option<T>) {
    let read = || {
        if cancelled() || !fs::symlink_metadata(path).ok()?.is_file() {
            return None;
        }
        let file = File::open(path).ok()?;
        let before = file.metadata().ok()?;
        let load = |id| store?.load(id).ok();
        let result = if path.extension()?.eq_ignore_ascii_case("epub") {
            let book = Publication::open(Source {
                file: file.into(),
                remaining: Cell::new(MAX_EPUB_READS),
                cancelled: &cancelled,
            })
            .ok()?;
            let id = book.book_id();
            if expected.is_some_and(|key| key != id) || cancelled() {
                return None;
            }
            let art = artwork(&book);
            let mut reading = Reading {
                id: Some(id),
                chapters: Some(book.spine().len()),
                ..Default::default()
            };
            if !cancelled() {
                match load(id) {
                    Some(Some(saved)) => reading.epub_anchor(&book, saved),
                    Some(None) => reading.no_save = true,
                    None => (),
                }
            }
            (reading, art)
        } else if path.extension()?.eq_ignore_ascii_case("txt") {
            let text = read_text(file, before.len(), &cancelled)?;
            let id = BookId::for_text(&text);
            if expected.is_some_and(|key| key != id) || cancelled() {
                return None;
            }
            let mut reading = Reading {
                id: Some(id),
                ..Default::default()
            };
            match load(id) {
                Some(Some(saved)) => reading.text_anchor(&text, saved),
                Some(None) => reading.no_save = true,
                None => (),
            }
            (reading, None)
        } else {
            return None;
        };
        let after = fs::symlink_metadata(path).ok()?;
        (after.is_file()
            && before.len() == after.len()
            && before.modified().ok() == after.modified().ok()
            && !cancelled())
        .then_some(result)
    };
    read().unwrap_or_default()
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct ReferenceRequest {
    pub chapter: usize,
    pub skip: usize,
    pub from_byte: usize,
}

#[derive(Default)]
pub(crate) struct ReferenceWindow {
    pub first: usize,
    pub total: usize,
    pub items: Vec<sinopia_core::Reference>,
}

impl ReferenceRequest {
    pub fn read(self, book: &Publication<'_>) -> Option<ReferenceWindow> {
        let (first, total, items) = book
            .reference_window(self.chapter, self.skip, self.from_byte, 64)
            .ok()?;
        Some(ReferenceWindow {
            first,
            total,
            items,
        })
    }
}

/// One independently cancellable background pass. Only normalized
/// ranges in the matching edition escape the worker.
pub(crate) fn chapter_references(
    path: &Path,
    id: BookId,
    request: ReferenceRequest,
    limits: sinopia_core::EpubLimits,
    cancelled: impl Fn() -> bool,
) -> Option<ReferenceWindow> {
    let before = fs::symlink_metadata(path).ok()?;
    if !before.is_file() || cancelled() {
        return None;
    }
    let book = Publication::with_limits(
        Source {
            file: File::open(path).ok()?.into(),
            remaining: Cell::new(MAX_EPUB_READS),
            cancelled: &cancelled,
        },
        limits,
    )
    .ok()?;
    if book.book_id() != id || cancelled() {
        return None;
    }
    let items = request.read(&book)?;
    let after = fs::symlink_metadata(path).ok()?;
    (after.is_file()
        && after.len() == before.len()
        && after.modified().ok() == before.modified().ok()
        && !cancelled())
    .then_some(items)
}

struct Source<'a> {
    file: FileReader,
    remaining: Cell<usize>,
    cancelled: &'a dyn Fn() -> bool,
}

impl ReadAt for Source<'_> {
    type Error = io::Error;

    fn size(&self) -> io::Result<u64> {
        self.file.size()
    }

    fn read_exact_at(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        if (self.cancelled)() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let left = self
            .remaining
            .get()
            .checked_sub(buf.len())
            .ok_or_else(|| io::Error::other("library read limit exceeded"))?;
        self.remaining.set(left);
        self.file.read_exact_at(at, buf)
    }
}

pub(super) fn notebook_text(
    path: &Path,
    budget: &mut u64,
    cancelled: &impl Fn() -> bool,
) -> Option<String> {
    if !path.extension()?.eq_ignore_ascii_case("txt") || !fs::symlink_metadata(path).ok()?.is_file()
    {
        return None;
    }
    let file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    *budget = budget.checked_sub(len)?;
    read_text(file, len, cancelled)
}

fn read_text(mut file: File, len: u64, cancelled: impl Fn() -> bool) -> Option<String> {
    let len = usize::try_from(len).ok().filter(|&n| n <= MAX_TEXT_BYTES)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).ok()?;
    while bytes.len() < len {
        if cancelled() {
            return None;
        }
        let start = bytes.len();
        bytes.resize((start + 64 * 1024).min(len), 0);
        file.read_exact(&mut bytes[start..]).ok()?;
    }
    String::from_utf8(bytes).ok()
}

// Round halfway cases up, including values that f64 represents just
// below a half. A saved passage never implies completion.
fn percent(before: u64, total: u64) -> u8 {
    ((u128::from(before) * 200 + u128::from(total)) / (2 * u128::from(total))).min(99) as u8
}

fn within_budget(book: &Publication<'_>) -> bool {
    book.spine()
        .iter()
        .try_fold(MAX_SPINE_BYTES, |left, item| {
            left.checked_sub(item.expanded())
        })
        .is_some()
}

impl Reading {
    fn epub_anchor(&mut self, book: &Publication<'_>, saved: ReadingPosition) {
        let Some(index) = saved.chapter.map(|c| c as usize) else {
            return;
        };
        if index >= book.spine().len() || !within_budget(book) {
            return;
        }
        if let Some((before, total)) = location::counts(book, saved) {
            self.percent = Some(percent(before, total));
            self.chapter = Some(index + 1);
            self.location = location::excerpt(book, saved, EXCERPT_CHARS);
        }
    }

    fn text_anchor(&mut self, text: &str, saved: ReadingPosition) {
        let Ok(at) = usize::try_from(saved.byte_offset) else {
            return;
        };
        if saved.chapter.is_some() || at >= text.len() || !text.is_char_boundary(at) {
            return;
        }
        self.percent = Some(percent(
            text[..at].chars().count() as u64,
            text.chars().count() as u64,
        ));
        let mut excerpt = String::new();
        if excerpt.try_reserve_exact(4 * EXCERPT_CHARS).is_err() {
            return;
        }
        let mut space = false;
        let mut left = EXCERPT_CHARS;
        for ch in text[at..].chars() {
            if ch.is_whitespace() || ch.is_control() {
                space = !excerpt.is_empty();
                continue;
            }
            let n = 1 + usize::from(space);
            if n > left {
                break;
            }
            if space {
                excerpt.push(' ');
                space = false;
            }
            excerpt.push(ch);
            left -= n;
        }
        self.location = (!excerpt.is_empty()).then_some(excerpt);
    }
}

#[cfg(test)]
mod tests;
