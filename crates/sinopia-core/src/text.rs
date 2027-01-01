//! Incremental, left-to-right layout. Source ranges refer to the original
//! plain text or normalized EPUB text, including consumed whitespace.
use crate::{
    BookId, Epub, EpubError, Frame, Input, LayoutOptions, PixelFormat, Publication,
    ReadingPosition, View,
    epub::{StyleFlags, StyleSpan, Window, flags_at},
};
mod breaks;
mod jump;
mod layout;
mod mono;
mod pages;
mod search;
#[cfg(feature = "shaping")]
mod shaping;
use ab_glyph::{Font, FontRef, GlyphId, PxScaleFont, ScaleFont, point};
use alloc::{borrow::Cow, boxed::Box, rc::Rc, vec::Vec};
use core::{cell::OnceCell, fmt, ops::Range};
pub use jump::Jump;
use layout::Start;
use pages::Pages;
pub use search::{Search, SearchError, SearchHit};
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

/// Optional italic and bold faces paired with a primary regular typeface.
/// Missing variants fall back to the regular face, or to synthetic slant
/// and overstrike bold when `with_synthetic_styles` is enabled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FontFamily<'a> {
    pub regular: &'a [u8],
    pub italic: Option<&'a [u8]>,
    pub bold: Option<&'a [u8]>,
    pub bold_italic: Option<&'a [u8]>,
    pub synthetic_styles: bool,
}

impl<'a> FontFamily<'a> {
    pub const fn regular(font: &'a [u8]) -> Self {
        Self {
            regular: font,
            italic: None,
            bold: None,
            bold_italic: None,
            synthetic_styles: false,
        }
    }

    pub const fn with_italic(mut self, font: &'a [u8]) -> Self {
        self.italic = Some(font);
        self
    }

    pub const fn with_bold(mut self, font: &'a [u8]) -> Self {
        self.bold = Some(font);
        self
    }

    pub const fn with_bold_italic(mut self, font: &'a [u8]) -> Self {
        self.bold_italic = Some(font);
        self
    }

    /// Synthesize slant and bold strokes when an italic or bold face is absent.
    pub const fn with_synthetic_styles(mut self) -> Self {
        self.synthetic_styles = true;
        self
    }
}

impl<'a> From<&'a [u8]> for FontFamily<'a> {
    fn from(font: &'a [u8]) -> Self {
        Self::regular(font)
    }
}

/// Reading progress for the visible page without whole-book decompression.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadingProgress {
    /// One-based page within the current chapter (or document for plain text).
    pub page: usize,
    /// Total pages in the current chapter once pagination reached its end.
    pub chapter_pages: Option<usize>,
    /// Whole-book progress in permille (0..=1000).
    pub book_permille: u16,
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

    fn spans(&self) -> &[StyleSpan] {
        match self {
            Self::Plain(_) => &[],
            Self::Epub(book) => book.spans(),
            Self::Stream(_, pages) => &pages.visible.spans,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ending {
    Fixed,
    Wrapped,
    Hyphen,
}

struct Line {
    end: usize,
    top: usize,
    heading: bool,
    blockquote: bool,
    centered: bool,
    right_aligned: bool,
    // A streamed page snapshot can end halfway through a paragraph.
    ending: Ending,
    indent: u16,
    // Reversible, page-local word transfer. Never changes indexed page ends.
    shift: i8,
}

#[derive(Clone, Copy)]
struct Placement {
    left: usize,
    hyphen: bool,
    extra: f32,
}

// One stretchable gap per run of ordinary spaces between words. Callers
// trim the end of the line. Preserve indentation and non-breaking spaces.
#[derive(Default, Clone, Copy)]
struct Gaps {
    after_word: bool,
}

impl Gaps {
    fn starts_gap(&mut self, ch: char) -> bool {
        let gap = self.after_word && ch == ' ';
        self.after_word = !ch.is_whitespace();
        gap
    }
}

struct StyledFaces<'a> {
    italic: Option<Typeface<'a>>,
    bold: Option<Typeface<'a>>,
    bold_italic: Option<Typeface<'a>>,
    heading_italic: Option<Typeface<'a>>,
    heading_bold: Option<Typeface<'a>>,
    heading_bold_italic: Option<Typeface<'a>>,
}

struct Metrics<'a> {
    layout_id: u64,
    justified: bool,
    language: crate::hyphenation::Language,
    panel: (usize, usize),
    options: LayoutOptions,
    font_size: u16,
    font: Typeface<'a>,
    margin: usize,
    width: f32,
    height: usize,
    gap: usize,
    quote_indent: usize,
    heading_font: Option<Box<Typeface<'a>>>,
    styled: Option<Box<StyledFaces<'a>>>,
    synthetic: bool,
    first_inset: usize,
    bottom_inset: usize,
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
    #[cfg(feature = "shaping")]
    shaper: Option<shaping::Shaper>,
}

impl<'a> TextReader<'a> {
    pub fn layout_options(&self) -> LayoutOptions {
        self.metrics.options
    }

    /// Configure a freshly opened reader before restoring its saved position.
    /// Only measure the first page of the active chapter. Reflows and chapter
    /// changes retain these options.
    pub fn with_layout(mut self, options: LayoutOptions) -> Result<Self, EpubError> {
        if options != self.metrics.options {
            self.metrics.configure(options).map_err(EpubError::Layout)?;
            if let Source::Stream(book, pages) = &mut self.source {
                pages.relayout(book, &self.metrics)?;
            } else {
                self.page_ends.clear();
                self.layout(0);
            }
        }
        Ok(self)
    }

    /// Applied body size in panel pixels for accessible reading overlays.
    pub fn font_size(&self) -> u16 {
        self.metrics.font_size
    }

    /// Actual scaled face height and extra space between body lines. Font
    /// size is in em pixels, whereas the label painter takes face height.
    #[cfg(feature = "references")]
    pub fn body_line_metrics(&self) -> (f32, usize) {
        (self.metrics.font.height(), self.metrics.gap)
    }

    /// The active regular face, including user-installed typefaces.
    #[cfg(feature = "references")]
    pub fn body_font(&self) -> &[u8] {
        self.metrics.font.font().font_data()
    }

    /// Cheap hint only. Follow a reference through the publication to
    /// validate its target before allowing navigation.
    #[cfg(feature = "references")]
    pub fn page_may_have_links(&self) -> bool {
        matches!(&self.source, Source::Stream(_,p) if p.visible.links.as_ref().is_none_or(|v|!v.is_empty()))
    }

    /// The byte is chapter-relative, like Reference::start.
    #[cfg(feature = "references")]
    pub fn may_link_at(&self, byte: usize) -> bool {
        matches!(&self.source,Source::Stream(_,p) if p.visible.range.contains(&byte)
            && p.visible.links.as_ref().is_none_or(|links|links.iter().any(|l|l.contains(&(byte-p.visible.range.start)))))
    }

    /// Card readers can mark potential local links on the rendered page
    /// without re-opening the archive, painting a second page or reflowing.
    #[cfg(feature = "references")]
    pub fn underline_links(&self, frame: &mut Frame) {
        if let Source::Stream(_, p) = &self.source
            && let Some(links) = &p.visible.links
        {
            for range in links {
                self.highlight_rects(range.clone(), |xs, ys| {
                    if ys.end < frame.height() {
                        for x in xs.start..xs.end.min(frame.width()) {
                            frame.set_gray(x, ys.end, 0);
                        }
                    }
                });
            }
        }
    }

    /// Balance adjacent body lines and fill their word spaces. Page breaks,
    /// cached indexes and source offsets stay unchanged.
    pub fn set_justified(&mut self, enabled: bool) {
        if self.metrics.justified == enabled {
            return;
        }
        self.metrics.justified = enabled;
        let start = self.visible_lines().0;
        match &mut self.source {
            Source::Stream(_, pages) => {
                let page = &mut pages.visible;
                self.metrics
                    .balance(&mut page.lines, 0, &page.text, &page.spans);
            }
            source => self
                .metrics
                .balance(&mut self.visible, start, source.text(), source.spans()),
        }
    }

