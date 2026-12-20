//! Incremental, left-to-right plain text layout. Source ranges always refer
//! to the original UTF-8 bytes, including whitespace consumed by wrapping.
use crate::{Frame, Input, View};
use ab_glyph::{Font, FontRef, GlyphId, PxScaleFont, ScaleFont, point};
use alloc::vec::Vec;
use core::{fmt, ops::Range};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug)]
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

/// Borrows the book and font. Only the current page's line ends and one
/// byte offset per preceding page are retained. Rebuild to change geometry.
pub struct TextReader<'a> {
    text: &'a str,
    font: Typeface<'a>,
    margin: usize,
    width: f32,
    stride: usize,
    rows: usize,
    history: Vec<usize>,
    start: usize,
    ends: Vec<usize>,
}

impl<'a> TextReader<'a> {
    /// Use the same panel dimensions for layout and subsequent renders.
    pub fn new(
        text: &'a str,
        font_bytes: &'a [u8],
        frame: &Frame,
        style: TextStyle,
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
        let font = face.into_scaled(scale);
        let margin = usize::from(style.margin);
        let width = frame.width().saturating_sub(2 * margin);
        let height = frame.height().saturating_sub(2 * margin);
        if width == 0 || (height as f32) < scale {
            return Err(TextError::PageTooSmall);
        }
        let whole = scale as usize;
        let line_height = whole + usize::from(scale > whole as f32);
        let stride = line_height + usize::from(style.line_gap);
        let rows = 1 + (height - line_height) / stride;
        let mut reader = Self {
            text,
            font,
            margin,
            width: width as f32,
            stride,
            rows,
            history: Vec::new(),
            start: 0,
            ends: Vec::new(),
        };
        reader.layout(0);
        Ok(reader)
    }

    /// Includes consumed line separators. Empty input has one empty page.
    pub fn page_range(&self) -> Range<usize> {
        self.start..self.ends.last().copied().unwrap_or(self.start)
    }

    fn layout(&mut self, start: usize) {
        self.start = start;
        self.ends.clear();
        let mut at = start;
        while at < self.text.len() && self.ends.len() < self.rows {
            at += line_len(&self.font, &self.text[at..], self.width);
            self.ends.push(at);
        }
    }
}

impl View for TextReader<'_> {
    fn page_number(&self) -> Option<usize> {
        Some(self.history.len() + 1)
    }

    fn handle(&mut self, input: Input) -> bool {
        let start = match input {
            Input::Previous => {
                let Some(start) = self.history.pop() else {
                    return false;
                };
                start
            }
            Input::Next => {
                let end = self.page_range().end;
                if end == self.text.len() {
                    return false;
                }
                self.history.push(self.start);
                end
            }
        };
        self.layout(start);
        true
    }

    fn render(&self, frame: &mut Frame) {
        for row in frame.rows_mut() {
            row.fill(255);
        }
        let mut start = self.start;
        for (row, &end) in self.ends.iter().enumerate() {
            let baseline = (self.margin + row * self.stride) as f32 + self.font.ascent();
            let mut pen = Pen::default();
            for ch in self.text[start..end].trim_end().chars() {
                let Some((id, x)) = pen.advance(&self.font, ch) else {
                    continue;
                };
                let position = point(self.margin as f32 + x, baseline);
                let glyph = id.with_scale_and_position(self.font.scale(), position);
                if let Some(outline) = self.font.outline_glyph(glyph) {
                    let corner = outline.px_bounds().min;
                    outline.draw(|dx, dy, coverage| {
                        frame.blend_black(
                            corner.x as i32 + dx as i32,
                            corner.y as i32 + dy as i32,
                            coverage,
                        );
                    });
                }
            }
            start = end;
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
fn line_len(font: &Typeface<'_>, text: &str, width: f32) -> usize {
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
    const FONT: &[u8] = include_bytes!("../../../assets/fonts/LiberationSerif-Regular.ttf");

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
    fn rejects_bad_fonts_and_impossible_layouts() {
        let panel = frame(160, 90);
        let error =
            |font: &[u8], size| TextReader::new("X", font, &panel, TextStyle::new(size)).err();
        assert_eq!(error(b"invalid", 20), Some(TextError::InvalidFont));
        assert_eq!(error(FONT, 0), Some(TextError::InvalidSize));
        assert_eq!(error(FONT, u16::MAX), Some(TextError::PageTooSmall));
    }
}
