//! Whole words in one normalized chapter. A selection normally lives on one
//! page. At a page boundary, keep a bounded neighborhood of the fixed word
//! so extending or shrinking over many pages doesn't replay the chapter per
//! keystroke. The reader only moves after the candidate range is validated.
use crate::notebook::MAX_QUOTE_BYTES;
use sinopia_core::{
    BookId, Input, ReadingPosition, TextReader, controls::ReaderScreen, selection::Selection,
};

const LIMIT: &str = "Select up to 64 KiB within a chapter.";
const UNAVAILABLE: &str = "Cannot read this passage.";
type Result<T> = std::result::Result<T, &'static str>;

/// Recover a complete legacy highlight. Reject invalid or clipped UTF-8
/// endpoints. A stream may need one decoder pass to the end of this chapter.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn quotation(
    reader: &TextReader<'_>,
    start: ReadingPosition,
    end: u64,
) -> Result<String> {
    let bytes = end.checked_sub(start.byte_offset).ok_or(UNAVAILABLE)?;
    if bytes > MAX_QUOTE_BYTES as u64 {
        return Err(LIMIT);
    }
    let (at, text, _) = reader
        .selection_text(start, bytes as usize)
        .map_err(|_| UNAVAILABLE)?;
    if at != start || text.len() as u64 != bytes {
        return Err(UNAVAILABLE);
    }
    Ok(text)
}

pub(super) struct Passage {
    book: BookId,
    base: ReadingPosition,
    text: String,
    at_end: bool,
    words: Selection,
}

impl Passage {
    pub fn begin(reader: &TextReader<'_>) -> Option<Self> {
        Self::on_page(reader, Selection::new(reader.page_text())?)
    }

    pub fn drag(reader: &TextReader<'_>, from: (u16, u16), to: (u16, u16)) -> Option<Self> {
        let first = reader.page_byte_at(from.0, from.1)?;
        let last = reader.page_byte_at(to.0, to.1)?;
        Self::on_page(reader, Selection::between(reader.page_text(), first, last)?)
    }

    fn on_page(reader: &TextReader<'_>, words: Selection) -> Option<Self> {
        let range = words.range();
        if range.len() > MAX_QUOTE_BYTES {
            return None;
        }
        let base = reader.position();
        let page = reader.page_text();
        if (range.start == 0 && base.byte_offset > 0)
            || range.end == page.len()
            || page.len() > MAX_QUOTE_BYTES
        {
            // A soft wrap or a very long word can split a word across pages.
            let (first, cursor) = words.endpoints();
            return Self::around(
                reader,
                base.byte_offset + first as u64,
                base.byte_offset + cursor.start as u64,
            )
            .ok();
        }
        let mut text = String::new();
        text.try_reserve_exact(page.len()).ok()?;
        text.push_str(page);
        Some(Self {
            book: reader.book_id(),
            base,
            text,
            at_end: false,
            words,
        })
    }

    fn around(reader: &TextReader<'_>, first: u64, cursor: u64) -> Result<Self> {
        // Leave one scalar of slack on either side for UTF-8 clipping.
        const SIDE: usize = MAX_QUOTE_BYTES + 4;
        let mut base = reader.position();
        base.byte_offset = first.saturating_sub(SIDE as u64);
        let (base, text, at_end) = reader
            .selection_text(base, 2 * SIDE)
            .map_err(|_| UNAVAILABLE)?;
        let local = |offset: u64| {
            offset
                .checked_sub(base.byte_offset)
                .ok_or(UNAVAILABLE)
                .map(|n| n as usize)
        };
        let words = Selection::between(&text, local(first)?, local(cursor)?).ok_or(UNAVAILABLE)?;
        let result = Self {
            book: reader.book_id(),
            base,
            text,
            at_end,
            words,
        };
        if result.words.range().len() > MAX_QUOTE_BYTES || result.clipped(&result.words) {
            return Err(LIMIT);
        }
        Ok(result)
    }

    fn clipped(&self, words: &Selection) -> bool {
        let range = words.range();
        (range.start == 0 && self.base.byte_offset > 0)
            || (range.end == self.text.len() && !self.at_end)
    }

    fn visible(&self, reader: &TextReader<'_>) -> bool {
        let page = reader.position();
        let cursor = self.words.endpoints().1;
        self.book == reader.book_id()
            && self.base.chapter == page.chapter
            && self.base.byte_offset + (cursor.start as u64)
                < page.byte_offset + reader.page_text().len() as u64
            && self.base.byte_offset + cursor.end as u64 > page.byte_offset
    }

    pub fn selected(&self, reader: &TextReader<'_>) -> Option<&str> {
        self.visible(reader).then(|| &self.text[self.words.range()])
    }

