//! Incremental, left-to-right layout. Source ranges refer to the original
//! plain text or normalized EPUB text, including consumed whitespace.
use crate::{
    BookId, Epub, EpubError, Frame, Input, PixelFormat, Publication, ReadingPosition, View,
    epub::Window,
};
mod pages;
use ab_glyph::{Font, FontRef, GlyphId, PxScaleFont, ScaleFont, point};
use alloc::{borrow::Cow, boxed::Box, rc::Rc, vec::Vec};
use core::{cell::OnceCell, fmt, ops::Range};
use pages::Pages;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextStyle {
    /// Em size in physical pixels.
    pub font_size: u16,
    pub margin: u16,
    /// Additional pixels between consecutive ascent-to-descent boxes.
    pub line_gap: u16,
}

impl TextStyle {
    pub fn new(font_size: u16) -> Self {
        Self {
            font_size,
            margin: font_size.saturating_add(font_size / 4),
            line_gap: font_size / 4,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextError {
    InvalidFont,
    InvalidSize,
    PageTooSmall,
}

impl fmt::Display for TextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidFont => "could not read font metrics from the font file",
            Self::InvalidSize => "font size must be positive",
            Self::PageTooSmall => "page is too small for the font size and margins",
        })
    }
}

impl core::error::Error for TextError {}

type Typeface<'a> = PxScaleFont<FontRef<'a>>;

enum Source<'a> {
    Plain(Cow<'a, str>),
    Epub(Rc<Epub>),
    Stream(Rc<Publication<'a>>, Box<Pages>),
}

impl Source<'_> {
    fn text(&self) -> &str {
        match self {
            Self::Plain(text) => text,
            Self::Epub(book) => book.text(),
            Self::Stream(_, pages) => &pages.visible.text,
        }
    }
}

struct Line {
    end: usize,
    top: usize,
    heading: bool,
}

struct Metrics<'a> {
    layout_id: u64,
    font_size: u16,
    font: Typeface<'a>,
    margin: usize,
    width: f32,
    height: usize,
    gap: usize,
    heading_font: Option<Box<Typeface<'a>>>,
    first_inset: usize,
}

/// Owns or borrows text and borrows the font. Streamed chapters retain
/// a bounded page index and an independent snapshot of the visible page.
pub struct TextReader<'a> {
    source: Source<'a>,
    id: OnceCell<BookId>,
    metrics: Metrics<'a>,
    page_ends: Vec<usize>,
    page: usize,
    visible: Vec<Line>,
}

impl<'a> TextReader<'a> {
    /// Applied body size in panel pixels for accessible reading overlays.
    pub fn font_size(&self) -> u16 {
        self.metrics.font_size
    }

    /// Use the same panel dimensions for layout and subsequent renders.
    pub fn new(
        text: impl Into<Cow<'a, str>>,
        font_bytes: &'a [u8],
        frame: &Frame,
        style: TextStyle,
    ) -> Result<Self, TextError> {
        Self::with_first_page_inset(text, font_bytes, frame, style, 0)
    }

    /// Reserve extra space above the first line for a host-drawn heading.
    pub fn with_first_page_inset(
        text: impl Into<Cow<'a, str>>,
        font_bytes: &'a [u8],
        frame: &Frame,
        style: TextStyle,
        inset: u16,
    ) -> Result<Self, TextError> {
        Self::build(Source::Plain(text.into()), font_bytes, frame, style, inset)
    }

    /// Reuse the parsed publication across font and viewport changes.
    pub fn from_epub(
        book: Rc<Epub>,
        font_bytes: &'a [u8],
        frame: &Frame,
        style: TextStyle,
    ) -> Result<Self, TextError> {
        Self::build(Source::Epub(book), font_bytes, frame, style, 0)
    }

    /// Open directly at a spine item. Pagination and byte ranges are local
    /// to that item. Empty items are skipped without renumbering the spine.
    pub fn from_publication(
        book: Rc<Publication<'a>>,
        chapter: usize,
        font_bytes: &'a [u8],
        frame: &Frame,
        style: TextStyle,
    ) -> Result<Self, EpubError> {
        Self::open_chapter(
            book,
            chapter,
            font_bytes,
            (frame.width(), frame.height()),
            style,
        )
    }

    fn open_chapter(
        book: Rc<Publication<'a>>,
        chapter: usize,
        font_bytes: &'a [u8],
        panel: (usize, usize),
        style: TextStyle,
    ) -> Result<Self, EpubError> {
        if chapter >= book.spine().len() {
            return Err(EpubError::Chapter);
        }
        let section = book
            .first_readable(chapter..book.spine().len())?
            .ok_or(EpubError::Empty)?;
        let mut metrics =
            Metrics::new(font_bytes, panel, style, 0, true).map_err(EpubError::Layout)?;
        if book.cache.is_some() {
            // Page breaks depend on the actual font, even at identical em sizes.
            let mut id = BookId(u64::from(crc32fast::hash(font_bytes)));
            id.feed(b"layout-v1");
            for value in [
                panel.0,
                panel.1,
                style.font_size.into(),
                style.margin.into(),
                style.line_gap.into(),
            ] {
                id.feed(&(value as u64).to_le_bytes());
            }
            metrics.layout_id = id.0;
        }
        let pages = Pages::new(section, &book, &metrics)?;
        Ok(Self {
            source: Source::Stream(book, Box::new(pages)),
            id: OnceCell::new(),
            metrics,
            page_ends: Vec::new(),
            page: 0,
            visible: Vec::new(),
        })
    }

