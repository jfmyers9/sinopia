//! Discretionary breaks are layout decisions. They never enter page text,
//! highlights, lookup offsets or stored positions.
use super::{Ending, Gaps, Line, Metrics, SpanCursor, StyleFlags, StyleSpan, StyledPen};
use unicode_segmentation::UnicodeSegmentation;

pub(super) fn paragraph(previous: &str, epub: bool) -> bool {
    if epub {
        // The normalized spine uses a single LF for a line break.
        previous.ends_with("\n\n") || previous.ends_with('\u{2029}')
    } else {
        previous.ends_with(['\r', '\n', '\u{2029}'])
    }
}

impl Metrics<'_> {
    pub(super) fn line_len_styled(
        &self,
        heading: bool,
        base: usize,
        text: &str,
        width: f32,
        spans: &[StyleSpan],
    ) -> (usize, bool) {
        let enabled = self.options.hyphenate;
        let mut pen = StyledPen::spaced(0.0, enabled);
        let mut cursor = SpanCursor::new(spans, base);
        let mut wrap = None;
        let mut has_word = false;
        let mut word_start = 0;
        let mut before = pen;
        let mut gaps = Gaps::default();
        let mut count = 0;
        let space = if enabled && !heading {
            self.space_width()
        } else {
            0.0
        };
        let mut previous_width = 0.;
        for (at, cluster) in text.grapheme_indices(true) {
            if matches!(cluster, "\n" | "\r" | "\r\n" | "\u{2028}" | "\u{2029}") {
                return (at + cluster.len(), false);
            }
            let end = at + cluster.len();
            if enabled && cluster == "\u{ad}" {
                if has_word
                    && at > word_start
                    && pen.fits_hyphen(self.run(heading, StyleFlags::NONE), width)
                {
                    wrap = Some((end, true));
                }
                continue;
            }
            let x = pen.x;
            for (ch_off, ch) in cluster.char_indices() {
                let flags = cursor.flags_at(base + at + ch_off);
                pen.advance(self.run(heading, flags), ch);
                if enabled && gaps.starts_gap(ch) {
                    count += 1;
                    previous_width = x;
                }
            }
            if cluster.trim().is_empty() && !matches!(cluster, "\u{a0}" | "\u{202f}") {
                if has_word {
                    wrap = Some((end, false));
                } else if pen.x > width {
                    return (end, false);
                }
                word_start = end;
                before = pen;
                continue;
            }
            // Prefer a complete word if a small reduction of the existing
            // spaces buys it. Never squeeze glyphs, indentation or headings.
            if pen.x > width + space * 0.2 * count as f32 && at > 0 {
                // Leave already balanced lines alone. Otherwise compare the
                // available dictionary breaks of just the overflowing word.
                // An explicit soft hyphen takes priority over the dictionary.
                if enabled
                    && !heading
                    && (wrap.is_none() || width - previous_width > space * 0.5 * count as f32)
                    && !matches!(wrap, Some((_, true)))
                {
                    let word = &text[word_start..];
                    let mut mask = self.language.breaks(word);
                    if mask != 0 {
                        let mut cursor = SpanCursor::new(spans, base + word_start);
                        let mut trial = before;
                        for (i, ch) in word.char_indices() {
                            if mask == 0 || word_start + i > at {
                                break;
                            }
                            if mask & (1 << i) != 0 {
                                if !trial.fits_hyphen(self.run(heading, StyleFlags::NONE), width) {
                                    break;
                                }
                                wrap = Some((word_start + i, true));
                                mask &= mask - 1;
                            }
                            let flags = cursor.flags_at(base + word_start + i);
                            trial.advance(self.run(heading, flags), ch);
                        }
                    }
                }
                return wrap.unwrap_or((at, false));
            }
            has_word = true;
            if cluster == "-" {
                wrap = Some((end, false));
            }
        }
        (text.len(), false)
    }

    // Work only on the visible page, after all page/figure boundaries are
    // fixed. Each adjacent pair can move one whole word in either direction.
    // Restore the original split in O(lines) when switching back to Left.
    pub(super) fn balance(
        &self,
        lines: &mut [Line],
        mut start: usize,
        text: &str,
        spans: &[StyleSpan],
    ) {
        if !self.justified {
            for line in lines {
                line.end = line.end.wrapping_add_signed(-isize::from(line.shift));
                line.shift = 0;
            }
            return;
        }
        let body = |line: &Line| !line.heading && !line.centered && !line.right_aligned;
        let space = self.space_width();
        for i in 1..lines.len() {
            let a = &lines[i - 1];
            let b = &lines[i];
            let mid = a.end;
            let from = start;
            start = mid;
            if a.ending != Ending::Wrapped
                || !body(a)
                || !body(b)
                || a.blockquote != b.blockquote
                || b.indent != 0
                || b.end - from > 512
                || !text[..mid].ends_with(' ')
                || text[from..b.end].contains(['\t', '\u{a0}', '\u{202f}'])
            {
                continue;
            }
            let cost = |line: &Line, lo: usize, hi: usize| {
                let content = text[lo..hi].trim_end();
                let (ink, gaps) = self.measure_line(line, lo, content, spans);
                let slack = self.line_width(line.blockquote) - f32::from(line.indent) - ink;
                if slack < -0.2 * space * gaps as f32 || content.is_empty() {
                    return f32::INFINITY;
                }
                if line.ending == Ending::Fixed {
                    // Don't turn a closing phrase into a single trailing word.
                    return if gaps == 0 { 2. * space } else { 0. };
                }
                if gaps == 0 {
                    return f32::INFINITY;
                }
                (slack / gaps as f32).abs()
            };
            let left = cost(a, from, mid);
            let right = cost(b, mid, b.end);
            let worst = left.max(right);
            if worst < space * 0.5 {
                continue;
            }
            let split = if left > right {
                // Pull the next word up if it fits with slight tightening.
                text[mid..b.end].trim_end().find(' ').map(|at| mid + at + 1)
            } else {
                // Move a short word down into a line with large gaps.
                text[from..mid]
                    .trim_end()
                    .rfind(' ')
                    .map(|at| from + at + 1)
            };
            let Some(split) = split else {
                continue;
            };
            if split.abs_diff(mid) > 127 || text[split..].starts_with(' ') {
                continue;
            }
            let candidate = cost(a, from, split).max(cost(b, split, b.end));
            if candidate + 0.1 * space < worst {
                lines[i - 1].shift = (split as isize - mid as isize) as i8;
                lines[i - 1].end = split;
                start = split;
            }
        }
    }
}
