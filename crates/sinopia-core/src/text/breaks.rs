//! Discretionary breaks are layout decisions. They never enter page text,
//! highlights, lookup offsets or stored positions.
use super::{Metrics, SpanCursor, StyleFlags, StyleSpan, StyledPen};
use unicode_segmentation::UnicodeSegmentation;

pub(super) fn paragraph(previous: &str, epub: bool) -> bool {
    if epub {
        // The normalized spine uses a single LF for a line break.
        previous.ends_with("\n\n") || previous.ends_with('\u{2029}')
    } else {
        previous.ends_with(['\r', '\n', '\u{2029}'])
    }
}

fn vowel(b: u8) -> bool {
    matches!(b, b'a' | b'e' | b'i' | b'o' | b'u')
}

// A conservative fallback for lowercase Latin prose, not a dictionary.
// Split before the onset in V-CV or VC-CV, avoiding common digraphs.
// Inspect only letters already consumed (including the overflow letter).
fn candidate(word: &[u8]) -> bool {
    let [.., a, b, c, d, _] = *word else {
        return false;
    };
    !vowel(c)
        && vowel(d)
        && (vowel(b)
            || (vowel(a)
                && !matches!(
                    &[b, c],
                    b"ch" | b"sh" | b"th" | b"ph" | b"ck" | b"ng" | b"wh" | b"gh"
                )))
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
        let mut automatic = enabled;
        // Widths at the three most recent boundaries suffice to reserve
        // the hyphen and leave three letters on both sides. No lookahead
        // into the next stream block and no per-word allocation.
        let mut recent = [pen; 3];
        for (at, cluster) in text.grapheme_indices(true) {
            if matches!(cluster, "\n" | "\r" | "\r\n" | "\u{2028}" | "\u{2029}") {
                return (at + cluster.len(), false);
            }
            let end = at + cluster.len();
            if enabled && cluster == "\u{ad}" {
                automatic = false;
                if has_word
                    && at > word_start
                    && pen.fits_hyphen(self.run(heading, StyleFlags::NONE), width)
                {
                    wrap = Some((end, true));
                }
                continue;
            }
            if automatic {
                if cluster.len() == 1 && cluster.as_bytes()[0].is_ascii_lowercase() {
                    let word = &text.as_bytes()[word_start..end];
                    recent[end % 3] = pen;
                    if word.len() >= 6
                        && candidate(word)
                        && recent[(end - 2) % 3]
                            .fits_hyphen(self.run(heading, StyleFlags::NONE), width)
                    {
                        wrap = Some((end - 3, true));
                    }
                } else {
                    automatic = false;
                }
            }
            for (ch_off, ch) in cluster.char_indices() {
                let flags = cursor.flags_at(base + at + ch_off);
                pen.advance(self.run(heading, flags), ch);
            }
            let space = cluster.trim().is_empty() && !matches!(cluster, "\u{a0}" | "\u{202f}");
            if space {
                if has_word {
                    wrap = Some((end, false));
                } else if pen.x > width {
                    return (end, false);
                }
                word_start = end;
                automatic = enabled;
                continue;
            }
            if pen.x > width && at > 0 {
                return wrap.unwrap_or((at, false));
            }
            has_word = true;
            if cluster == "-" {
                wrap = Some((end, false));
            }
        }
        (text.len(), false)
    }
}