    /// For an extended or reversed selection, look up the word under
    /// the moving cursor, even when the fixed end is on another page.
    pub fn cursor_word(&self, reader: &TextReader<'_>) -> Option<(ReadingPosition, &str)> {
        if !self.visible(reader) {
            return None;
        }
        let cursor = self.words.endpoints().1;
        let mut start = self.base;
        start.byte_offset += cursor.start as u64;
        Some((start, &self.text[cursor]))
    }

    pub fn span(&self, reader: &TextReader<'_>) -> Option<(ReadingPosition, u64)> {
        if !self.visible(reader) {
            return None;
        }
        let range = self.words.range();
        let mut start = self.base;
        start.byte_offset += range.start as u64;
        Some((start, self.base.byte_offset + range.end as u64))
    }

    pub fn step(
        &mut self,
        screen: &mut ReaderScreen<'_>,
        input: Input,
        extend: bool,
    ) -> Result<bool> {
        let reader = screen.reader();
        if !self.visible(reader) {
            return Err(UNAVAILABLE);
        }
        let mut words = self.words.clone();
        if words.step(&self.text, input, extend) {
            if !self.clipped(&words) {
                return self.commit(screen, words);
            }
        } else if (input == Input::Previous && self.base.byte_offset == 0)
            || (input == Input::Next && self.at_end)
        {
            return Ok(false);
        }
        // Preserve selection direction on a reverse drag or when shrinking.
        let (fixed, cursor) = self.words.endpoints();
        let absolute = |i: usize| self.base.byte_offset + i as u64;
        let mut next = Self::around(
            reader,
            absolute(if extend { fixed } else { cursor.start }),
            absolute(cursor.start),
        )?;
        let mut words = next.words.clone();
        if !words.step(&next.text, input, extend) {
            return match input {
                Input::Next if !next.at_end => Err(LIMIT),
                Input::Previous if next.base.byte_offset > 0 => Err(LIMIT),
                _ => Ok(false),
            };
        }
        if next.clipped(&words) {
            return Err(LIMIT);
        }
        next.commit(screen, words)?;
        *self = next;
        Ok(true)
    }

    fn commit(&mut self, screen: &mut ReaderScreen<'_>, words: Selection) -> Result<bool> {
        if words.range().len() > MAX_QUOTE_BYTES {
            return Err(LIMIT);
        }
        let mut target = self.base;
        target.byte_offset += words.endpoints().1.start as u64;
        let page = screen.reader().position().byte_offset;
        let end = page + screen.reader().page_text().len() as u64;
        if !(page..end).contains(&target.byte_offset) && !matches!(screen.restore(target), Ok(true))
        {
            return Err(UNAVAILABLE);
        }
        self.words = words;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DEFAULT_FONT;
    use sinopia_core::{EpubLimits, Frame, Publication, TextStyle};

    fn plain(text: &str) -> ReaderScreen<'_> {
        let frame = Frame::new(210, 136, 210 * 136).unwrap();
        let reader = TextReader::new(text, DEFAULT_FONT, &frame, TextStyle::new(20)).unwrap();
        ReaderScreen::new(reader, DEFAULT_FONT, 20)
    }

    #[test]
    fn reverse_drag_then_extend_and_shrink_across_a_page_break() {
        let text = "At café, déjà vu.\nTwo lines.";
        let mut screen = plain(text);
        let reader = screen.reader();
        let point = |byte| {
            (0..210)
                .map(|x| (x, 32))
                .find(|&(x, y)| reader.page_byte_at(x, y) == Some(byte))
                .unwrap()
        };
        let mut selection =
            Passage::drag(reader, point(text.find("déjà").unwrap()), point(3)).unwrap();
        assert_eq!(selection.selected(reader), Some("café, déjà"));
        assert!(selection.step(&mut screen, Input::Previous, true).unwrap());
        assert_eq!(selection.selected(screen.reader()), Some("At café, déjà"));
        assert!(!selection.step(&mut screen, Input::Previous, true).unwrap());
        assert!(selection.step(&mut screen, Input::Next, false).unwrap());
        assert_eq!(selection.selected(screen.reader()), Some("café"));

        let text = "En été, café.\n\nUne  autre ligne\tavec une école.\n".repeat(12);
        let mut screen = plain(&text);
        let mut selection = Passage::begin(screen.reader()).unwrap();
        let first = screen.anchor();
        for _ in 0..24 {
            assert!(selection.step(&mut screen, Input::Next, true).unwrap());
            let (start, end) = selection.span(screen.reader()).unwrap();
            assert_eq!(start, first);
            assert_eq!(
                selection.selected(screen.reader()),
                Some(&text[..end as usize])
            );
        }
        assert_ne!(screen.reader().position(), first);
        let mut reverse = Passage::begin(screen.reader()).unwrap();
        let (_, right) = reverse.span(screen.reader()).unwrap();
        for _ in 0..24 {
            if !reverse.step(&mut screen, Input::Previous, true).unwrap() {
                break;
            }
            let (start, end) = reverse.span(screen.reader()).unwrap();
            assert_eq!(end, right);
            assert_eq!(
                reverse.selected(screen.reader()),
                Some(&text[start.byte_offset as usize..right as usize])
            );
        }
        assert_eq!(screen.reader().position(), first);
        assert!(reverse.step(&mut screen, Input::Next, true).unwrap());
        assert_eq!(
            reverse.selected(screen.reader()),
            Some(&text[3..right as usize])
        );
    }

