//! The active selection stays on the displayed page. Saved highlights use
//! chapter-local byte ranges, so ReaderScreen can redraw them after reflow.
//! Neither selecting nor copying creates a file or moves the reading anchor.
use sinopia_core::{
    BookId, Input, ReadingPosition, TextReader, controls::ReaderScreen, selection::Selection,
};
use sinopia_device::annotations::{MAX_EXCERPT_BYTES, MAX_MARKS, Mark, Marks};
use std::{io, ops::Range, path::Path};

const WRONG_BOOK: &str = "Reopen the book to edit its saved passages.";
const OFF_PAGE: &str = "Select a passage on this page.";

type Result<T> = std::result::Result<T, &'static str>;

pub(super) struct Annotations {
    book: BookId,
    saved: Result<Marks>,
    selection: Option<(ReadingPosition, Selection)>,
}

impl Annotations {
    pub fn new(root: Option<&Path>, book: BookId) -> Self {
        let saved = root
            .ok_or("Local storage is unavailable.")
            .and_then(|dir| Marks::load(dir, book).map_err(|_| "Cannot read saved passages."));
        Self {
            book,
            saved,
            selection: None,
        }
    }

    pub fn error(&self) -> Option<&'static str> {
        self.saved.as_ref().err().copied()
    }

    pub fn entries(&self) -> &[Mark] {
        self.saved.as_ref().map_or(&[], Marks::entries)
    }

    fn bookmark(&self, anchor: ReadingPosition) -> Option<usize> {
        self.entries()
            .iter()
            .position(|m| m.start == anchor && m.end.is_none())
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
            self.remove(index)?;
            return Ok(false);
        }
        let page = reader.position();
        if start.chapter != page.chapter {
            return Err(OFF_PAGE);
        }
        let offset = start
            .byte_offset
            .checked_sub(page.byte_offset)
            .and_then(|v| usize::try_from(v).ok())
            .ok_or(OFF_PAGE)?;
        let text = reader.page_text().get(offset..).ok_or(OFF_PAGE)?;
        self.add(start, None, text)?;
        Ok(true)
    }

    fn add(&mut self, start: ReadingPosition, end: Option<u64>, text: &str) -> Result<()> {
        let saved = self.saved.as_mut().map_err(|e| *e)?;
        if saved
            .entries()
            .iter()
            .any(|m| m.start == start && m.end == end)
        {
            return Err("This passage is already highlighted.");
        }
        if saved.entries().len() == MAX_MARKS {
            return Err("32 passages saved. Remove one to add another.");
        }
        let excerpt = excerpt(text)?;
        saved
            .add(Mark {
                start,
                end,
                excerpt,
            })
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
        let Some(selection) = Selection::new(reader.page_text()) else {
            return false;
        };
        self.selection = Some((reader.position(), selection));
        true
    }

    /// Both points use frame pixels, before window scaling. Misses leave
    /// the most recent valid range intact as the mouse crosses line gaps.
    pub fn drag(&mut self, reader: &TextReader<'_>, from: (u16, u16), to: (u16, u16)) -> bool {
        if reader.book_id() != self.book {
            return false;
        }
        let (Some(a), Some(b)) = (
            reader.page_byte_at(from.0, from.1),
            reader.page_byte_at(to.0, to.1),
        ) else {
            return false;
        };
        let Some(selection) = Selection::between(reader.page_text(), a, b) else {
            return false;
        };
        self.selection = Some((reader.position(), selection));
        true
    }

    pub fn step(&mut self, reader: &TextReader<'_>, input: Input, extend: bool) -> bool {
        let Some((page, selection)) = &mut self.selection else {
            return false;
        };
        self.book == reader.book_id()
            && *page == reader.position()
            && selection.step(reader.page_text(), input, extend)
    }

    fn selection(&self, reader: &TextReader<'_>) -> Option<Range<usize>> {
        let (page, selection) = self.selection.as_ref()?;
        if self.book != reader.book_id() || *page != reader.position() {
            return None;
        }
        let range = selection.range();
        reader.page_text().get(range.clone())?;
        Some(range)
    }

    pub fn selected<'r>(&self, reader: &'r TextReader<'_>) -> Option<&'r str> {
        reader.page_text().get(self.selection(reader)?)
    }

    pub fn clear(&mut self) -> bool {
        self.selection.take().is_some()
    }

    fn span(&self, reader: &TextReader<'_>) -> Option<(ReadingPosition, u64)> {
        let range = self.selection(reader)?;
        let mut start = reader.position();
        let end = start.byte_offset.checked_add(range.end as u64)?;
        start.byte_offset = start.byte_offset.checked_add(range.start as u64)?;
        Some((start, end))
    }

    pub fn highlight(&mut self, reader: &TextReader<'_>) -> Result<()> {
        let (start, end) = self.span(reader).ok_or(OFF_PAGE)?;
        self.add(start, Some(end), self.selected(reader).ok_or(OFF_PAGE)?)?;
        self.clear();
        Ok(())
    }

    /// At most MAX_MARKS saved entries and one live selection. The shared
    /// renderer does the page and chapter clipping, including after resize.
    pub fn ranges(&self, reader: &TextReader<'_>) -> Vec<(ReadingPosition, u64)> {
        let mut ranges = Vec::new();
        if reader.book_id() != self.book
            || ranges.try_reserve_exact(self.entries().len() + 1).is_err()
        {
            return ranges;
        }
        for mark in self.entries() {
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