    fn build(
        source: Source<'a>,
        font_bytes: &'a [u8],
        frame: &Frame,
        style: TextStyle,
        inset: u16,
    ) -> Result<Self, TextError> {
        let metrics = Metrics::new(
            font_bytes,
            (frame.width(), frame.height()),
            style,
            inset,
            !matches!(source, Source::Plain(_)),
        )?;
        let mut reader = Self {
            source,
            id: OnceCell::new(),
            metrics,
            page_ends: Vec::new(),
            page: 0,
            visible: Vec::new(),
        };
        reader.layout(0);
        Ok(reader)
    }

    /// Rebuild the layout around a source position, keeping the old page on
    /// failure. Streamed books reuse the open publication and its cache.
    pub fn try_reflow(
        &mut self,
        font_bytes: &'a [u8],
        frame: &Frame,
        style: TextStyle,
        anchor: ReadingPosition,
    ) -> Result<bool, EpubError> {
        self.reflow(font_bytes, (frame.width(), frame.height()), style, anchor)
    }

    /// Apply a book's preferred style before the host restores progress.
    /// Reuse the reader's panel geometry without borrowing a display buffer.
    pub fn try_restyle(
        &mut self,
        font_bytes: &'a [u8],
        style: TextStyle,
    ) -> Result<bool, EpubError> {
        let margins = 2 * self.metrics.margin;
        let panel = (
            self.metrics.width as usize + margins,
            self.metrics.height + margins,
        );
        self.reflow(font_bytes, panel, style, self.position())
    }

    fn reflow(
        &mut self,
        font_bytes: &'a [u8],
        panel: (usize, usize),
        style: TextStyle,
        anchor: ReadingPosition,
    ) -> Result<bool, EpubError> {
        if let Source::Stream(book, pages) = &self.source {
            // Only commit once all fallible reads for the new page succeed.
            let mut next =
                Self::open_chapter(book.clone(), pages.chapter, font_bytes, panel, style)?;
            if !next.try_restore_position(anchor)? {
                return Ok(false);
            }
            *self = next;
            return Ok(true);
        }

        // Contiguous text needs no further I/O. Validate before discarding
        // page breaks so even owned plain text never needs a second copy.
        if self.position_offset(anchor).is_none() {
            return Ok(false);
        }
        self.metrics = Metrics::new(
            font_bytes,
            panel,
            style,
            self.metrics.first_inset as u16,
            matches!(self.source, Source::Epub(_)),
        )
        .map_err(EpubError::Layout)?;
        self.page_ends.clear();
        self.layout(0);
        Ok(self.restore_local(anchor))
    }

    /// Borrow the title already decoded at open time. No additional file I/O.
    pub fn title(&self) -> Option<&str> {
        let title = match &self.source {
            Source::Plain(_) => return None,
            Source::Stream(book, _) => book.title(),
            Source::Epub(book) => book.title(),
        }
        .trim();
        (!title.is_empty()).then_some(title)
    }

    /// Compute the local content key at most once per layout, on demand.
    pub fn book_id(&self) -> BookId {
        *self.id.get_or_init(|| match &self.source {
            Source::Plain(text) => BookId::for_source(text, None),
            Source::Stream(book, _) => book.book_id(),
            Source::Epub(book) => BookId::for_source(book.text(), Some(book)),
        })
    }

    /// Anchor the first byte of the visible page.
    pub fn position(&self) -> ReadingPosition {
        let at = self.page_range().start;
        match &self.source {
            Source::Stream(_, section) => ReadingPosition {
                chapter: Some(section.chapter as u32),
                byte_offset: at as u64,
            },
            Source::Plain(_) => ReadingPosition {
                chapter: None,
                byte_offset: at as u64,
            },
            Source::Epub(book) => {
                let index = book.chapter_at(at);
                ReadingPosition {
                    chapter: Some(index as u32),
                    byte_offset: (at - book.chapters()[index].start) as u64,
                }
            }
        }
    }