    #[test]
    fn streamed_epub_selection_stops_at_chapter_and_retains_normalized_bytes() {
        let bytes = include_bytes!("../../../../examples/northern-reach.epub");
        let limits = EpubLimits {
            collected_chapter_bytes: 1,
            ..EpubLimits::embedded()
        };
        let book = Publication::with_limits(&bytes[..], limits).unwrap();
        assert!(book.open_chapter(0).is_err());
        let frame = Frame::new(220, 144, 220 * 144).unwrap();
        let reader =
            TextReader::from_publication(book.into(), 0, DEFAULT_FONT, &frame, TextStyle::new(20))
                .unwrap();
        let mut screen = ReaderScreen::new(reader, DEFAULT_FONT, 20);
        let mut passage = Passage::begin(screen.reader()).unwrap();
        let first = screen.anchor();
        for _ in 0..500 {
            if !passage.step(&mut screen, Input::Next, true).unwrap() {
                break;
            }
        }
        let last = screen.anchor();
        assert_ne!(first, last);
        assert_eq!(first.chapter, last.chapter);
        assert!(!passage.step(&mut screen, Input::Next, true).unwrap());
        assert_eq!(screen.anchor(), last);
        let (start, end) = passage.span(screen.reader()).unwrap();
        let quote = quotation(screen.reader(), start, end).unwrap();
        assert_eq!(start, first);
        assert!(quote.contains("Ridge Road") && quote.ends_with("the harbour"));
        assert_eq!(passage.selected(screen.reader()), Some(quote.as_str()));
        let (at, word) = passage.cursor_word(screen.reader()).unwrap();
        assert_eq!(word, "harbour");
        assert_eq!(at.byte_offset + word.len() as u64, end);
        let mut overlay = sinopia_core::dictionary::DictionaryOverlay::default();
        assert_eq!(
            overlay.open_word(screen.reader(), at, word),
            sinopia_core::controls::Change::Opened
        );
        assert_eq!(overlay.selected_word(screen.reader()), Some("harbour"));
        assert_eq!(screen.anchor(), last);
        assert!(passage.step(&mut screen, Input::Previous, true).unwrap());
        assert!(passage.selected(screen.reader()).unwrap().ends_with("the"));
    }

    #[test]
    fn selection_context_is_bounded_even_on_a_large_plain_document() {
        let text = "abc ".repeat(128 << 10);
        let screen = plain(&text);
        // Exclude the document, reader, font, frame, stack and OS allocations.
        let mut selection = None;
        let usage = allocation_counter::measure(|| {
            selection = Some(Passage::around(screen.reader(), 160_000, 160_004).unwrap());
        });
        let window = selection.unwrap();
        assert_eq!(&window.text[window.words.range()], "abc abc");
        assert!(
            usage.bytes_max <= 2 * (MAX_QUOTE_BYTES as u64 + 4) + 1024,
            "{usage:?}"
        );
        eprintln!("Peak selection context: {} bytes", usage.bytes_max);
    }

    #[test]
    fn invalid_or_oversize_endpoints_do_not_change_selection_or_position() {
        let text = format!("été{}bleu", " ".repeat(MAX_QUOTE_BYTES));
        let mut screen = plain(&text);
        let start = screen.anchor();
        let mut passage = Passage::begin(screen.reader()).unwrap();
        assert_eq!(passage.step(&mut screen, Input::Next, true), Err(LIMIT));
        assert_eq!(screen.anchor(), start);
        assert_eq!(passage.selected(screen.reader()), Some("été"));
        let reader = screen.reader();
        assert_eq!(quotation(reader, start, 1), Err(UNAVAILABLE));
        assert_eq!(quotation(reader, start, 5).unwrap(), "été");
        assert_eq!(
            quotation(
                reader,
                ReadingPosition {
                    byte_offset: 1,
                    ..start
                },
                5
            ),
            Err(UNAVAILABLE)
        );
        assert_eq!(quotation(reader, start, u64::MAX), Err(LIMIT));
        assert_eq!(
            quotation(
                reader,
                ReadingPosition {
                    chapter: Some(0),
                    ..start
                },
                5
            ),
            Err(UNAVAILABLE)
        );
        let other = plain("Other");
        assert!(passage.selected(other.reader()).is_none());
    }
}
