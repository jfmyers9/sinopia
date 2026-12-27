//! Desktop annotations retain the full selection privately. The compatible
//! device record contains only a short caption and chapter-local offsets.
use super::passage::Passage;
use crate::notebook::{Color, Entry, Notebook};
use sinopia_core::{BookId, Input, ReadingPosition, TextReader, controls::ReaderScreen};
use sinopia_device::annotations::{MAX_EXCERPT_BYTES, MAX_MARKS, Mark};
use std::{io, path::Path};

const WRONG_BOOK: &str = "Reopen the book to edit its saved passages.";
const OFF_PAGE: &str = "Select a passage on this page.";

type Result<T> = std::result::Result<T, &'static str>;

pub(super) struct Annotations {
    book: BookId,
    saved: Result<Notebook>,
    selection: Option<Passage>,
}

impl Annotations {
    pub fn new(root: Option<&Path>, book: BookId) -> Self {
        let saved = root.ok_or("Local storage is unavailable.").and_then(|dir| {
            Notebook::load(dir, book).map_err(|_| {
                if cfg!(target_os = "macos") {
                    "Close book, then File → Recover Notes…"
                } else {
                    "Cannot read saved passages."
                }
            })
        });
        Self {
            book,
            saved,
            selection: None,
        }
    }

    pub fn error(&self) -> Option<&'static str> {
        self.saved.as_ref().err().copied()
    }

    pub fn entries(&self) -> &[Entry] {
        self.saved.as_ref().map_or(&[], Notebook::entries)
    }

    fn bookmark(&self, anchor: ReadingPosition) -> Option<usize> {
        self.entries()
            .iter()
            .position(|m| m.mark.start == anchor && m.mark.end.is_none())
    }

    pub fn anchored(&self, anchor: ReadingPosition) -> bool {
        self.bookmark(anchor).is_some()
    }

    /// A restored or reflowed page may start before the actual bookmark.
    /// Derive the caption from the saved anchor, not the first line.
    pub fn toggle_bookmark(&mut self, screen: &ReaderScreen<'_>) -> Result<bool> {
        let reader = screen.reader();
        if reader.book_id() != self.book {
            return Err(WRONG_BOOK);
        }
        let start = screen.anchor();
        if let Some(index) = self.bookmark(start) {
            if !self.entries()[index].note.is_empty() {
                return Err("Remove this note from Saved Passages (M).");
            }
            self.remove(index)?;
            return Ok(false);
        }
        let row = self.draft(screen, None, false)?.1;
        self.insert(row)?;
        Ok(true)
    }

    pub fn shared_count(&self) -> usize {
        self.entries().iter().filter(|e| e.shared).count()
    }

    // The editor owns a draft so typing, cancel and failed writes are reversible.
    pub fn draft(
        &self,
        screen: &ReaderScreen<'_>,
        index: Option<usize>,
        use_selection: bool,
    ) -> Result<(Option<usize>, Entry)> {
        let reader = screen.reader();
        if reader.book_id() != self.book {
            return Err(WRONG_BOOK);
        }
        self.saved.as_ref().map_err(|e| *e)?;
        if let Some(i) = index {
            return self
                .entries()
                .get(i)
                .cloned()
                .map(|entry| (Some(i), entry))
                .ok_or("Select a saved passage.");
        }
        let (start, end, quote) = if use_selection && let Some((start, end)) = self.span(reader) {
            (start, Some(end), self.selected(reader).ok_or(OFF_PAGE)?)
        } else {
            let start = screen.anchor();
            let page = reader.position();
            if start.chapter != page.chapter {
                return Err(OFF_PAGE);
            }
            let at = start
                .byte_offset
                .checked_sub(page.byte_offset)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or(OFF_PAGE)?;
            (start, None, reader.page_text().get(at..).ok_or(OFF_PAGE)?)
        };
        if let Some(i) = self
            .entries()
            .iter()
            .position(|r| r.mark.start == start && r.mark.end == end)
        {
            return Ok((Some(i), self.entries()[i].clone()));
        }
        Ok((None, self.row(start, end, quote)?))
    }

    fn row(&self, start: ReadingPosition, end: Option<u64>, text: &str) -> Result<Entry> {
        let mut quote = String::new();
        if end.is_some() {
            quote
                .try_reserve_exact(text.len())
                .map_err(|_| "Not enough memory.")?;
            quote.push_str(text);
        }
        Ok(Entry {
            mark: Mark {
                start,
                end,
                excerpt: excerpt(text)?,
            },
            quote,
            note: String::new(),
            color: Color::default(),
            shared: self.shared_count() < MAX_MARKS,
        })
    }

    pub fn save(&mut self, index: Option<usize>, row: &Entry) -> Result<()> {
        if let Some(i) = index {
            self.saved
                .as_mut()
                .map_err(|e| *e)?
                .update(i, &row.note, row.color, row.shared)
                .map_err(write_error)
        } else {
            self.insert(row.clone())
        }
    }

    fn insert(&mut self, row: Entry) -> Result<()> {
        if row.shared && self.shared_count() >= MAX_MARKS {
            return Err("Exchange full. Choose Mac only.");
        }
        self.saved
            .as_mut()
            .map_err(|e| *e)?
            .add(row)
            .map_err(write_error)
    }

    pub fn remove(&mut self, index: usize) -> Result<()> {
        let saved = self.saved.as_mut().map_err(|e| *e)?;
        saved.remove(index).map_err(write_error)
    }

    pub fn begin(&mut self, reader: &TextReader<'_>) -> bool {
        if reader.book_id() != self.book {
            return false;
        }
        let Some(selection) = Passage::begin(reader) else {
            return false;
        };
        self.selection = Some(selection);
        true
    }

    pub fn drag(&mut self, reader: &TextReader<'_>, from: (u16, u16), to: (u16, u16)) -> bool {
        if reader.book_id() != self.book {
            return false;
        }
        let Some(selection) = Passage::drag(reader, from, to) else {
            return false;
        };
        self.selection = Some(selection);
        true
    }

    pub fn step(
        &mut self,
        screen: &mut ReaderScreen<'_>,
        input: Input,
        extend: bool,
    ) -> Result<bool> {
        self.selection
            .as_mut()
            .ok_or(OFF_PAGE)?
            .step(screen, input, extend)
    }

    pub fn selected(&self, reader: &TextReader<'_>) -> Option<&str> {
        self.selection.as_ref()?.selected(reader)
    }

    pub fn cursor_word(&self, reader: &TextReader<'_>) -> Option<(ReadingPosition, &str)> {
        self.selection.as_ref()?.cursor_word(reader)
    }

    pub fn clear(&mut self) -> bool {
        self.selection.take().is_some()
    }

    fn span(&self, reader: &TextReader<'_>) -> Option<(ReadingPosition, u64)> {
        self.selection.as_ref()?.span(reader)
    }

    pub fn highlight(&mut self, reader: &TextReader<'_>) -> Result<()> {
        let (start, end) = self.span(reader).ok_or(OFF_PAGE)?;
        let row = self.row(start, Some(end), self.selected(reader).ok_or(OFF_PAGE)?)?;
        self.insert(row)?;
        self.clear();
        Ok(())
    }

    /// The shared renderer clips these ranges to each page after reflow.
    pub fn ranges(&self, reader: &TextReader<'_>) -> Vec<(ReadingPosition, u64)> {
        let mut ranges = Vec::new();
        if reader.book_id() != self.book
            || ranges.try_reserve_exact(self.entries().len() + 1).is_err()
        {
            return ranges;
        }
        for row in self.entries() {
            let mark = &row.mark;
            if let Some(end) = mark.end {
                ranges.push((mark.start, end));
            }
        }
        if let Some(range) = self.span(reader) {
            ranges.push(range);
        }
        ranges
    }
}

fn write_error(error: io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::InvalidData => "Saved passages changed. Reopen the book.",
        io::ErrorKind::PermissionDenied => "Saved passages are read-only.",
        io::ErrorKind::AlreadyExists => "This passage is already saved.",
        io::ErrorKind::StorageFull => "Notebook or exchange list full.",
        _ => "Cannot write saved passages.",
    }
}

// Keep the exact quoted bytes for copying. A caption is only a short,
// single-line preview compatible with the filesystem readers.
fn excerpt(text: &str) -> Result<String> {
    let mut value = String::new();
    value
        .try_reserve_exact(MAX_EXCERPT_BYTES)
        .map_err(|_| "Not enough memory.")?;
    let mut space = false;
    for ch in text.chars() {
        if ch.is_whitespace() || ch.is_control() {
            space = !value.is_empty();
            continue;
        }
        if value.len() + usize::from(space) + ch.len_utf8() > MAX_EXCERPT_BYTES {
            break;
        }
        if space {
            value.push(' ');
            space = false;
        }
        value.push(ch);
    }
    Ok(value)
}

#[cfg(test)]
mod tests;
