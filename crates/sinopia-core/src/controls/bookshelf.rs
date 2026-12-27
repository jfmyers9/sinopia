//! Shelf labels share a parsed font and draw into the caller's framebuffer.
use super::{Frame, TextError, draw_line};
use ab_glyph::{Font, FontRef, ScaleFont};

pub struct Labels<'a>(pub(super) FontRef<'a>);

impl<'a> Labels<'a> {
    pub fn new(bytes: &'a [u8]) -> Result<Self, TextError> {
        FontRef::try_from_slice(bytes)
            .map(Self)
            .map_err(|_| TextError::InvalidFont)
    }

    pub(super) fn width(font: &ab_glyph::PxScaleFont<FontRef<'_>>, text: &str) -> usize {
        text.chars()
            .map(|ch| font.h_advance(font.glyph_id(ch)))
            .sum::<f32>() as usize
    }

    /// Cut a long label at a word or grapheme boundary.
    pub fn fit(&self, size: f32, text: &str, width: usize) -> usize {
        crate::text::line_len(&self.0.clone().into_scaled(size), text, width as f32)
    }

    /// Fit a line of normalized EPUB text, consuming paragraph separators
    /// just like the book. The caller adds its paragraph gap only when true.
    #[cfg(feature = "references")]
    pub fn fit_epub(&self, size: f32, text: &str, width: usize) -> (usize, bool) {
        crate::text::epub_line_end(text, self.fit(size, text, width), false)
    }

    /// Single line clipped to a horizontal range. Ellipsize only when needed.
    pub fn line(
        &self,
        frame: &mut Frame,
        size: f32,
        text: &str,
        bounds: core::ops::Range<usize>,
        cy: usize,
        centered: bool,
    ) {
        let (left, right) = (bounds.start, bounds.end);
        if left >= right {
            return;
        }
        let font = self.0.clone().into_scaled(size);
        let w = right - left;
        let baseline = cy as f32 + font.ascent() - font.height() / 2.0;
        let cut = crate::text::line_len(&font, text, w as f32);
        if cut < text.len() {
            let end = right.saturating_sub(Self::width(&font, "…")).max(left);
            let n = crate::text::line_len(&font, text, (end - left) as f32);
            let part = text[..n].trim_end();
            draw_line(frame, &font, left, baseline, part, Some(end));
            draw_line(
                frame,
                &font,
                end.min(left + Self::width(&font, part)),
                baseline,
                "…",
                Some(right),
            );
        } else {
            let x = if centered {
                left + w.saturating_sub(Self::width(&font, text)) / 2
            } else {
                left
            };
            draw_line(frame, &font, x, baseline, text, Some(right));
        }
    }
}

impl Labels<'_> {
    /// A 56 × 88 fallback cover for list rows, including the outline.
    pub fn jacket(&self, frame: &mut Frame, left: usize, top: usize, title: &str) {
        if left.saturating_add(56) > frame.width() || top.saturating_add(88) > frame.height() {
            return;
        }
        for y in 0..88 {
            for x in 0..56 {
                let ink = !(5..54).contains(&x)
                    || !(2..86).contains(&y)
                    || ([14, 73].contains(&y) && (14..46).contains(&x));
                frame.set_gray(left + x, top + y, if ink { 0 } else { 255 });
            }
        }
        let mut rest = title.trim();
        for cy in [29, 44, 59] {
            let n = if cy == 59 {
                rest.len()
            } else {
                self.fit(15., rest, 44)
            };
            self.line(
                frame,
                15.,
                rest[..n].trim_end(),
                left + 8..left + 52,
                top + cy,
                true,
            );
            rest = rest[n..].trim_start();
            if rest.is_empty() {
                break;
            }
        }
    }
}
