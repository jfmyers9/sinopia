//! Draw, selection and pointer hits share one wrapped layout. Each offset
//! fits in the draft's 4 KiB limit and falls on a grapheme boundary.
use super::{Draft, Frame, SANS, draw};
use ab_glyph::{Font, FontRef, ScaleFont};
use sinopia_core::controls::labels::measure;
use unicode_segmentation::UnicodeSegmentation;

struct Field {
    starts: Vec<usize>,
    top: usize,
    lines: usize,
    unit: usize,
    right: usize,
}

impl Field {
    fn new(draft: &Draft, frame: &Frame, unit: usize) -> Option<Self> {
        let text = &draft.row.note;
        let right = frame.width().checked_sub(unit)?;
        let width = right.checked_sub(unit)?;
        let height = frame.height().checked_sub(21 * unit)?;
        let lines = (height / (3 * unit / 2)).max(1);
        let mut starts = Vec::new();
        starts.try_reserve_exact(text.len() + 1).ok()?;
        let mut offset = 0;
        loop {
            starts.push(offset);
            let len = measure(SANS, &text[offset..], 5 * unit / 4, width);
            if len == 0 {
                break;
            }
            offset += len;
            if offset == text.len() && !text.ends_with(['\r', '\n', '\u{2028}', '\u{2029}']) {
                break;
            }
        }
        // Keep visible text stationary while a drag moves the caret. Scroll
        // only when the caret leaves the viewport or the line count shrinks.
        let line = starts.partition_point(|&i| i <= draft.head()) - 1;
        let top = draft.first_line.get().clamp(
            (line + 1).saturating_sub(lines),
            line.min(starts.len().saturating_sub(lines)),
        );
        draft.first_line.set(top);
        Some(Self {
            starts,
            top,
            lines,
            unit,
            right,
        })
    }

    fn offsets(&self, text: &str, row: usize) -> std::ops::Range<usize> {
        let i = row + self.top;
        self.starts[i]..self.starts.get(i + 1).copied().unwrap_or(text.len())
    }

    // Same advances and pair kerning as controls::labels. Expose stops at
    // cluster boundaries only. A click past a hard break stays on this line.
    fn stops(&self, text: &str, row: usize) -> impl Iterator<Item = (usize, usize)> {
        let range = self.offsets(text, row);
        let line = text[range.clone()].trim_end_matches(['\r', '\n', '\u{2028}', '\u{2029}']);
        let mut x = self.unit as f32;
        let mut previous = None;
        let font = FontRef::try_from_slice(SANS)
            .unwrap()
            .into_scaled((5 * self.unit / 4) as f32);
        std::iter::once((range.start, self.unit)).chain(line.grapheme_indices(true).map(
            move |(offset, cluster)| {
                for ch in cluster.chars() {
                    if ch == '\t' {
                        x += 4.0 * font.h_advance(font.glyph_id(' '));
                        previous = None;
                    } else if !ch.is_control() && ch != '\u{feff}' {
                        let id = font.glyph_id(ch);
                        if let Some(prev) = previous {
                            x += font.kern(prev, id);
                        }
                        x += font.h_advance(id);
                        previous = Some(id);
                    }
                }
                (
                    range.start + offset + cluster.len(),
                    (x.round() as usize).min(self.right - 1),
                )
            },
        ))
    }

    fn point(&self, text: &str, (x, y): (u16, u16)) -> usize {
        let row = usize::from(y).saturating_sub(11 * self.unit) / (3 * self.unit / 2);
        let row = row.min(self.lines - 1);
        if self.top + row >= self.starts.len() {
            return text.len();
        }
        self.stops(text, row)
            .min_by_key(|(_, at)| at.abs_diff(usize::from(x)))
            .unwrap()
            .0
    }
}

impl Draft {
    pub(super) fn select_points(
        &mut self,
        from: (u16, u16),
        to: (u16, u16),
        frame: &Frame,
        u: usize,
    ) -> bool {
        if !(10 * u + u / 2..frame.height().saturating_sub(10 * u)).contains(&usize::from(from.1)) {
            return false;
        }
        let Some(field) = Field::new(self, frame, u) else {
            return false;
        };
        self.select(
            field.point(&self.row.note, from),
            field.point(&self.row.note, to),
        );
        true
    }

    pub(super) fn draw_field(&self, frame: &mut Frame, u: usize) {
        let Some(field) = Field::new(self, frame, u) else {
            return;
        };
        let text = &self.row.note;
        let range = self.range();
        let size = 5 * u / 4;
        if text.is_empty() {
            draw(
                frame,
                SANS,
                "Write a note…",
                u + u / 2,
                11 * u,
                size,
                field.right,
            );
        }
        for row in 0..field.lines.min(field.starts.len() - field.top) {
            let y = 11 * u + row * (3 * u / 2);
            let line = field.offsets(text, row);
            let mut left = u;
            let mut right = u;
            for (at, x) in field.stops(text, row) {
                if at <= range.start {
                    left = x;
                }
                if at <= range.end {
                    right = x;
                }
            }
            let caret = range.is_empty()
                && (line.contains(&range.start)
                    || field.top + row + 1 == field.starts.len() && range.start == line.end);
            if range.start < line.end
                && range.end >= line.end
                && text[line.clone()].ends_with(['\r', '\n', '\u{2028}', '\u{2029}'])
            {
                right = field.right;
            }
            if !range.is_empty() && right > left || caret {
                let end = if caret {
                    (left + (u / 8).max(1)).min(field.right)
                } else {
                    right
                };
                for py in y..y + size {
                    for px in left..end {
                        frame.set_gray(px, py, if caret { 16 } else { 166 });
                    }
                }
            }
            draw(frame, SANS, &text[line], u, y, size, field.right);
        }
    }
}
