//! Non-destructive global pagination and normalized-text location scans.
use super::{EpubError, Pages, ReadingPosition, Source, TextReader, Window};
use alloc::rc::Rc;

#[derive(PartialEq)]
enum SourceKey {
    Plain(usize, usize),
    Epub(usize),
    Stream(usize),
}

enum Target {
    Page(usize),
    Count { percent: u8, total: u64 },
    Locate(u64),
    Done,
}

/// Resolve a destination without touching the visible page, its index or
/// the reader cache. Apply the resulting position separately through the
/// normal navigation path. Drop the scan on cancellation or reflow.
///
/// Retains one decoder and a sliding window, independent of the number of
/// pages and chapters. Page scans use a single page of lookahead (up to
/// 32 KiB of streamed text plus decoder output and paragraph context).
pub struct Jump {
    target: Target,
    source: Option<SourceKey>,
    chapter: usize,
    chapter_only: bool,
    offset: usize,
    window: Option<Window>,
    position: Option<ReadingPosition>,
}

impl Jump {
    /// One-based page number across all readable chapters at this layout.
    pub fn page(number: usize) -> Self {
        Self::new(if number == 0 {
            Target::Done
        } else {
            Target::Page(number)
        })
    }

    /// One-based page within a zero-based EPUB chapter. The scan starts
    /// at that chapter and cannot fall through to the next section.
    pub fn chapter_page(chapter: usize, number: usize) -> Self {
        Self {
            chapter,
            chapter_only: true,
            ..Self::page(number)
        }
    }

    /// Whole-book percentage in 0..=100. Count normalized Unicode scalars,
    /// then find the next non-whitespace character, falling back to the
    /// last readable character at the end of the book.
    pub fn percent(percent: u8) -> Self {
        Self::new(if percent > 100 {
            Target::Done
        } else {
            Target::Count { percent, total: 0 }
        })
    }

    fn new(target: Target) -> Self {
        Self {
            target,
            source: None,
            chapter: 0,
            chapter_only: false,
            offset: 0,
            window: None,
            position: None,
        }
    }

    /// Available only on completion. None at completion means out of range
    /// or no readable text.
    pub fn position(&self) -> Option<ReadingPosition> {
        if matches!(self.target, Target::Done) {
            self.position
        } else {
            None
        }
    }

    /// Return true when complete. Pass the same reader and unchanged layout
    /// on every call. A step measures at most one page and decodes at most
    /// one 4 KiB ZIP block plus bounded pending XML. A percentage step on
    /// resident text visits at most 4 KiB. Drop the scan on a read error.
    pub fn advance(&mut self, reader: &TextReader<'_>) -> Result<bool, EpubError> {
        if matches!(self.target, Target::Done) {
            return Ok(true);
        }
        // As with Find, avoid hashing a whole text file on the first tick.
        let source = match &reader.source {
            Source::Plain(text) => SourceKey::Plain(text.as_ptr() as usize, text.len()),
            Source::Epub(book) => SourceKey::Epub(Rc::as_ptr(book) as usize),
            Source::Stream(book, _) => SourceKey::Stream(Rc::as_ptr(book) as usize),
        };
        if self.source.as_ref().is_some_and(|old| *old != source) {
            return Err(EpubError::Chapter);
        }
        if self.chapter_only && self.source.is_none() {
            if self.chapter >= reader.chapter_count() {
                self.target = Target::Done;
                return Ok(true);
            }
            if let Source::Epub(book) = &reader.source {
                self.offset = book.chapters()[self.chapter].start;
            }
        }
        self.source = Some(source);
        if let Source::Stream(book, _) = &reader.source
            && self.window.is_none()
        {
            #[cfg(feature = "illustrations")]
            if book.illustrations && matches!(self.target, Target::Page(_)) {
                self.window = Some(book.illustrated_window(self.chapter)?);
            }
            if self.window.is_none() {
                self.window = Some(book.search_window(self.chapter)?);
            }
        }
        let done = if let Target::Page(remaining) = self.target {
            self.page_step(reader, remaining)?
        } else {
            self.percent_step(reader)?
        };
        if done {
            self.target = Target::Done;
            self.window = None;
        }
        Ok(done)
    }

    fn page_step(&mut self, reader: &TextReader<'_>, remaining: usize) -> Result<bool, EpubError> {
        if let Source::Stream(book, _) = &reader.source {
            let w = self.window.as_mut().ok_or(EpubError::Chapter)?;
            if w.done() && w.end() == self.offset {
                self.chapter += 1;
                self.window = None;
                self.offset = 0;
                return Ok(self.chapter_only || self.chapter == book.spine().len());
            }
            let Some(end) = Pages::layout_ready(w, &reader.metrics, self.offset, None)? else {
                // Retain two line feeds or a UTF-8 paragraph separator.
                w.scan_step(book, self.offset.saturating_sub(3))?;
                return Ok(false);
            };
            if remaining == 1 {
                self.position = Some(ReadingPosition {
                    chapter: Some(self.chapter as u32),
                    byte_offset: self.offset as u64,
                });
                return Ok(true);
            }
            self.offset = end;
        } else {
            if self.chapter_only
                && let Source::Epub(book) = &reader.source
                && book.chapter_at(self.offset) != self.chapter
            {
                return Ok(true);
            }
            if remaining == 1 {
                self.position = Some(reader.position_at(self.offset));
                return Ok(true);
            }
            let Some(line) = reader.lines(self.offset).last() else {
                return Ok(true);
            };
            self.offset = line.end;
            if self.offset == reader.source.text().len() {
                return Ok(true);
            }
        }
        self.target = Target::Page(remaining - 1);
        Ok(false)
    }

    fn percent_step(&mut self, reader: &TextReader<'_>) -> Result<bool, EpubError> {
        let (base, text, last) = if let Source::Stream(book, _) = &reader.source {
            let w = self.window.as_mut().ok_or(EpubError::Chapter)?;
            w.search_step(book)?;
            (w.base, w.section.text(), w.done())
        } else {
            let text = reader.source.text();
            let end = text.floor_char_boundary(self.offset.saturating_add(4096));
            let start = self.offset;
            self.offset = end;
            (start, &text[start..end], end == text.len())
        };
        match &mut self.target {
            Target::Locate(remaining) => {
                let mut found = false;
                let mut candidate = None;
                for (byte, ch) in text.char_indices() {
                    if !ch.is_whitespace() {
                        candidate = Some(base + byte);
                        if *remaining == 0 {
                            found = true;
                            break;
                        }
                    }
                    *remaining = remaining.saturating_sub(1);
                }
                if let Some(at) = candidate {
                    self.position = Some(if reader.publication().is_some() {
                        ReadingPosition {
                            chapter: Some(self.chapter as u32),
                            byte_offset: at as u64,
                        }
                    } else {
                        reader.position_at(at)
                    });
                }
                if found {
                    return Ok(true);
                }
            }
            Target::Count { total, .. } => {
                *total = total
                    .checked_add(text.chars().count() as u64)
                    .ok_or(EpubError::Limit)?;
            }
            _ => unreachable!(),
        }
        if !last {
            return Ok(false);
        }
        self.window = None;
        self.offset = 0;
        self.chapter += 1;
        if reader
            .publication()
            .is_some_and(|b| self.chapter < b.spine().len())
        {
            return Ok(false);
        }
        if let Target::Count { percent, total } = self.target {
            if total == 0 {
                return Ok(true);
            }
            self.target = Target::Locate((u128::from(percent) * u128::from(total) / 100) as u64);
            self.chapter = 0;
            return Ok(false);
        }
        Ok(true)
    }
}