    /// Resolve a stored position without doing layout. Hosts that index in
    /// batches can use this with page_at() as the index grows. Validating
    /// a byte outside the window may replay the chapter up to that byte.
    pub fn position_offset(&self, position: ReadingPosition) -> Option<usize> {
        let text = self.source.text();
        let range = match (&self.source, position.chapter) {
            (Source::Plain(_), None) => 0..text.len(),
            (Source::Stream(book, pages), Some(i)) if pages.chapter == i as usize => {
                let offset = usize::try_from(position.byte_offset).ok()?;
                return pages.valid(book, offset).ok()?.then_some(offset);
            }
            (Source::Epub(book), Some(index)) => {
                let i = usize::try_from(index).ok()?;
                let chapters = book.chapters();
                let start = chapters.get(i)?.start;
                start..chapters.get(i + 1).map_or(text.len(), |next| next.start)
            }
            _ => return None,
        };
        let offset = usize::try_from(position.byte_offset).ok()?;
        let at = range.start.checked_add(offset)?;
        (text.is_char_boundary(at) && (at < range.end || text.is_empty())).then_some(at)
    }

    /// Index through the target and show its page. Returns false for an
    /// invalid position, leaving the existing page unchanged.
    pub fn restore_position(&mut self, position: ReadingPosition) -> bool {
        self.try_restore_position(position).unwrap_or(false)
    }

    /// As restore_position, but reports storage and decoding errors while
    /// advancing the stream or loading a different spine item.
    pub fn try_restore_position(&mut self, position: ReadingPosition) -> Result<bool, EpubError> {
        if let Source::Stream(book, current) = &mut self.source {
            let (Some(index), Ok(at)) = (
                position.chapter.map(|i| i as usize),
                usize::try_from(position.byte_offset),
            ) else {
                return Ok(false);
            };
            if index == current.chapter {
                return current.restore(book, &self.metrics, at);
            }
            if index >= book.spine().len() {
                return Ok(false);
            }
            let Some(window) = book.reader_window(index, 0)? else {
                return Ok(false);
            };
            let mut next = Pages::new(window, book, &self.metrics)?;
            if !next.restore(book, &self.metrics, at)? {
                return Ok(false);
            }
            **current = next;
            return Ok(true);
        }
        Ok(self.restore_local(position))
    }

    fn restore_local(&mut self, position: ReadingPosition) -> bool {
        let Some(at) = self.position_offset(position) else {
            return false;
        };
        if self.source.text().is_empty() {
            return true;
        }
        while self.page_ends.last().is_some_and(|&end| end <= at) {
            if !self.index_next() {
                return false;
            }
        }
        if let Some(page) = self.page_at(at) {
            self.go_to_page(page);
            return true;
        }
        false
    }

    /// Includes consumed line separators. Publication ranges are chapter-local.
    /// Empty plain text has one empty page.
    pub fn page_range(&self) -> Range<usize> {
        if let Source::Stream(_, pages) = &self.source {
            return pages.visible.range.clone();
        }
        self.start_of(self.page)..self.page_ends[self.page]
    }

    pub fn page_text(&self) -> &str {
        if let Source::Stream(_, pages) = &self.source {
            return &pages.visible.text;
        }
        &self.source.text()[self.page_range()]
    }

    fn visible_lines(&self) -> (usize, &[Line]) {
        match &self.source {
            Source::Stream(_, pages) => (0, &pages.visible.lines),
            _ => (self.start_of(self.page), &self.visible),
        }
    }

    /// Page-relative UTF-8 byte under a pixel. Use the rendered line box
    /// and glyph advances, so spaces between lines and after text miss.
    pub(crate) fn page_byte_at(&self, x: u16, y: u16) -> Option<usize> {
        let x = usize::from(x).checked_sub(self.metrics.margin)? as f32 + 0.5;
        let y = usize::from(y).checked_sub(self.metrics.margin)?;
        if x >= self.metrics.width || y >= self.metrics.height {
            return None;
        }
        let (start, lines) = self.visible_lines();
        let i = lines.partition_point(|line| line.top <= y).checked_sub(1)?;
        let line = &lines[i];
        let font = self.metrics.typeface(line.heading);
        if (y - line.top) as f32 >= font.height() {
            return None;
        }
        let from = if i == 0 { start } else { lines[i - 1].end };
        let text = self.source.text()[from..line.end].trim_end();
        let mut pen = Pen::default();
        for (at, ch) in text.char_indices() {
            if let Some((_, origin)) = pen.advance(font, ch)
                && (origin..pen.x).contains(&x)
            {
                return Some(from - start + at);
            }
        }
        None
    }

    /// Draw the existing page with a page-relative UTF-8 range underlined.
    pub(crate) fn render_selection(&self, frame: &mut Frame, selection: Option<Range<usize>>) {
        frame.clear();
        let (mut start, lines) = self.visible_lines();
        let page_start = start;
        for line in lines {
            let end = line.end;
            let font = self.metrics.typeface(line.heading);
            let left = self.metrics.margin;
            let top = self.metrics.margin + line.top;
            let baseline = top as f32 + font.ascent();
            let text = self.source.text()[start..end].trim_end();
            draw_line(frame, font, left, baseline, text, None);
            if let Some(word) = &selection {
                let relative = start - page_start;
                let from = word.start.saturating_sub(relative);
                let to = word.end.saturating_sub(relative).min(text.len());
                if from < to {
                    underline(frame, font, left, top, text, from..to);
                }
            }
            start = end;
        }
    }