    /// Paragraph justification is off by default.
    pub fn justified(&self) -> bool {
        self.metrics.justified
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
        Self::build(
            Source::Plain(text.into()),
            FontFamily::regular(font_bytes),
            frame,
            style,
            inset,
            LayoutOptions::default(),
        )
    }
    pub(crate) fn plain_with_layout(
        text: &'a str,
        font: &'a [u8],
        frame: &Frame,
        style: TextStyle,
        options: LayoutOptions,
    ) -> Result<Self, TextError> {
        Self::build(
            Source::Plain(text.into()),
            FontFamily::regular(font),
            frame,
            style,
            0,
            options,
        )
    }

    /// Reuse the parsed publication across font and viewport changes.
    /// Single-font EPUB constructors synthesize italics and bold. Supply
    /// an explicit regular-only family to suppress this fallback.
    pub fn from_epub(
        book: Rc<Epub>,
        font_bytes: &'a [u8],
        frame: &Frame,
        style: TextStyle,
    ) -> Result<Self, TextError> {
        Self::from_epub_with_fonts(
            book,
            FontFamily::regular(font_bytes).with_synthetic_styles(),
            frame,
            style,
        )
    }

    /// Reuse the parsed publication with optional italic and bold faces.
    pub fn from_epub_with_fonts(
        book: Rc<Epub>,
        fonts: FontFamily<'a>,
        frame: &Frame,
        style: TextStyle,
    ) -> Result<Self, TextError> {
        Self::build(
            Source::Epub(book),
            fonts,
            frame,
            style,
            0,
            LayoutOptions::default(),
        )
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
        Self::from_publication_with_fonts(
            book,
            chapter,
            FontFamily::regular(font_bytes).with_synthetic_styles(),
            frame,
            style,
        )
    }

    /// Open directly at a spine item with optional italic and bold faces.
    pub fn from_publication_with_fonts(
        book: Rc<Publication<'a>>,
        chapter: usize,
        fonts: FontFamily<'a>,
        frame: &Frame,
        style: TextStyle,
    ) -> Result<Self, EpubError> {
        Self::open_chapter(
            book,
            chapter,
            fonts,
            (frame.width(), frame.height()),
            style,
            0,
            LayoutOptions::default(),
        )
    }

    /// Open directly at a spine item while reserving a minimum bottom inset
    /// (in physical pixels) for a host-drawn status bar. Preserved across
    /// reflows and chapter changes.
    pub fn from_publication_with_inset(
        book: Rc<Publication<'a>>,
        chapter: usize,
        font_bytes: &'a [u8],
        frame: &Frame,
        style: TextStyle,
        bottom_inset: u16,
    ) -> Result<Self, EpubError> {
        Self::open_chapter(
            book,
            chapter,
            FontFamily::regular(font_bytes).with_synthetic_styles(),
            (frame.width(), frame.height()),
            style,
            bottom_inset,
            LayoutOptions::default(),
        )
    }

    fn open_chapter(
        book: Rc<Publication<'a>>,
        chapter: usize,
        fonts: FontFamily<'a>,
        panel: (usize, usize),
        style: TextStyle,
        bottom_inset: u16,
        options: LayoutOptions,
    ) -> Result<Self, EpubError> {
        if chapter >= book.spine().len() {
            return Err(EpubError::Chapter);
        }
        let section = book
            .first_readable(chapter..book.spine().len())?
            .ok_or(EpubError::Empty)?;
        let mut metrics = Metrics::new(fonts, panel, style, 0, bottom_inset, true, options)
            .map_err(EpubError::Layout)?;
        metrics.language = book.language;
        if book.cache.is_some() {
            // Page breaks depend on the actual fonts, even at identical em sizes.
            let mut id = BookId(u64::from(crc32fast::hash(fonts.regular)));
            // Publisher block geometry can change pagination at any point.
            id.feed(b"layout-v4");
            for extra in [fonts.italic, fonts.bold, fonts.bold_italic] {
                match extra {
                    Some(bytes) => {
                        id.feed(&[1]);
                        id.feed(&crc32fast::hash(bytes).to_le_bytes());
                    }
                    None => id.feed(&[0]),
                }
            }
            id.feed(&[u8::from(fonts.synthetic_styles)]);
            for value in [
                panel.0,
                panel.1,
                style.font_size.into(),
                style.margin.into(),
                style.line_gap.into(),
            ] {
                id.feed(&(value as u64).to_le_bytes());
            }
            if bottom_inset != 0 {
                id.feed(b"bottom");
                id.feed(&u64::from(bottom_inset).to_le_bytes());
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
            #[cfg(feature = "shaping")]
            shaper: None,
        })
    }

    fn build(
        source: Source<'a>,
        fonts: FontFamily<'a>,
        frame: &Frame,
        style: TextStyle,
        inset: u16,
        options: LayoutOptions,
    ) -> Result<Self, TextError> {
        let mut metrics = Metrics::new(
            fonts,
            (frame.width(), frame.height()),
            style,
            inset,
            0,
            !matches!(source, Source::Plain(_)),
            options,
        )?;
        if let Source::Epub(book) = &source {
            metrics.language = book.language;
        }
        let mut reader = Self {
            source,
            id: OnceCell::new(),
            metrics,
            page_ends: Vec::new(),
            page: 0,
            visible: Vec::new(),
            #[cfg(feature = "shaping")]
            shaper: None,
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
        self.try_reflow_with_fonts(
            FontFamily::regular(font_bytes).with_synthetic_styles(),
            frame,
            style,
            anchor,
        )
    }

    /// Rebuild the layout around a source position with styled faces.
    pub fn try_reflow_with_fonts(
        &mut self,
        fonts: FontFamily<'a>,
        frame: &Frame,
        style: TextStyle,
        anchor: ReadingPosition,
    ) -> Result<bool, EpubError> {
        self.reflow(
            fonts,
            (frame.width(), frame.height()),
            style,
            anchor,
            self.metrics.options,
        )
    }

    /// Apply a book's preferred style before the host restores progress.
    /// Reuse the reader's panel geometry without borrowing a display buffer.
    pub fn try_restyle(
        &mut self,
        font_bytes: &'a [u8],
        style: TextStyle,
    ) -> Result<bool, EpubError> {
        self.try_restyle_with_fonts(
            FontFamily::regular(font_bytes).with_synthetic_styles(),
            style,
        )
    }

    /// Apply a book's preferred style and styled faces without a frame buffer.
    pub fn try_restyle_with_fonts(
        &mut self,
        fonts: FontFamily<'a>,
        style: TextStyle,
    ) -> Result<bool, EpubError> {
        self.reflow(
            fonts,
            self.metrics.panel,
            style,
            self.position(),
            self.metrics.options,
        )
    }

    /// Commit geometry, face and advanced layout together. With no new frame,
    /// retain the active viewport. A failed restore leaves the reader intact.
    pub fn try_relayout(
        &mut self,
        font_bytes: &'a [u8],
        frame: Option<&Frame>,
        style: TextStyle,
        options: LayoutOptions,
        anchor: ReadingPosition,
    ) -> Result<bool, EpubError> {
        let panel = frame.map_or(self.metrics.panel, |frame| (frame.width(), frame.height()));
        self.reflow(
            FontFamily::regular(font_bytes).with_synthetic_styles(),
            panel,
            style,
            anchor,
            options,
        )
    }

    fn reflow(
        &mut self,
        fonts: FontFamily<'a>,
        panel: (usize, usize),
        style: TextStyle,
        anchor: ReadingPosition,
        options: LayoutOptions,
    ) -> Result<bool, EpubError> {
        let bottom_inset = u16::try_from(self.metrics.bottom_inset).unwrap_or(u16::MAX);
        if let Source::Stream(book, pages) = &self.source {
            // Only commit once all fallible reads for the new page succeed.
            let mut next = Self::open_chapter(
                book.clone(),
                pages.chapter,
                fonts,
                panel,
                style,
                bottom_inset,
                options,
            )?;
            if !next.try_restore_position(anchor)? {
                return Ok(false);
            }
            next.set_justified(self.justified());
            #[cfg(feature = "shaping")]
            {
                next.shaper = self.shaper;
            }
            *self = next;
            return Ok(true);
        }

        // Contiguous text needs no further I/O. Validate before discarding
        // page breaks so even owned plain text never needs a second copy.
        if self.position_offset(anchor).is_none() {
            return Ok(false);
        }
        let justified = self.justified();
        self.metrics = Metrics::new(
            fonts,
            panel,
            style,
            self.metrics.first_inset as u16,
            bottom_inset,
            matches!(self.source, Source::Epub(_)),
            options,
        )
        .map_err(EpubError::Layout)?;
        self.metrics.justified = justified;
        if let Source::Epub(book) = &self.source {
            self.metrics.language = book.language;
        }
        self.page_ends.clear();
        self.layout(0);
        Ok(self.restore_local(anchor))
    }

    /// Borrow the active streaming publication without reopening the archive.
    pub fn publication(&self) -> Option<&Publication<'a>> {
        match &self.source {
            Source::Stream(book, _) => Some(book),
            _ => None,
        }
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

    /// Borrow the first creator from the package without additional I/O.
    pub fn author(&self) -> Option<&str> {
        let author = match &self.source {
            Source::Plain(_) => return None,
            Source::Stream(book, _) => book.author(),
            Source::Epub(book) => book.author(),
        }
        .trim();
        (!author.is_empty()).then_some(author)
    }

    /// Read the declared JPEG on demand, up to `max_bytes` after ZIP
    /// decompression. The caller must separately bound decoded pixels.
    /// Plain text and eager EPUBs have no backing archive and return None.
    pub fn cover_jpeg(&self, max_bytes: usize) -> Option<Vec<u8>> {
        self.try_cover_jpeg(max_bytes).ok()
    }

    /// As `cover_jpeg`, with a fixed diagnostic code on failure. The
    /// code never contains publication text, a path or an I/O message.
    pub fn try_cover_jpeg(&self, max_bytes: usize) -> Result<Vec<u8>, &'static str> {
        match &self.source {
            Source::Stream(book, _) => book.cover_jpeg(max_bytes),
            _ => Err("absent"),
        }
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
        self.position_at(self.page_range().start)
    }

