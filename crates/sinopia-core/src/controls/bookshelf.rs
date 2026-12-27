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

/// Sinopia's open-book mark in 44 × 33 logical pixels.
pub fn book_icon(frame: &mut Frame, left: usize, top: usize, scale: usize) {
    if scale == 0
        || scale > frame.width().saturating_sub(left) / 44
        || scale > frame.height().saturating_sub(top) / 33
    {
        return;
    }
    for i in 0..22 {
        let bend = (22 - i) * (22 - i) / 96;
        for x in [21 - i, 22 + i] {
            for y in 0..28 {
                let ink = !(22..25).contains(&y) && !(20..23).contains(&x);
                for dx in 0..scale {
                    for dy in 0..scale {
                        frame.set_gray(
                            left + x * scale + dx,
                            top + (bend + y) * scale + dy,
                            if ink { 0 } else { 255 },
                        );
                    }
                }
            }
        }
    }
}

/// Render a border, moon and hatched hills without allocating a second image.
/// At 144 × 224 this is the X4 monochrome jacket. Gray8 uses the same ink.
pub fn landscape(frame: &mut Frame, left: usize, top: usize, w: usize, h: usize) {
    if w == 0
        || h == 0
        || w > frame.width().saturating_sub(left)
        || h > frame.height().saturating_sub(top)
    {
        return;
    }
    for dx in 0..w {
        let x = dx * 144 / w;
        let horizon = 126
            - ridge(
                x * 387 / 143 + 55,
                &[0, 10, 6, 15, 22, 13, 31, 27, 16, 6, 9, 20, 12],
            );
        for dy in 0..h {
            let y = dy * 224 / h;
            let border = ((7..137).contains(&x) && (8..216).contains(&y))
                && (!(9..135).contains(&x) || !(10..214).contains(&y));
            let star = [(31, 44), (106, 52), (68, 30)]
                .iter()
                .any(|&(a, b)| (x == a && y.abs_diff(b) <= 4) || (y == b && x.abs_diff(a) <= 4));
            let moon = x.abs_diff(73).pow(2) + y.abs_diff(93).pow(2) <= 42 * 42;
            let ink = if y >= horizon {
                y < horizon + 24 && (x + y - horizon).is_multiple_of(5)
            } else {
                moon || star
            };
            frame.set_gray(left + dx, top + dy, if border || ink { 255 } else { 0 });
        }
    }
}

/// Interpolate thirteen heights over the original jacket interior (55..443).
pub fn ridge(x: usize, heights: &[u16; 13]) -> usize {
    let step = (x.clamp(55, 442) - 55) * 12;
    let i = step / 388;
    let t = step % 388;
    (usize::from(heights[i]) * (388 - t) + usize::from(heights[i + 1]) * t) / 388
}