    /// Page numbers, byte ranges and indexing refer to the active chapter.
    pub fn is_chapter_layout(&self) -> bool {
        matches!(self.source, Source::Stream(..))
    }

    pub fn is_first(&self) -> bool {
        match &self.source {
            Source::Stream(book, pages) => {
                pages.visible.number == 0 && !book.possible(0..pages.chapter)
            }
            _ => self.page == 0,
        }
    }

    pub fn is_last(&self) -> bool {
        match &self.source {
            Source::Stream(book, pages) => {
                pages.last() && !book.possible(pages.chapter + 1..book.spine().len())
            }
            _ => self.page_range().end == self.source.text().len(),
        }
    }

    fn replace_section(&mut self, window: Window, last: bool) -> Result<bool, EpubError> {
        let Source::Stream(book, current) = &mut self.source else {
            unreachable!()
        };
        let mut next = Pages::new(window, book, &self.metrics)?;
        if last {
            let count = next
                .index_more(book, &self.metrics, usize::MAX)?
                .ok_or(EpubError::Limit)?;
            next.go(book, &self.metrics, count - 1)?;
        }
        **current = next;
        Ok(true)
    }

    /// Direct chapter navigation. Streamed books jump without laying out earlier
    /// chapters. Eager EPUBs index forward only up to the target chapter start.
    pub fn go_to_chapter(&mut self, index: usize) -> Result<bool, EpubError> {
        if let Source::Epub(book) = &self.source {
            let start = book.chapters().get(index).ok_or(EpubError::Chapter)?.start;
            while self.page_ends.last().is_some_and(|&end| end <= start) {
                if !self.index_next() {
                    return Ok(false);
                }
            }
            return Ok(self
                .page_at(start)
                .is_some_and(|page| self.go_to_page(page)));
        }
        let Source::Stream(book, current) = &self.source else {
            return Err(EpubError::Chapter);
        };
        if index >= book.spine().len() {
            return Err(EpubError::Chapter);
        }
        if index == current.chapter {
            return self.try_go_to_page(1);
        }
        let Some(next) = book.first_readable(index..book.spine().len())? else {
            return Ok(false);
        };
        if next.section.index == current.chapter {
            return self.try_go_to_page(1);
        }
        self.replace_section(next, false)
    }

    /// A failed chapter transition leaves the current page intact.
    pub fn try_turn(&mut self, input: Input) -> Result<bool, EpubError> {
        if let Source::Stream(book, current) = &mut self.source {
            let next = match input {
                Input::Previous if current.visible.number > 0 => {
                    return current.go(book, &self.metrics, current.visible.number - 1);
                }
                Input::Next if !current.last() => {
                    current.next(book, &self.metrics)?;
                    return Ok(true);
                }
                Input::Next => book.first_readable(current.chapter + 1..book.spine().len())?,
                Input::Previous => book.first_readable((0..current.chapter).rev())?,
            };
            let Some(next) = next else { return Ok(false) };
            return self.replace_section(next, input == Input::Previous);
        }
        if input == Input::Previous && self.page > 0 {
            return Ok(self.go_to_page(self.page));
        }
        if input == Input::Next && self.page_range().end < self.source.text().len() {
            self.layout(self.page + 1);
            return Ok(true);
        }
        Ok(false)
    }

    /// Zero-based index in the linear XHTML spine or eager chapter list.
    pub fn chapter_index(&self) -> Option<usize> {
        match &self.source {
            Source::Plain(_) => None,
            Source::Stream(_, section) => Some(section.chapter),
            Source::Epub(book) => Some(book.chapter_at(self.start_of(self.page))),
        }
    }

    /// Number of chapters in the linear XHTML spine or eager chapter list.
    /// Returns 0 for plain text.
    pub fn chapter_count(&self) -> usize {
        match &self.source {
            Source::Plain(_) => 0,
            Source::Stream(book, _) => book.spine().len(),
            Source::Epub(book) => book.chapters().len(),
        }
    }

    /// Read-only chapter label without archive I/O. Uses the decoded heading
    /// or document title for the active streamed chapter when available.
    pub fn chapter_label(&self, index: usize) -> Option<&str> {
        match &self.source {
            Source::Plain(_) => None,
            Source::Stream(book, section) => {
                if index == section.chapter {
                    Some(&section.title)
                } else {
                    book.spine().get(index).map(|item| item.title.as_str())
                }
            }
            Source::Epub(book) => book.chapters().get(index).map(|c| c.title.as_str()),
        }
    }

    fn start_of(&self, page: usize) -> usize {
        if page == 0 {
            0
        } else {
            self.page_ends[page - 1]
        }
    }