    fn position_at(&self, at: usize) -> ReadingPosition {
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

    /// Copy up to `bytes` normalized bytes from one chapter without moving
    /// the reader. Clip both ends inward to UTF-8 boundaries and report the
    /// actual start and whether the window reaches the chapter end. An exact
    /// quotation must match both the requested start and length.
    ///
    /// A streamed chapter is read once to EOF for checksum verification.
    /// Retain only the requested slice and one search decoder. No cache writes.
    #[cfg(feature = "references")]
    pub fn selection_text(
        &self,
        mut start: ReadingPosition,
        bytes: usize,
    ) -> Result<(ReadingPosition, alloc::string::String, bool), EpubError> {
        let from = usize::try_from(start.byte_offset).map_err(|_| EpubError::Chapter)?;
        let to = from.checked_add(bytes).ok_or(EpubError::Limit)?;
        let mut output = alloc::string::String::new();
        let mut append = |base: usize, text: &str| -> Result<(), EpubError> {
            let left = text.ceil_char_boundary(from.saturating_sub(base).min(text.len()));
            let right = text.floor_char_boundary(to.saturating_sub(base).min(text.len()));
            if left < right {
                if output.is_empty() {
                    start.byte_offset = (base + left) as u64;
                }
                output
                    .try_reserve_exact(right - left)
                    .map_err(|_| EpubError::Limit)?;
                output.push_str(&text[left..right]);
            }
            Ok(())
        };
        let size = match (&self.source, start.chapter) {
            (Source::Stream(book, _), Some(i)) => {
                let mut window = book.search_window(i as usize)?;
                while !window.done() {
                    window.search_step(book)?;
                    append(window.base, window.section.text())?;
                }
                window.end()
            }
            (Source::Epub(book), Some(i)) => {
                let i = i as usize;
                let chapters = book.chapters();
                let first = chapters.get(i).ok_or(EpubError::Chapter)?.start;
                let last = chapters.get(i + 1).map_or(book.text().len(), |c| c.start);
                append(0, &book.text()[first..last])?;
                last - first
            }
            (Source::Plain(text), None) => {
                append(0, text)?;
                text.len()
            }
            _ => return Err(EpubError::Chapter),
        };
        if output.is_empty() {
            return Err(EpubError::Chapter);
        }
        Ok((start, output, to >= size))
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

    fn placement(&self, line: &Line, from: usize, text: &str, spans: &[StyleSpan]) -> Placement {
        let mut place = Placement {
            hyphen: line.ending == Ending::Hyphen,
            left: self.metrics.left()
                + usize::from(line.indent)
                + if line.blockquote {
                    self.metrics.quote_indent
                } else {
                    0
                },
            extra: 0.0,
        };
        let justify = self.justified() && line.ending != Ending::Fixed && !line.heading;
        let tighten = (self.justified() || self.metrics.options.hyphenate) && !line.heading;
        if !line.centered && !line.right_aligned && (!(justify || tighten) || !text.contains(' ')) {
            return place;
        }
        let avail = self.metrics.line_width(line.blockquote) - f32::from(line.indent);
        let (measured, gaps) = self.metrics.measure_line(line, from, text, spans);
        let spare = (avail - measured).max(0.0);
        if tighten && measured > avail && gaps > 0 {
            place.extra = ((avail - measured) / gaps as f32).max(-0.2 * self.metrics.space_width());
        } else if line.centered {
            place.left += (spare * 0.5) as usize;
        } else if line.right_aligned {
            place.left += spare as usize;
        } else if justify && gaps > 0 {
            // The same fractional advance drives ink, touch and selection.
            place.extra = spare / gaps as f32;
        }
        place
    }

    /// Bottom of the rendered line containing a page-relative byte. The
    /// definition panel uses this to leave the selected word visible.
    pub(crate) fn page_line_bottom(&self, byte: usize) -> Option<usize> {
        let (start, lines) = self.visible_lines();
        let absolute = start.checked_add(byte)?;
        let line = lines.get(lines.partition_point(|line| line.end <= absolute))?;
        Some(self.metrics.top() + line.top + self.metrics.typeface(line.heading).height() as usize)
    }

    /// Page-relative UTF-8 byte under a pixel. Use the rendered line box
    /// and glyph advances, so spaces between lines and after text miss.
    pub fn page_byte_at(&self, x: u16, y: u16) -> Option<usize> {
        let y = usize::from(y).checked_sub(self.metrics.top())?;
        if y >= self.metrics.height {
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
        let spans = self.source.spans();
        let place = self.placement(line, from, text, spans);
        #[cfg(feature = "shaping")]
        if let Some(at) = self
            .shape_line(line, place, from, text, spans, false)
            .hit(text, usize::from(x))
        {
            return Some(from - start + at);
        }
        let x = usize::from(x).checked_sub(place.left)? as f32 + 0.5;
        if x >= self.metrics.line_width(line.blockquote) - f32::from(line.indent) {
            return None;
        }
        if spans.is_empty() && place.extra == 0.0 && !self.metrics.options.hyphenate {
            let mut pen = Pen::default();
            for (at, ch) in text.char_indices() {
                if let Some((_, origin)) = pen.advance(font, ch)
                    && (origin..pen.x).contains(&x)
                {
                    return Some(from - start + at);
                }
            }
        } else {
            let mut pen = StyledPen::spaced(place.extra, self.metrics.options.hyphenate);
            let mut cursor = SpanCursor::new(spans, from);
            for (at, ch) in text.char_indices() {
                let flags = cursor.flags_at(from + at);
                let run = self.metrics.run(line.heading, flags);
                if let Some((_, origin)) = pen.advance(run, ch)
                    && (origin..pen.x).contains(&x)
                {
                    return Some(from - start + at);
                }
            }
        }
        None
    }

    /// Draw the existing page with a page-relative UTF-8 range underlined.
    pub(crate) fn render_selection(&self, frame: &mut Frame, selection: Option<Range<usize>>) {
        self.render_highlights(frame, selection.as_slice());
    }

    /// Render the current page and underline page-relative UTF-8 ranges.
    /// Ignore invalid boundaries and clip ranges at the end of the page.
    /// The ranges are borrowed and never retained by the reader.
    pub fn render_highlights(&self, frame: &mut Frame, ranges: &[Range<usize>]) {
        self.paint_page(frame, ranges, mono::Ink::new(frame.format()));
    }

    fn paint_page(&self, frame: &mut Frame, ranges: &[Range<usize>], mut ink: mono::Ink) {
        frame.clear();
        self.paint_lines(frame, ranges, &mut ink, 0..usize::MAX, None);
    }

    // The foreground and idle painter share every positioning and ink decision.
    fn paint_lines(
        &self,
        frame: &mut Frame,
        ranges: &[Range<usize>],
        ink: &mut mono::Ink,
        subset: Range<usize>,
        preview: Option<&pages::Page>,
    ) {
        let (page_start, lines, page, spans, source) = if let Some(p) = preview {
            (
                0,
                p.lines.as_slice(),
                p.text.as_str(),
                p.spans.as_slice(),
                p.text.as_str(),
            )
        } else {
            let (base, lines) = self.visible_lines();
            (
                base,
                lines,
                self.page_text(),
                self.source.spans(),
                self.source.text(),
            )
        };
        let mut start = if subset.start == 0 {
            page_start
        } else {
            lines[subset.start - 1].end
        };
        for (i, line) in lines.iter().enumerate().take(subset.end).skip(subset.start) {
            let end = line.end;
            let font = self.metrics.typeface(line.heading);
            let top = self.metrics.top() + line.top;
            let baseline = top as f32 + font.ascent();
            let text = source[start..end].trim_end();
            if line.blockquote && self.metrics.quote_indent > 0 {
                let bar_x = self.metrics.left() + self.metrics.quote_indent / 4;
                let bar_w = (usize::from(self.metrics.font_size) / 12).clamp(1, 3);
                let line_bottom = top + font.height() as usize;
                let bar_bottom = if lines.get(i + 1).is_some_and(|next| next.blockquote) {
                    self.metrics.top() + lines[i + 1].top
                } else {
                    line_bottom
                }
                .min(frame.height());
                let gray = match frame.format() {
                    PixelFormat::Gray8 => 140,
                    PixelFormat::Mono1 => 0,
                };
                for y in top.min(frame.height())..bar_bottom {
                    for x in bar_x..(bar_x + bar_w).min(frame.width()) {
                        frame.set_gray(x, y, gray);
                    }
                }
            }
            let place = self.placement(line, start, text, spans);
            #[cfg(feature = "shaping")]
            let shaped = self.shape_line(line, place, start, text, spans, true);
            #[cfg(feature = "shaping")]
            let plain = !shaped.active();
            #[cfg(not(feature = "shaping"))]
            let plain = true;
            if plain
                && frame.format() == PixelFormat::Gray8
                && spans.is_empty()
                && place.extra == 0.0
                && !self.metrics.options.bold
                && !self.metrics.options.hyphenate
            {
                draw_line(frame, font, place.left, baseline, text, None);
            } else {
                self.metrics.draw_styled_line(
                    frame,
                    ink,
                    line.heading,
                    place,
                    baseline,
                    start,
                    text,
                    spans,
                    #[cfg(feature = "shaping")]
                    &shaped,
                );
                #[cfg(feature = "shaping")]
                shaped.paint(frame);
            }
            for word in ranges {
                let relative = start - page_start;
                let from = word.start.saturating_sub(relative);
                let to = word.end.saturating_sub(relative).min(text.len());
                if from < to
                    && page.is_char_boundary(word.start)
                    && page.is_char_boundary(word.end.min(page.len()))
                {
                    let xs = self.metrics.highlight_columns(
                        line.heading,
                        place,
                        start,
                        text,
                        spans,
                        from..to,
                    );
                    #[cfg(feature = "shaping")]
                    let xs = shaped.columns(text, from..to, xs);
                    let y = (top + font.height() as usize).min(frame.height() - 1);
                    for x in xs.start..xs.end.min(frame.width()) {
                        frame.set_gray(x, y, 0);
                    }
                }
            }
            start = end;
        }
    }

    /// Visit the visible line boxes of a page-relative UTF-8 range. Host
    /// overlays can tint text using the same advances as portable underlines.
    #[cfg(feature = "references")]
    pub fn highlight_rects(
        &self,
        range: Range<usize>,
        mut visit: impl FnMut(Range<usize>, Range<usize>),
    ) {
        let page = self.page_text();
        if page.get(range.clone()).is_none() || range.is_empty() {
            return;
        }
        let (mut start, lines) = self.visible_lines();
        let base = start;
        let spans = self.source.spans();
        for line in lines {
            let relative = start - base;
            if relative >= range.end {
                break;
            }
            let text = self.source.text()[start..line.end].trim_end();
            let from = range.start.saturating_sub(relative);
            let to = range.end.saturating_sub(relative).min(text.len());
            if from < to {
                let place = self.placement(line, start, text, spans);
                let top = self.metrics.top() + line.top;
                let bottom = top + self.metrics.typeface(line.heading).height() as usize;
                let columns = self.metrics.highlight_columns(
                    line.heading,
                    place,
                    start,
                    text,
                    spans,
                    from..to,
                );
                #[cfg(feature = "shaping")]
                let columns = self
                    .shape_line(line, place, start, text, spans, false)
                    .columns(text, from..to, columns);
                visit(columns, top..bottom);
            }
            start = line.end;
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

    /// Outermost named group in a streamed EPUB's nested XHTML navigation.
    /// The identifier distinguishes adjacent groups with identical titles.
    /// Flat navigation, plain text and eager chapters return None.
    pub fn chapter_part(&self, index: usize) -> Option<(usize, &str)> {
        match &self.source {
            Source::Stream(book, _) => book.part(index),
            _ => None,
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
        let spans = book.map_or(&[][..], |b| b.spans());
        self.metrics.lines(
            &text[..end],
            at,
            book.is_some(),
            0,
            spans,
            Start::at(
                at == 0 || book.is_some_and(|b| b.chapters()[b.chapter_at(at)].start == at),
                breaks::paragraph(&text[..at], book.is_some()),
            ),
        )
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
        if self.justified() {
            self.metrics.balance(
                &mut lines,
                self.start_of(page),
                self.source.text(),
                self.source.spans(),
            );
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

    /// Chapter boundaries in the same 0..=1000 coordinates as book progress.
    /// Visits chapter starts and the final end in order, without allocation
    /// or archive I/O. Adjacent short chapters can share a coordinate.
    pub fn chapter_boundaries(&self, mut visit: impl FnMut(usize, u16)) {
        match &self.source {
            Source::Stream(book, _) => {
                let spine = book.spine();
                let total: u128 = spine.iter().map(|item| u128::from(item.expanded())).sum();
                if total == 0 {
                    return;
                }
                let mut before = 0u128;
                for (i, item) in spine.iter().enumerate() {
                    visit(i, (before * 1000 / total) as u16);
                    before += u128::from(item.expanded());
                }
                visit(spine.len(), 1000);
            }
            Source::Epub(book) if !book.text().is_empty() => {
                for (i, ch) in book.chapters().iter().enumerate() {
                    visit(
                        i,
                        (ch.start as u128 * 1000 / book.text().len() as u128) as u16,
                    );
                }
                visit(book.chapters().len(), 1000);
            }
            _ => {}
        }
    }

    /// Estimated chapter percentage for an incomplete streamed page index.
    /// Raw XHTML includes markup. Never claim completion from a byte estimate.
    pub fn estimated_chapter_percent(&self) -> Option<u8> {
        let Source::Stream(book, pages) = &self.source else {
            return None;
        };
        let bytes = u128::from(book.spine()[pages.chapter].expanded());
        if bytes == 0 || pages.total_pages().is_some() {
            return None;
        }
        Some(((pages.visible.range.end as u128 * 100 + bytes / 2) / bytes).clamp(1, 99) as u8)
    }

    /// Advance only the active streamed chapter, without moving the visible
    /// page, writing cache files or presenting a frame. True requests another
    /// idle tick. On error the optional scan stops until reflow or chapter exit.
    pub fn index_chapter_idle(&mut self) -> Result<bool, EpubError> {
        match &mut self.source {
            Source::Stream(book, pages) => pages.idle_step(book, &self.metrics),
            _ => Ok(false),
        }
    }

    /// Chapter page count and whole-book progress without extra I/O.
    /// Streamed EPUBs weight chapters by their uncompressed spine byte sizes.
    pub fn progress(&self) -> ReadingProgress {
        let page = self.page_number().unwrap_or(1);
        let (chapter_pages, book_permille) = match &self.source {
            Source::Stream(book, pages) => {
                let chapter_pages = pages.total_pages();
                let permille = if self.is_last() {
                    1000
                } else {
                    let spine = book.spine();
                    let total: u128 = spine.iter().map(|s| u128::from(s.expanded())).sum();
                    if let Some(total) = core::num::NonZeroU128::new(total) {
                        let before: u128 = spine[..pages.chapter]
                            .iter()
                            .map(|s| u128::from(s.expanded()))
                            .sum();
                        let current = u128::from(spine[pages.chapter].expanded());
                        let end = pages.visible.range.end as u128;
                        let in_chapter = match pages.total_bytes() {
                            Some(len) if len > 0 => current * end / (len as u128),
                            _ => end.min(current),
                        };
                        ((before + in_chapter) * 1000 / total).min(999) as u16
                    } else {
                        0
                    }
                };
                (chapter_pages, permille)
            }
            Source::Epub(book) => {
                let text = book.text();
                let range = self.page_range();
                let index = book.chapter_at(range.start);
                let ch_start = book.chapters()[index].start;
                let ch_end = book
                    .chapters()
                    .get(index + 1)
                    .map_or(text.len(), |c| c.start);
                let first_page = self.page_ends.partition_point(|&e| e <= ch_start);
                let chapter_pages = (self.page_ends.last().copied().unwrap_or(0) >= ch_end)
                    .then(|| self.page_ends.partition_point(|&e| e < ch_end) + 1 - first_page);
                let page_in_chapter = self.page.saturating_sub(first_page) + 1;
                let permille = if self.is_last() || text.is_empty() {
                    1000
                } else {
                    (range.end as u128 * 1000 / text.len() as u128).min(1000) as u16
                };
                return ReadingProgress {
                    page: page_in_chapter,
                    chapter_pages,
                    book_permille: permille,
                };
            }
            Source::Plain(text) => {
                let chapter_pages =
                    (self.page_ends.last() == Some(&text.len())).then_some(self.page_ends.len());
                let permille = if self.is_last() || text.is_empty() {
                    1000
                } else {
                    (self.page_range().end as u128 * 1000 / text.len() as u128).min(1000) as u16
                };
                (chapter_pages, permille)
            }
        };
        ReadingProgress {
            page,
            chapter_pages,
            book_permille,
        }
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

fn parse_face(font_bytes: &[u8], font_size: u16) -> Result<(FontRef<'_>, f32), TextError> {
    let face = FontRef::try_from_slice(font_bytes).map_err(|_| TextError::InvalidFont)?;
    let em = face.units_per_em().ok_or(TextError::InvalidFont)?;
    let scale = f32::from(font_size) * face.height_unscaled() / em;
    if !scale.is_finite() || scale <= 0.0 {
        return Err(TextError::InvalidFont);
    }
    Ok((face, scale))
}

impl<'a> StyledFaces<'a> {
    // Keep the optional face parser's stack frame out of regular-only
    // layout, including UI labels and the cold shelf's empty reader.
    #[inline(never)]
    fn load(fonts: FontFamily<'a>, font_size: u16, height: usize) -> Result<Box<Self>, TextError> {
        let load_variant = |bytes: Option<&'a [u8]>| -> Result<
            (Option<Typeface<'a>>, Option<Typeface<'a>>),
            TextError,
        > {
            let Some(bytes) = bytes else {
                return Ok((None, None));
            };
            let (variant, vscale) = parse_face(bytes, font_size)?;
            let heading = variant
                .clone()
                .into_scaled((vscale * 1.35).min(height as f32));
            Ok((Some(variant.into_scaled(vscale)), Some(heading)))
        };
        let (italic, heading_italic) = load_variant(fonts.italic)?;
        let (bold, heading_bold) = load_variant(fonts.bold)?;
        let (bold_italic, heading_bold_italic) = load_variant(fonts.bold_italic)?;
        Ok(Box::new(Self {
            italic,
            bold,
            bold_italic,
            heading_italic,
            heading_bold,
            heading_bold_italic,
        }))
    }
}

impl<'a> Metrics<'a> {
    fn new(
        fonts: FontFamily<'a>,
        panel: (usize, usize),
        style: TextStyle,
        inset: u16,
        bottom_inset: u16,
        epub: bool,
        options: LayoutOptions,
    ) -> Result<Self, TextError> {
        if style.font_size == 0 {
            return Err(TextError::InvalidSize);
        }
        let (face, scale) = parse_face(fonts.regular, style.font_size)?;

        let margin = usize::from(style.margin);
        let bottom_inset = usize::from(bottom_inset);
        let (width, height) = layout::geometry(panel, margin, bottom_inset, options);
        let first_inset = usize::from(inset);
        if width <= usize::from(options.indent)
            || (height.saturating_sub(first_inset) as f32) < scale
        {
            return Err(TextError::PageTooSmall);
        }
        let heading_font =
            epub.then(|| Box::new(face.clone().into_scaled((scale * 1.35).min(height as f32))));
        let styled = if epub
            && (fonts.italic.is_some() || fonts.bold.is_some() || fonts.bold_italic.is_some())
        {
            Some(StyledFaces::load(fonts, style.font_size, height)?)
        } else {
            None
        };
        let quote_indent = layout::quote_indent(epub, style.font_size, width);
        Ok(Self {
            layout_id: 0,
            justified: false,
            language: Default::default(),
            options,
            panel,
            font_size: style.font_size,
            font: face.into_scaled(scale),
            margin,
            width: width as f32,
            height,
            gap: usize::from(style.line_gap),
            quote_indent,
            heading_font,
            styled,
            synthetic: epub && fonts.synthetic_styles,
            first_inset,
            bottom_inset,
        })
    }

    fn typeface(&self, heading: bool) -> &Typeface<'a> {
        if heading && let Some(face) = &self.heading_font {
            return face;
        }
        &self.font
    }

    fn line_width(&self, blockquote: bool) -> f32 {
        if blockquote {
            (self.width - self.quote_indent as f32).max(1.0)
        } else {
            self.width
        }
    }

    fn run(&self, heading: bool, flags: StyleFlags) -> Run<'_, 'a> {
        let (font, variant, italic, bold) = self.resolve_face(heading, flags);
        Run {
            font,
            variant,
            italic,
            bold,
            script: flags.intersection(StyleFlags::SCRIPT),
        }
    }

    fn resolve_face(&self, heading: bool, flags: StyleFlags) -> (&Typeface<'a>, u8, bool, bool) {
        let want_italic = flags.contains(StyleFlags::ITALIC);
        let want_bold = flags.contains(StyleFlags::BOLD);
        if !want_italic && !want_bold {
            return (self.typeface(heading), 0, false, false);
        }
        let Some(s) = self.styled.as_deref() else {
            return (
                self.typeface(heading),
                0,
                self.synthetic && want_italic,
                self.synthetic && want_bold,
            );
        };
        let (italic, bold, bold_italic) = if heading {
            (
                s.heading_italic.as_ref(),
                s.heading_bold.as_ref(),
                s.heading_bold_italic.as_ref(),
            )
        } else {
            (s.italic.as_ref(), s.bold.as_ref(), s.bold_italic.as_ref())
        };
        match (want_italic, want_bold) {
            (true, true) => {
                if let Some(f) = bold_italic {
                    (f, 3, false, false)
                } else if let Some(f) = bold {
                    (f, 2, self.synthetic, false)
                } else if let Some(f) = italic {
                    (f, 1, false, self.synthetic)
                } else {
                    (self.typeface(heading), 0, self.synthetic, self.synthetic)
                }
            }
            (true, false) => {
                if let Some(f) = italic {
                    (f, 1, false, false)
                } else {
                    (self.typeface(heading), 0, self.synthetic, false)
                }
            }
            (false, true) => {
                if let Some(f) = bold {
                    (f, 2, false, false)
                } else {
                    (self.typeface(heading), 0, false, self.synthetic)
                }
            }
            (false, false) => (self.typeface(heading), 0, false, false),
        }
    }

    fn space_width(&self) -> f32 {
        self.font.h_advance(self.font.glyph_id(' '))
    }

    // Measure only the visible line. Count gaps in the same pass so there
    // is no per-word allocation or extra source access for streamed pages.
    fn measure_line(
        &self,
        line: &Line,
        base: usize,
        text: &str,
        spans: &[StyleSpan],
    ) -> (f32, usize) {
        let mut gaps = Gaps::default();
        let mut count = 0;
        let mut pen = StyledPen::spaced(0.0, self.options.hyphenate);
        let mut cursor = SpanCursor::new(spans, base);
        for (offset, ch) in text.char_indices() {
            count += usize::from(gaps.starts_gap(ch));
            let flags = cursor.flags_at(base + offset);
            pen.advance(self.run(line.heading, flags), ch);
        }
        if line.ending == Ending::Hyphen {
            pen.advance(self.run(line.heading, StyleFlags::NONE), '-');
        }
        (pen.x, count)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_styled_line(
        &self,
        frame: &mut Frame,
        ink: &mut mono::Ink,
        heading: bool,
        place: Placement,
        baseline: f32,
        base: usize,
        text: &str,
        spans: &[StyleSpan],
        #[cfg(feature = "shaping")] shaped: &shaping::Shaped,
    ) {
        let mut pen = StyledPen::spaced(place.extra, self.options.hyphenate);
        let mut cursor = SpanCursor::new(spans, base);
        let bold_dx = (usize::from(self.font_size) / 24).max(1) as i32;
        let suffix = place.hyphen.then_some((text.len(), '-'));
        for (offset, ch) in text.char_indices().chain(suffix) {
            let flags = if offset == text.len() {
                StyleFlags::NONE
            } else {
                cursor.flags_at(base + offset)
            };
            let run = self.run(heading, flags);
            let Some((id, x)) = pen.advance(run, ch) else {
                continue;
            };
            #[cfg(feature = "shaping")]
            if shaped.replaces(offset) {
                continue;
            }
            let x = match frame.format() {
                PixelFormat::Gray8 => x,
                PixelFormat::Mono1 => (x + 0.5f32.copysign(x)) as i32 as f32,
            };
            let baseline = baseline + run.shift();
            let position = point(place.left as f32 + x, baseline);
            let glyph = id.with_scale_and_position(run.font.scale().y * run.factor(), position);
            let bold = run.bold || self.options.bold;
            let outline = if !heading && run.variant == 0 && run.script.is_empty() && !run.italic {
                ink.paint_or_outline(frame, run.font, glyph, if bold { bold_dx } else { 0 })
            } else {
                run.font.outline_glyph(glyph)
            };
            if let Some(outline) = outline {
                let corner = outline.px_bounds().min;
                outline.draw(|dx, dy, coverage| {
                    let py = corner.y as i32 + dy as i32;
                    let shear = if run.italic {
                        let shift = (baseline - py as f32) * 0.20;
                        (shift + 0.5f32.copysign(shift)) as i32
                    } else {
                        0
                    };
                    let px = corner.x as i32 + dx as i32 + shear;
                    frame.blend_black(px, py, coverage);
                    if bold {
                        frame.blend_black(px + bold_dx, py, coverage);
                    }
                });
            }
        }
    }

    fn highlight_columns(
        &self,
        heading: bool,
        place: Placement,
        base: usize,
        text: &str,
        spans: &[StyleSpan],
        word: Range<usize>,
    ) -> Range<usize> {
        if spans.is_empty() && place.extra == 0.0 && !self.options.hyphenate {
            return plain_columns(self.typeface(heading), place.left, text, word);
        }
        let mut pen = StyledPen::spaced(place.extra, self.options.hyphenate);
        let mut cursor = SpanCursor::new(spans, base);
        let mut start = None;
        for (at, ch) in text[..word.end].char_indices() {
            let flags = cursor.flags_at(base + at);
            let glyph = pen.advance(self.run(heading, flags), ch);
            if at == word.start {
                start = Some(glyph.map_or(pen.x, |(_, x)| x));
            }
        }
        let Some(start) = start else { return 0..0 };
        (place.left as f32 + start) as usize..place.left + (pen.x + 0.5) as usize
    }

    fn lines<'b>(
        &'b self,
        text: &'b str,
        mut at: usize,
        epub: bool,
        span_base: usize,
        spans: &'b [StyleSpan],
        initial: Start,
    ) -> impl Iterator<Item = Line> + 'b {
        let page_start = at;
        let mut paragraph = initial != Start::Continuation;
        let mut top = if at == 0 { self.first_inset } else { 0 };
        let chapter_end = text.len();
        core::iter::from_fn(move || {
            if at >= chapter_end {
                return None;
            }
            let flags = if epub {
                flags_at(spans, span_base + at)
            } else {
                StyleFlags::NONE
            };
            let heading = flags.contains(StyleFlags::HEADING);
            let blockquote = flags.contains(StyleFlags::BLOCKQUOTE);
            let centered = flags.contains(StyleFlags::CENTER);
            let right_aligned = flags.contains(StyleFlags::RIGHT);
            let font = self.typeface(heading);
            let scale = font.height();
            let whole = scale as usize;
            let ink = whole + usize::from(scale > whole as f32);
            let first = at == page_start;
            paragraph |= flags.prose_start();
            let gap = self.block_gap(flags, paragraph, first);
            // Keep a scene boundary visible even at the top of a page,
            // while always making progress on a one-line viewport.
            if first {
                top += gap
                    .min(usize::from(self.font_size))
                    .min(self.height.saturating_sub(top + ink));
            } else {
                top += gap;
            }
            if self.height.saturating_sub(top) < ink {
                return None;
            }
            let y = top;
            top += ink + self.gap;
            let indent = if paragraph && !heading && !centered && !right_aligned && !blockquote {
                self.first_indent(flags, first && initial == Start::Chapter)
            } else {
                0
            };
            let width = self.line_width(blockquote) - f32::from(indent);
            let (len, hyphen) = if self.options.hyphenate || (epub && !spans.is_empty()) {
                self.line_len_styled(heading, span_base + at, &text[at..], width, spans)
            } else {
                (line_len(font, &text[at..], width), false)
            };
            at += len;
            if epub {
                // Never start a new page on a separator after the last
                // fitting line, even if it wrapped just before the LF.
                let bottom = (self.height.saturating_sub(top) as f32) < self.font.height();
                (at, paragraph) = epub_line_end(text, at, bottom);
            } else {
                paragraph = breaks::paragraph(&text[..at], false);
            }
            Some(Line {
                indent,
                shift: 0,
                end: at,
                top: y,
                heading,
                blockquote,
                centered,
                right_aligned,
                ending: if hyphen {
                    Ending::Hyphen
                } else if at < chapter_end
                    && !text[..at].ends_with(['\n', '\r', '\u{2028}', '\u{2029}'])
                {
                    Ending::Wrapped
                } else {
                    Ending::Fixed
                },
            })
        })
    }
}

/// A normalized paragraph separator occupies source bytes, never its own
/// line box. A single LF (e.g. br) advances one line without a paragraph gap.
pub(crate) fn epub_line_end(text: &str, mut end: usize, bottom: bool) -> (usize, bool) {
    if bottom || text[..end].ends_with('\n') {
        while text.as_bytes().get(end) == Some(&b'\n') {
            end += 1;
        }
    }
    (end, breaks::paragraph(&text[..end], true))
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

fn plain_columns(font: &Typeface<'_>, left: usize, text: &str, word: Range<usize>) -> Range<usize> {
    let mut pen = Pen::default();
    let mut start = None;
    for (at, ch) in text[..word.end].char_indices() {
        let glyph = pen.advance(font, ch);
        if at == word.start {
            start = Some(glyph.map_or(pen.x, |(_, x)| x));
        }
    }
    let Some(start) = start else { return 0..0 };
    (left as f32 + start) as usize..left + (pen.x + 0.5) as usize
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

// The script uses the existing face at a reduced size within its original
// line box. The same factor drives wrapping, hit testing, underlines and ink.
#[derive(Clone, Copy)]
struct Run<'r, 'a> {
    font: &'r Typeface<'a>,
    variant: u8,
    script: StyleFlags,
    italic: bool,
    bold: bool,
}

impl Run<'_, '_> {
    fn factor(self) -> f32 {
        if self.script.is_empty() { 1.0 } else { 0.70 }
    }

    fn shift(self) -> f32 {
        match self.script {
            StyleFlags::SUPER => -0.30 * self.font.ascent(),
            StyleFlags::SUB => -0.50 * self.font.descent(),
            _ => 0.0,
        }
    }
}

#[derive(Default, Clone, Copy)]
struct StyledPen {
    x: f32,
    previous: Option<(u8, StyleFlags, GlyphId)>,
    extra: f32,
    gaps: Gaps,
    hide_soft: bool,
}

impl StyledPen {
    fn fits_hyphen(mut self, run: Run<'_, '_>, width: f32) -> bool {
        self.advance(run, '-');
        self.x <= width
    }

    // All justified lines, even single-face text, use this same pen for
    // drawing, hit testing and underlining. Wrapping uses natural advances.
    fn spaced(extra: f32, hide_soft: bool) -> Self {
        Self {
            extra,
            hide_soft,
            ..Self::default()
        }
    }

    fn advance(&mut self, run: Run<'_, '_>, ch: char) -> Option<(GlyphId, f32)> {
        let font = run.font;
        if self.hide_soft && ch == '\u{ad}' {
            return None;
        }
        if self.extra != 0.0 && self.gaps.starts_gap(ch) {
            self.x += self.extra;
        }
        if ch == '\t' {
            self.x += 4.0 * run.factor() * font.h_advance(font.glyph_id(' '));
            self.previous = None;
            return None;
        }
        if ch.is_control() || ch == '\u{feff}' {
            return None;
        }
        let id = font.glyph_id(ch);
        if let Some((prev_face, prev_script, prev_id)) = self.previous
            && prev_face == run.variant
            && prev_script == run.script
        {
            self.x += run.factor() * font.kern(prev_id, id);
        }
        let origin = self.x;
        self.x += run.factor() * font.h_advance(id);
        self.previous = Some((run.variant, run.script, id));
        Some((id, origin))
    }
}

struct SpanCursor<'a> {
    spans: &'a [StyleSpan],
    index: usize,
}

impl<'a> SpanCursor<'a> {
    fn new(spans: &'a [StyleSpan], start: usize) -> Self {
        let index = spans.partition_point(|s| s.range.end <= start);
        Self { spans, index }
    }

    fn flags_at(&mut self, at: usize) -> StyleFlags {
        while self
            .spans
            .get(self.index)
            .is_some_and(|s| s.range.end <= at)
        {
            self.index += 1;
        }
        self.spans
            .get(self.index)
            .filter(|s| s.range.contains(&at))
            .map_or(StyleFlags::NONE, |s| s.flags)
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
    mod jump;
    mod justification;
    mod options;
    mod publisher;
    mod search;
    #[cfg(feature = "shaping")]
    mod shaping;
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
            TextReader::from_publication(book.clone(), 0, FONT, frame, TextStyle::new(30)).unwrap()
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

    fn epub_with_body(body: &str) -> Rc<Epub> {
        Rc::new(Epub::load(&epub_bytes(body)).unwrap())
    }

    #[cfg(feature = "references")]
    #[test]
    fn selection_text_streams_beyond_collection_limits_without_disturbing_the_page() {
        let body = alloc::format!(
            "{}<em>été</em> &amp; café.{}",
            "In summer ".repeat(14_000),
            " Another line.".repeat(8_000)
        );
        let bytes = epub_bytes(&body);
        let book =
            Publication::with_limits(bytes.as_slice(), crate::EpubLimits::embedded()).unwrap();
        assert!(matches!(book.open_chapter(0), Err(EpubError::Limit)));
        let screen = frame(240, 320);
        let streamed =
            TextReader::from_publication(book.into(), 0, FONT, &screen, TextStyle::new(20))
                .unwrap();
        let eager = TextReader::from_epub(epub_with_body(&body), FONT, &screen, TextStyle::new(20))
            .unwrap();
        for reader in [&streamed, &eager] {
            let before = (reader.position(), reader.indexed_pages());
            let start = ReadingPosition {
                chapter: Some(0),
                byte_offset: 140_000,
            };
            let (at, text, finished) = reader.selection_text(start, "été & café".len()).unwrap();
            assert_eq!(at, start);
            assert_eq!(text, "été & café");
            assert!(!finished);
            let (at, text, _) = reader
                .selection_text(
                    ReadingPosition {
                        byte_offset: 140_001,
                        ..start
                    },
                    3,
                )
                .unwrap();
            assert_eq!(at.byte_offset, 140_002);
            assert_eq!(text, "t");
            assert!(
                reader
                    .selection_text(
                        ReadingPosition {
                            chapter: Some(1),
                            ..start
                        },
                        1
                    )
                    .is_err()
            );
            assert!(
                reader
                    .selection_text(
                        ReadingPosition {
                            byte_offset: u64::MAX,
                            ..start
                        },
                        1
                    )
                    .is_err()
            );
            assert_eq!(before, (reader.position(), reader.indexed_pages()));
        }
    }

    fn epub_bytes(body: &str) -> Vec<u8> {
        tagged_epub_bytes(body, "")
    }

    fn tagged_epub_bytes(body: &str, metadata: &str) -> Vec<u8> {
        use alloc::format;
        let opf = format!(
            "<package>{metadata}<manifest><item id='c' href='c.xhtml' media-type='application/xhtml+xml'/></manifest><spine><itemref idref='c'/></spine></package>"
        );
        let html = format!("<html><body>{body}</body></html>");
        let mut file = Vec::new();
        let mut directory = Vec::new();
        for (name, data) in [
            (
                "META-INF/container.xml",
                "<container><rootfiles><rootfile full-path='book.opf'/></rootfiles></container>",
            ),
            ("book.opf", opf.as_str()),
            ("c.xhtml", html.as_str()),
        ] {
            let offset = file.len();
            file.extend_from_slice(b"PK\x03\x04\x14\0\0\0\0\0\0\0\0\0");
            file.extend(crc32fast::hash(data.as_bytes()).to_le_bytes());
            file.extend((data.len() as u32).to_le_bytes().repeat(2));
            file.extend((name.len() as u16).to_le_bytes());
            file.extend([0; 2]);
            directory.extend_from_slice(b"PK\x01\x02\x14\0");
            directory.extend_from_slice(&file[offset + 4..]);
            directory.extend([0; 10]);
            directory.extend((offset as u32).to_le_bytes());
            directory.extend_from_slice(name.as_bytes());
            file.extend_from_slice(name.as_bytes());
            file.extend_from_slice(data.as_bytes());
        }
        let start = file.len() as u32;
        file.extend_from_slice(&directory);
        file.extend_from_slice(b"PK\x05\x06\0\0\0\0\x03\0\x03\0");
        file.extend((directory.len() as u32).to_le_bytes());
        file.extend(start.to_le_bytes());
        file.extend([0; 2]);
        file
    }

    #[test]
    fn chapter_footer_lookahead_is_a_total_budget_across_turns_and_repaints() {
        use crate::controls::{Command, ReaderScreen};
        let file = epub_bytes(&"a long chapter with many pages ".repeat(4000));
        let book = Rc::new(Publication::open(file.as_slice()).unwrap());
        let panel = frame(240, 320);
        let reader =
            TextReader::from_publication_with_inset(book, 0, FONT, &panel, TextStyle::new(20), 54)
                .unwrap();
        let mut screen = ReaderScreen::new(reader, FONT, 20);
        for page in 1..=4 {
            let anchor = screen.anchor();
            for _ in 0..2 {
                assert_eq!(screen.index_chapter(64), None);
                assert_eq!(screen.reader().indexed_pages(), 64);
                assert_eq!(screen.anchor(), anchor);
                let progress = screen.reader().progress();
                assert_eq!(progress.chapter_pages, None);
                assert_eq!(progress.page, page);
                assert!(progress.book_permille < 1000);
            }
            screen.handle(Command::Right, &panel).unwrap();
        }
    }

    #[test]
    fn blockquote_renders_indent_and_rule_in_gray8_and_mono1_with_accurate_hit_testing() {
        let book = epub_with_body(
            "<p>Normal line</p><blockquote><p>Quoted alpha beta</p><p>Second quoted</p></blockquote><p>After line</p>",
        );
        let style = TextStyle::new(24);
        for format in [PixelFormat::Gray8, PixelFormat::Mono1] {
            let mut panel = Frame::with_format(480, 400, format, 480 * 400).unwrap();
            let reader = TextReader::from_epub(book.clone(), FONT, &panel, style).unwrap();
            reader.render(&mut panel);

            let bar_x = usize::from(style.margin) + reader.metrics.quote_indent / 4;
            let quoted_line = reader.visible.iter().find(|l| l.blockquote).unwrap();
            let normal_line = &reader.visible[0];
            assert!(!normal_line.blockquote);

            let bar_y = usize::from(style.margin) + quoted_line.top + 8;
            let expected_gray = match format {
                PixelFormat::Gray8 => 140,
                PixelFormat::Mono1 => 0,
            };
            assert_eq!(panel.gray_at(bar_x, bar_y), expected_gray, "{format:?}");
            // No vertical rule in the gap above the blockquote.
            let before_y = usize::from(style.margin) + quoted_line.top - 1;
            assert_eq!(panel.gray_at(bar_x, before_y), 255, "{format:?}");

            // Tapping the vertical bar must not hit text; tapping the indented word hits "Quoted".
            assert_eq!(reader.page_byte_at(bar_x as u16, bar_y as u16), None);
            let word_x = (usize::from(style.margin) + reader.metrics.quote_indent + 6) as u16;
            let hit = reader.page_byte_at(word_x, bar_y as u16).unwrap();
            assert!(reader.page_text()[hit..].starts_with("Quoted"));
        }
    }

    #[test]
    fn scene_break_centers_horizontally_in_gray8_and_mono1() {
        let book = epub_with_body("<p>Above</p><hr/><p>Below</p>");
        let style = TextStyle::new(24);
        for format in [PixelFormat::Gray8, PixelFormat::Mono1] {
            let mut panel = Frame::with_format(480, 300, format, 480 * 300).unwrap();
            let reader = TextReader::from_epub(book.clone(), FONT, &panel, style).unwrap();
            reader.render(&mut panel);

            let hr_line = reader.visible.iter().find(|l| l.centered).unwrap();
            let y_top = usize::from(style.margin) + hr_line.top;
            let y_bot = (y_top + reader.metrics.font.height() as usize).min(panel.height());
            let mut min_x = usize::MAX;
            let mut max_x = 0usize;
            for y in y_top..y_bot {
                for x in 0..panel.width() {
                    if panel.gray_at(x, y) < 255 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                    }
                }
            }
            assert!(min_x < max_x, "{format:?}");
            let left_pad = min_x;
            let right_pad = panel.width() - 1 - max_x;
            assert!(
                left_pad.abs_diff(right_pad) <= 12,
                "{format:?}: left={left_pad}, right={right_pad}"
            );
        }
    }

    #[test]
    fn single_font_synthesizes_emphasis_unless_family_explicitly_requests_regular() {
        let plain = epub_with_body("<p>Harbour</p>");
        let italic = epub_with_body("<p><em>Harbour</em></p>");
        let bold = epub_with_body("<p><strong>Harbour</strong></p>");
        let bold_italic = epub_with_body("<p><strong><em>Harbour</em></strong></p>");
        let style = TextStyle::new(24);

        for format in [PixelFormat::Gray8, PixelFormat::Mono1] {
            let mut p1 = Frame::with_format(240, 120, format, 240 * 120).unwrap();
            let mut p2 = Frame::with_format(240, 120, format, 240 * 120).unwrap();

            // An explicit regular-only family stays byte-identical to plain text.
            TextReader::from_epub(plain.clone(), FONT, &p1, style)
                .unwrap()
                .render(&mut p1);
            TextReader::from_epub_with_fonts(italic.clone(), FontFamily::regular(FONT), &p2, style)
                .unwrap()
                .render(&mut p2);
            assert_eq!(p1.pixels(), p2.pixels(), "default {format:?}");

            // All host adapters use a single font by default.
            let render_synth = |book: &Rc<Epub>| {
                let mut f = Frame::with_format(240, 120, format, 240 * 120).unwrap();
                TextReader::from_epub(book.clone(), FONT, &f, style)
                    .unwrap()
                    .render(&mut f);
                f.pixels().to_vec()
            };
            let reg_px = render_synth(&plain);
            let ital_px = render_synth(&italic);
            let bold_px = render_synth(&bold);
            let bi_px = render_synth(&bold_italic);
            assert_ne!(reg_px, ital_px, "italic {format:?}");
            assert_ne!(reg_px, bold_px, "bold {format:?}");
            assert_ne!(ital_px, bold_px, "italic vs bold {format:?}");
            assert_ne!(bold_px, bi_px, "bold vs bold_italic {format:?}");
        }

        // Explicit style face slices support layout, hit-testing, selection, and reflow.
        let mut panel = frame(240, 120);
        let full_family = FontFamily::regular(FONT)
            .with_italic(FONT)
            .with_bold(FONT)
            .with_bold_italic(FONT);
        let mixed =
            epub_with_body("<p>One <em>two</em> <strong>three</strong> <b><i>four</i></b></p>");
        let mut styled_reader =
            TextReader::from_epub_with_fonts(mixed.clone(), full_family, &panel, style).unwrap();
        styled_reader.render_selection(&mut panel, Some(4..7));
        let hit_y = (usize::from(style.margin) + 8) as u16;
        let hit_x = (usize::from(style.margin) + 6) as u16;
        assert_eq!(styled_reader.page_byte_at(hit_x, hit_y), Some(0));
        let anchor = styled_reader.position();
        assert!(
            styled_reader
                .try_reflow_with_fonts(full_family, &panel, TextStyle::new(20), anchor)
                .unwrap()
        );

        // Invalid optional font slices are rejected cleanly.
        for bad in [
            FontFamily::regular(FONT).with_italic(b"bad"),
            FontFamily::regular(FONT).with_bold(b"bad"),
            FontFamily::regular(FONT).with_bold_italic(b"bad"),
        ] {
            assert_eq!(
                TextReader::from_epub_with_fonts(italic.clone(), bad, &panel, style).err(),
                Some(TextError::InvalidFont)
            );
        }
    }

    #[test]
    fn bottom_inset_reserves_footer_space_and_tracks_book_progress() {
        const SAMPLE: &[u8] = include_bytes!("../tests/fixtures/the-tide-clock.epub");
        let book = Rc::new(Publication::open(SAMPLE).unwrap());
        let mut panel = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let style = TextStyle {
            font_size: 24,
            margin: 12,
            line_gap: 6,
        };
        let mut reader =
            TextReader::from_publication_with_inset(book, 0, FONT, &panel, style, 54).unwrap();
        let mut seen = Vec::new();
        loop {
            let _ = reader.try_index_more(64);
            let p = reader.progress();
            assert!(p.chapter_pages.is_some_and(|n| p.page <= n));
            assert!(p.book_permille <= 1000);
            if let Some(&prev) = seen.last() {
                assert!(p.book_permille >= prev);
            }
            seen.push(p.book_permille);
            reader.render(&mut panel);
            // Book text must never paint inside the reserved bottom 54 px band.
            for y in 746..800 {
                for x in 0..480 {
                    assert_eq!(panel.gray_at(x, y), 255, "ink in footer at ({x}, {y})");
                }
            }
            if !reader.try_turn(Input::Next).unwrap() {
                break;
            }
        }
        assert_eq!(seen.last(), Some(&1000));
        // Reflowing preserves the bottom inset even at minimal margins.
        let anchor = reader.position();
        assert!(
            reader
                .try_reflow(
                    FONT,
                    &panel,
                    TextStyle {
                        font_size: 22,
                        margin: 8,
                        line_gap: 4,
                    },
                    anchor,
                )
                .unwrap()
        );
        reader.render(&mut panel);
        for y in 746..800 {
            for x in 0..480 {
                assert_eq!(panel.gray_at(x, y), 255, "reflow ink at ({x}, {y})");
            }
        }
    }
}
