//! Optional host font cascade within the portable line boxes. Wrapping,
//! source ranges and page indexes are independent of host fonts. A host
//! supplies ink plus UTF-16 caret offsets for the same shaped run. Reader
//! input and selections continue to use grapheme-aligned UTF-8 offsets.
use super::{Frame, Line, Placement, SpanCursor, StyleFlags, StyleSpan, StyledPen, TextReader};
use ab_glyph::ScaleFont;
use alloc::vec::Vec;
use core::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

pub(super) type Shaper = fn(&str, (usize, usize), (bool, bool), &mut [u8], &mut [f32]) -> bool;

// Per visible line. Exceeding any limit leaves the original portable
// advances and glyphs in place, even when the host declines a run.
const MAX_LINE: usize = 8192;
const MAX_BYTES: usize = 512;
const MAX_RUNS: usize = 64;
const MAX_INK: usize = 1024 * 1024;

#[derive(PartialEq, Eq)]
enum Group {
    Portable,
    RightToLeft,
    Fallback,
}

struct Span {
    bytes: Range<usize>,
    left: usize,
    width: usize,
    top: usize,
    mask: Vec<u8>,
    carets: Vec<f32>,
}

#[derive(Default)]
pub(super) struct Shaped(Vec<Span>);

impl TextReader<'_> {
    /// Install a synchronous, paint-only host fallback. Arguments are
    /// text, (width, height), (bold, italic), an optional zeroed row-major
    /// ink mask (255 = black), and x offsets for all UTF-16 boundaries.
    /// Return false to retain the original portable glyphs.
    pub fn set_shaper(&mut self, shaper: Shaper) {
        self.shaper = Some(shaper);
    }

    pub(super) fn shape_line(
        &self,
        line: &Line,
        place: Placement,
        base: usize,
        text: &str,
        spans: &[StyleSpan],
        paint: bool,
    ) -> Shaped {
        let mut result = Shaped::default();
        let Some(shape) = self.shaper else {
            return result;
        };
        if text.len() > MAX_LINE || text.is_ascii() {
            return result;
        }
        let mut pen = StyledPen::spaced(place.extra, self.metrics.options.hyphenate);
        let mut cursor = SpanCursor::new(spans, base);
        let mut clusters = text.grapheme_indices(true).peekable();
        let mut remaining = MAX_INK;
        let mut calls = 0;
        while let Some((start, cluster)) = clusters.next() {
            if calls == MAX_RUNS {
                break;
            }
            let flags = cursor.flags_at(base + start);
            let run = self.metrics.run(line.heading, flags);
            let font = run.font;
            let kind = |s: &str| {
                if s.chars()
                    .any(|c| matches!(c as u32, 0x590..=0x8ff | 0xfb1d..=0xfdff | 0xfe70..=0xfefc))
                {
                    Group::RightToLeft
                } else if s.chars().any(|c| {
                    matches!(c as u32, 0x900..=0x109f | 0x1780..=0x17ff | 0x1f000..=0x1faff)
                        || (!c.is_ascii()
                            && !c.is_control()
                            && c != '\u{ad}'
                            && font.glyph_id(c).0 == 0)
                }) {
                    Group::Fallback
                } else {
                    Group::Portable
                }
            };
            let group = kind(cluster);
            let left = (pen.x + 0.5) as usize;
            let mut end = start + cluster.len();
            for ch in cluster.chars() {
                pen.advance(run, ch);
            }
            if group == Group::Portable || cluster.len() > MAX_BYTES {
                continue;
            }
            while let Some(&(at, next)) = clusters.peek() {
                if at + next.len() - start > MAX_BYTES
                    // Block metadata on the first glyph does not change its face.
                    || cursor.flags_at(base + at).bits() != flags.bits()
                    || !(kind(next) == group
                        || (group == Group::RightToLeft
                            && next == " "
                            && clusters
                                .clone()
                                .nth(1)
                                .is_some_and(|(_, after)| kind(after) == group)))
                {
                    break;
                }
                clusters.next();
                for ch in next.chars() {
                    pen.advance(run, ch);
                }
                end = at + next.len();
            }
            let width = ((pen.x + 0.5) as usize).saturating_sub(left);
            let height = (font.height() * run.factor() + 0.5) as usize;
            let Some(size) = width.checked_mul(height) else {
                continue;
            };
            if size == 0 || size > remaining {
                continue;
            }
            remaining -= size;
            let part = &text[start..end];
            let count = part.encode_utf16().count() + 1;
            let mut mask = Vec::new();
            let mut carets = Vec::new();
            let len = if paint { size } else { 0 };
            if mask.try_reserve_exact(len).is_err()
                || carets.try_reserve_exact(count).is_err()
                || result.0.try_reserve(1).is_err()
            {
                break;
            }
            mask.resize(len, 0);
            carets.resize(count, 0.);
            let style = (
                self.metrics.options.bold || flags.contains(StyleFlags::BOLD),
                flags.contains(StyleFlags::ITALIC),
            );
            calls += 1;
            if !shape(part, (width, height), style, &mut mask, &mut carets)
                || !carets.iter().all(|&x| x.is_finite())
            {
                continue;
            }
            for x in &mut carets {
                *x = x.clamp(0., width as f32);
            }
            let top = self.metrics.top()
                + line.top
                + (font.ascent() * (1. - run.factor()) + run.shift()).max(0.) as usize;
            result.0.push(Span {
                bytes: start..end,
                left: place.left + left,
                width,
                top,
                mask,
                carets,
            });
        }
        result
    }
}

impl Shaped {
    pub(super) fn active(&self) -> bool {
        !self.0.is_empty()
    }

    pub(super) fn replaces(&self, at: usize) -> bool {
        self.0
            .get(self.0.partition_point(|s| s.bytes.end <= at))
            .is_some_and(|s| s.bytes.contains(&at))
    }

    pub(super) fn paint(&self, frame: &mut Frame) {
        for span in &self.0 {
            for (row, line) in span.mask.chunks_exact(span.width).enumerate() {
                for (column, &ink) in line.iter().enumerate().filter(|(_, v)| **v != 0) {
                    frame.blend_black(
                        (span.left + column) as i32,
                        (span.top + row) as i32,
                        f32::from(ink) / 255.,
                    );
                }
            }
        }
    }

    pub(super) fn hit(&self, text: &str, x: usize) -> Option<usize> {
        let span = self
            .0
            .iter()
            .find(|s| (s.left..s.left + s.width).contains(&x))?;
        let mut i = 0;
        let x = (x - span.left) as f32 + 0.5;
        for (at, cluster) in text[span.bytes.clone()].grapheme_indices(true) {
            let a = span.carets[i];
            i += cluster.encode_utf16().count();
            let b = span.carets[i];
            if (a.min(b)..a.max(b)).contains(&x) {
                return Some(span.bytes.start + at);
            }
        }
        None
    }

    pub(super) fn columns(
        &self,
        text: &str,
        word: Range<usize>,
        mut xs: Range<usize>,
    ) -> Range<usize> {
        for span in &self.0 {
            let lo = word.start.max(span.bytes.start);
            let hi = word.end.min(span.bytes.end);
            if lo >= hi {
                continue;
            }
            let index = |i| text[span.bytes.start..i].encode_utf16().count();
            let carets = &span.carets[index(lo)..=index(hi)];
            if lo == word.start {
                xs.start =
                    span.left + carets.iter().copied().fold(f32::INFINITY, f32::min) as usize;
            }
            if hi == word.end {
                xs.end = span.left + (carets.iter().copied().fold(0., f32::max) + 0.5) as usize;
            }
        }
        xs
    }
}