    fn lines(&self, at: usize) -> impl Iterator<Item = Line> + '_ {
        let text = self.source.text();
        let book = match &self.source {
            Source::Epub(book) => Some(book),
            Source::Plain(_) => None,
            Source::Stream(..) => unreachable!("streamed chapters use their own cursor"),
        };
        let end = book
            .and_then(|b| b.chapters().get(b.chapter_at(at) + 1))
            .map_or(text.len(), |c| c.start);
        self.metrics
            .lines(&text[..end], at, book.is_some(), move |i| {
                book.is_some_and(|b| b.is_heading(i))
            })
    }

    // The caller has either indexed this page or reached it via Next.
    fn layout(&mut self, page: usize) {
        self.page = page;
        let mut lines = core::mem::take(&mut self.visible);
        lines.clear();
        lines.extend(self.lines(self.start_of(page)));
        if page == self.page_ends.len() {
            self.page_ends.push(lines.last().map_or(0, |line| line.end));
        }
        self.visible = lines;
    }

    fn index_next(&mut self) -> bool {
        let start = self.start_of(self.page_ends.len());
        let Some(line) = self.lines(start).last() else {
            return false;
        };
        self.page_ends.push(line.end);
        true
    }

    /// Number of pages already available for direct selection in this layout.
    pub fn indexed_pages(&self) -> usize {
        match &self.source {
            Source::Stream(_, pages) => pages.indexed_pages(),
            _ => self.page_ends.len(),
        }
    }

    /// Index up to `limit` additional pages without moving or drawing.
    /// Returns the total page count once the end is known.
    pub fn index_more(&mut self, limit: usize) -> Option<usize> {
        self.try_index_more(limit).ok().flatten()
    }

    /// Report late storage, XML and CRC failures during lookahead.
    pub fn try_index_more(&mut self, limit: usize) -> Result<Option<usize>, EpubError> {
        if let Source::Stream(book, pages) = &mut self.source {
            return pages.index_more(book, &self.metrics, limit);
        }
        for _ in 0..limit {
            if !self.index_next() {
                break;
            }
        }
        Ok((self.page_ends.last() == Some(&self.source.text().len()))
            .then_some(self.page_ends.len()))
    }

    /// Select an indexed page by its one-based number.
    pub fn go_to_page(&mut self, number: usize) -> bool {
        self.try_go_to_page(number).unwrap_or(false)
    }

    pub fn try_go_to_page(&mut self, number: usize) -> Result<bool, EpubError> {
        if number == 0 {
            return Ok(false);
        }
        if let Source::Stream(book, pages) = &mut self.source {
            return pages.go(book, &self.metrics, number - 1);
        }
        if number > self.page_ends.len() || number == self.page + 1 {
            return Ok(false);
        }
        self.layout(number - 1);
        Ok(true)
    }

    /// Find the indexed page containing a source byte after reflow.
    pub fn page_at(&self, byte: usize) -> Option<usize> {
        self.try_page_at(byte).ok().flatten()
    }

    pub fn try_page_at(&self, byte: usize) -> Result<Option<usize>, EpubError> {
        if let Source::Stream(book, pages) = &self.source {
            return pages.page_at(book, &self.metrics, byte);
        }
        let page = self.page_ends.partition_point(|&end| end <= byte);
        Ok((page < self.page_ends.len()).then_some(page + 1))
    }
}

impl<'a> Metrics<'a> {
    fn new(
        font_bytes: &'a [u8],
        panel: (usize, usize),
        style: TextStyle,
        inset: u16,
        epub: bool,
    ) -> Result<Self, TextError> {
        if style.font_size == 0 {
            return Err(TextError::InvalidSize);
        }
        let face = FontRef::try_from_slice(font_bytes).map_err(|_| TextError::InvalidFont)?;
        let em = face.units_per_em().ok_or(TextError::InvalidFont)?;
        let scale = f32::from(style.font_size) * face.height_unscaled() / em;
        if !scale.is_finite() || scale <= 0.0 {
            return Err(TextError::InvalidFont);
        }

        let margin = usize::from(style.margin);
        let width = panel.0.saturating_sub(2 * margin);
        let height = panel.1.saturating_sub(2 * margin);
        let first_inset = usize::from(inset);
        if width == 0 || (height.saturating_sub(first_inset) as f32) < scale {
            return Err(TextError::PageTooSmall);
        }
        let heading_font =
            epub.then(|| Box::new(face.clone().into_scaled((scale * 1.35).min(height as f32))));
        Ok(Self {
            layout_id: 0,
            font_size: style.font_size,
            font: face.into_scaled(scale),
            margin,
            width: width as f32,
            height,
            gap: usize::from(style.line_gap),
            heading_font,
            first_inset,
        })
    }

    fn typeface(&self, heading: bool) -> &Typeface<'a> {
        if heading && let Some(face) = &self.heading_font {
            return face;
        }
        &self.font
    }

    fn lines<'b>(
        &'b self,
        text: &'b str,
        mut at: usize,
        epub: bool,
        is_heading: impl Fn(usize) -> bool + 'b,
    ) -> impl Iterator<Item = Line> + 'b {
        let mut top = if at == 0 { self.first_inset } else { 0 };
        let chapter_end = text.len();
        core::iter::from_fn(move || {
            if at >= chapter_end {
                return None;
            }
            let heading = is_heading(at);
            let font = self.typeface(heading);
            let scale = font.height();
            if (self.height.saturating_sub(top) as f32) < scale {
                return None;
            }
            let y = top;
            let whole = scale as usize;
            top += whole + usize::from(scale > whole as f32) + self.gap;
            at += line_len(font, &text[at..chapter_end], self.width);
            // Paragraph spacing at a page boundary belongs to the previous page.
            if epub && (self.height.saturating_sub(top) as f32) < self.font.height() {
                while at < chapter_end && text.as_bytes()[at] == b'\n' {
                    at += 1;
                }
            }
            Some(Line {
                end: at,
                top: y,
                heading,
            })
        })
    }
}

impl View for TextReader<'_> {
    fn page_number(&self) -> Option<usize> {
        Some(match &self.source {
            Source::Stream(_, p) => p.visible.number + 1,
            _ => self.page + 1,
        })
    }

    fn chapter_title(&self) -> Option<&str> {
        match &self.source {
            Source::Plain(_) => None,
            Source::Stream(_, section) => Some(&section.title),
            Source::Epub(book) => Some(&book.chapters()[self.chapter_index()?].title),
        }
    }

    fn handle(&mut self, input: Input) -> bool {
        self.try_turn(input).unwrap_or(false)
    }

    fn render(&self, frame: &mut Frame) {
        self.render_selection(frame, None);
    }
}

fn underline(
    frame: &mut Frame,
    font: &Typeface<'_>,
    left: usize,
    top: usize,
    text: &str,
    word: Range<usize>,
) {
    let mut pen = Pen::default();
    let mut start = None;
    for (at, ch) in text[..word.end].char_indices() {
        let glyph = pen.advance(font, ch);
        if at == word.start {
            start = Some(glyph.map_or(pen.x, |(_, x)| x));
        }
    }
    let Some(start) = start else { return };
    let end = (left + (pen.x + 0.5) as usize).min(frame.width());
    let start = (left as f32 + start) as usize;
    let y = (top + font.height() as usize).min(frame.height() - 1);
    for x in start..end {
        frame.set_gray(x, y, 0);
    }
}

pub(crate) fn draw_line(
    frame: &mut Frame,
    font: &Typeface<'_>,
    left: usize,
    baseline: f32,
    text: &str,
    right: Option<usize>,
) {
    let mut pen = Pen::default();
    for ch in text.chars() {
        let Some((id, x)) = pen.advance(font, ch) else {
            continue;
        };
        if right.is_some_and(|edge| left as f32 + x >= edge as f32) {
            break;
        }
        // Align repeated monochrome stems to the same pixel grid.
        // The pen keeps its fractional advances for kerning and wrapping.
        let x = match frame.format() {
            PixelFormat::Gray8 => x,
            PixelFormat::Mono1 => (x + 0.5f32.copysign(x)) as i32 as f32,
        };
        let position = point(left as f32 + x, baseline);
        let glyph = id.with_scale_and_position(font.scale(), position);
        if let Some(outline) = font.outline_glyph(glyph) {
            let corner = outline.px_bounds().min;
            outline.draw(|dx, dy, coverage| {
                let x = corner.x as i32 + dx as i32;
                if right.is_none_or(|edge| x < edge as i32) {
                    frame.blend_black(x, corner.y as i32 + dy as i32, coverage);
                }
            });
        }
    }
}

// Measurement and drawing must apply advances and pair kerning identically.
#[derive(Default)]
struct Pen {
    x: f32,
    previous: Option<GlyphId>,
}

impl Pen {
    fn advance(&mut self, font: &Typeface<'_>, ch: char) -> Option<(GlyphId, f32)> {
        if ch == '\t' {
            self.x += 4.0 * font.h_advance(font.glyph_id(' '));
            self.previous = None;
            return None;
        }
        if ch.is_control() || ch == '\u{feff}' {
            return None;
        }
        let id = font.glyph_id(ch);
        if let Some(prev) = self.previous {
            self.x += font.kern(prev, id);
        }
        let origin = self.x;
        self.x += font.h_advance(id);
        self.previous = Some(id);
        Some((id, origin))
    }
}

// Greedy wrap at whitespace or hyphens. Consume trailing spaces even when
// they overflow, so they never create a spurious line before a hard break.
pub(crate) fn line_len(font: &Typeface<'_>, text: &str, width: f32) -> usize {
    let mut pen = Pen::default();
    let mut wrap = None;
    let mut has_word = false;
    for (at, cluster) in text.grapheme_indices(true) {
        if matches!(cluster, "\n" | "\r" | "\r\n" | "\u{2028}" | "\u{2029}") {
            return at + cluster.len();
        }
        for ch in cluster.chars() {
            pen.advance(font, ch);
        }
        let space = cluster.trim().is_empty() && !matches!(cluster, "\u{a0}" | "\u{202f}");
        if space {
            if has_word {
                wrap = Some(at + cluster.len());
            } else if pen.x > width {
                // Long indentation must not push the next word off the panel.
                return at + cluster.len();
            }
            continue;
        }
        // Allow an oversized first grapheme to ensure forward progress.
        if pen.x > width && at > 0 {
            return wrap.unwrap_or(at);
        }
        has_word = true;
        if cluster == "-" {
            wrap = Some(at + 1);
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    const FONT: &[u8] = include_bytes!("../tests/fixtures/LiberationSerif-Regular.ttf");

    fn frame(w: u16, h: u16) -> Frame {
        Frame::new(w, h, usize::MAX).unwrap()
    }

    fn reader<'a>(text: &'a str, panel: &Frame) -> TextReader<'a> {
        TextReader::new(
            text,
            FONT,
            panel,
            TextStyle {
                font_size: 20,
                margin: 0,
                line_gap: 5,
            },
        )
        .unwrap()
    }

    #[test]
    fn restyling_without_a_frame_matches_opening_at_the_new_style() {
        let panel = frame(481, 320);
        let text = "Café au lait. Les vagues.
"
        .repeat(240);
        let mut first = TextReader::new(&text[..], FONT, &panel, TextStyle::new(21)).unwrap();
        assert!(first.handle(Input::Next));
        let anchor = first.position();
        let style = TextStyle {
            font_size: 29,
            margin: 10,
            line_gap: 2,
        };
        let mut expected = TextReader::new(&text[..], FONT, &panel, style).unwrap();
        assert!(expected.restore_position(anchor));
        assert!(first.try_restyle(FONT, style).unwrap());
        assert_eq!(first.page_range(), expected.page_range());
        assert_eq!(first.book_id(), expected.book_id());
    }

    #[test]
    fn wraps_at_words_and_uses_proportional_metrics() {
        let panel = frame(55, 26);
        let line = |s: &str| reader(s, &panel).page_range().end;
        assert_eq!(line("one two"), "one ".len());
        assert_eq!(line("one      \r\ntwo"), "one      \r\n".len());
        assert_eq!(line("iiiiiiii"), 8);
        assert!(line("WWWWWWWW") < 8);
        assert_eq!(line("ab-cdefgh"), 3);
        assert_eq!(line("one\ttwo"), 4);
    }

    #[test]
    fn hard_breaks_preserve_blank_lines_without_a_phantom_last_page() {
        let text = "Café\r\n\r\nline\rlast\n";
        let mut book = reader(text, &frame(160, 26));
        for (i, expected) in ["Café\r\n", "\r\n", "line\r", "last\n"].iter().enumerate() {
            if i != 0 {
                assert!(book.handle(Input::Next));
            }
            assert_eq!(book.page_number(), Some(i + 1));
            assert_eq!(&text[book.page_range()], *expected);
        }
        assert!(!book.handle(Input::Next));
    }

    #[test]
    fn tiny_width_preserves_graphemes_and_makes_progress() {
        let text = "éa\u{301}👩‍🔬Z";
        let mut panel = frame(1, 26);
        let mut book = reader(text, &panel);
        for cluster in text.graphemes(true) {
            assert_eq!(&text[book.page_range()], cluster);
            book.render(&mut panel);
            assert_eq!(book.handle(Input::Next), cluster != "Z");
        }
    }

    #[test]
    fn source_ranges_cover_the_book_and_page_turns_are_reversible() {
        let text = "L’été arrive. A_long_word_without_spaces.\n\nShort lines.\n".repeat(7);
        let mut panel = frame(117, 88);
        let mut book = reader(&text, &panel);
        let mut pages = Vec::new();
        let mut at = 0;
        assert!(!book.handle(Input::Previous));
        loop {
            let range = book.page_range();
            assert_eq!(range.start, at);
            assert!(range.end > at && text.is_char_boundary(range.end));
            at = range.end;
            book.render(&mut panel);
            pages.push((range, panel.pixels().to_vec()));
            if !book.handle(Input::Next) {
                break;
            }
        }
        assert_eq!(at, text.len());
        assert!(pages.len() > 3);
        while let Some((range, pixels)) = pages.pop() {
            assert_eq!(book.page_range(), range);
            book.render(&mut panel);
            assert_eq!(panel.pixels(), pixels);
            assert_eq!(book.handle(Input::Previous), !pages.is_empty());
        }
    }

    #[test]
    fn draws_antialiased_ink_and_clears_reused_frame() {
        let mut panel = frame(180, 120);
        let style = TextStyle::new(24);
        TextReader::new("Ág", FONT, &panel, style)
            .unwrap()
            .render(&mut panel);
        assert!(panel.pixels().contains(&0));
        assert!(panel.pixels().iter().any(|&g| g > 0 && g < 255));
        let rows = panel.pixels().chunks_exact(panel.width());
        for (y, line) in rows.enumerate() {
            for (x, &v) in line.iter().enumerate() {
                if v != 255 {
                    assert!((30..150).contains(&x) && (30..90).contains(&y));
                }
            }
        }
        let mut book = reader("", &panel);
        assert_eq!(book.page_range(), 0..0);
        assert!(!book.handle(Input::Next));
        assert!(!book.handle(Input::Previous));
        book.render(&mut panel);
        assert!(panel.pixels().iter().all(|&v| v == 255));
    }

    #[test]
    fn mono_text_tracks_gray_ink_and_clears_between_pages() {
        let mut gray = frame(481, 160);
        let mut mono = Frame::with_format(481, 160, PixelFormat::Mono1, 61 * 160).unwrap();
        let text = "Illuminating iii lll mmm eee ggg
Café, ÄÖÜ. To AV fi — 123";
        for size in [16, 18, 20, 24, 32] {
            let book = TextReader::new(text, FONT, &mono, TextStyle::new(size)).unwrap();
            book.render(&mut mono);
            book.render(&mut gray);
            // Compare integrated coverage against the antialiased reference.
            // Allow a little extra ink to retain fine strokes at small sizes.
            let coverage: usize = gray.pixels().iter().map(|v| usize::from(255 - v)).sum();
            let ink: usize = mono
                .pixels()
                .iter()
                .map(|byte| byte.count_zeros() as usize * 255)
                .sum();
            assert!(coverage > 0);
            assert!(
                (coverage * 85..=coverage * 125).contains(&(100 * ink)),
                "size {size}"
            );
            for y in 0..mono.height() {
                for x in 0..mono.width() {
                    if gray.gray_at(x, y) == 0 {
                        // Snapping can shift a stroke to a neighboring column.
                        assert!(
                            (x.saturating_sub(1)..=(x + 1).min(mono.width() - 1))
                                .any(|col| mono.gray_at(col, y) == 0),
                            "missing ink at {x}, {y} for size {size}"
                        );
                    }
                }
            }
        }
        reader("", &mono).render(&mut mono);
        assert!(mono.pixels().iter().all(|&v| v == 255));
    }

    #[test]
    fn mono_and_gray_share_epub_pagination_and_progress() {
        const SAMPLE: &[u8] = include_bytes!("../tests/fixtures/the-tide-clock.epub");
        let book = Rc::new(Publication::open(SAMPLE).unwrap());
        let gray = frame(480, 800);
        let mut mono = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let open = |frame: &Frame| {
            TextReader::from_publication(book.clone(), 0, FONT, frame, TextStyle::new(24)).unwrap()
        };
        let mut reference = open(&gray);
        let mut reader = open(&mono);
        let mut pages = Vec::new();
        loop {
            assert_eq!(reader.page_range(), reference.page_range());
            assert_eq!(reader.position(), reference.position());
            reader.render(&mut mono);
            assert!(mono.pixels().iter().any(|&v| v != 255));
            pages.push((reference.position(), mono.pixels().to_vec()));
            let next = reference.try_turn(Input::Next).unwrap();
            assert_eq!(reader.try_turn(Input::Next).unwrap(), next);
            if !next {
                break;
            }
        }
        assert!(pages.len() > 3);
        let mut resumed = open(&mono);
        while let Some((position, pixels)) = pages.pop() {
            assert!(resumed.try_restore_position(position).unwrap());
            assert_eq!(resumed.position(), position);
            resumed.render(&mut mono);
            assert_eq!(mono.pixels(), pixels);
        }
    }

    #[test]
    fn indexing_preserves_the_visible_page_and_respects_the_first_inset() {
        let mut panel = frame(130, 78);
        let style = TextStyle {
            font_size: 20,
            margin: 0,
            line_gap: 4,
        };
        let text = "Ä\nB\nC\nD\nE\nF";
        let mut book = TextReader::with_first_page_inset(text, FONT, &panel, style, 52).unwrap();
        assert_eq!(book.page_text(), "Ä\n");
        assert_eq!(book.index_more(1), None);
        assert_eq!(book.page_at(2), Some(1));
        assert_eq!(book.page_at(3), Some(2));
        assert_eq!(book.page_at(text.len() - 1), None);
        assert!(!book.go_to_page(3));
        assert_eq!(book.index_more(2), Some(3));
        assert_eq!(book.page_at(text.len() - 1), Some(3));
        assert_eq!(book.page_at(text.len()), None);
        assert_eq!(book.page_number(), Some(1));
        book.render(&mut panel);
        assert!(panel.pixels()[..52 * 130].iter().all(|p| *p == 255));
        assert!(book.go_to_page(3));
        assert_eq!(book.page_text(), "E\nF");
        assert!(book.handle(Input::Previous));
        assert_eq!(book.page_text(), "B\nC\nD\n");
        assert!(book.go_to_page(1));
        assert_eq!(book.page_text(), "Ä\n");
        assert!(!book.go_to_page(0));
    }

    #[test]
    fn rejects_bad_fonts_and_impossible_layouts() {
        let panel = frame(160, 90);
        let error =
            |font: &[u8], size| TextReader::new("X", font, &panel, TextStyle::new(size)).err();
        assert_eq!(error(b"invalid", 20), Some(TextError::InvalidFont));
        assert_eq!(error(FONT, 0), Some(TextError::InvalidSize));
        assert_eq!(error(FONT, u16::MAX), Some(TextError::PageTooSmall));
    }
}
