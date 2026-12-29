//! Word selection uses the same normalized UTF-8 bytes as passage restore.
use crate::{Input, ReadingPosition, TextReader};
use alloc::vec::Vec;
use core::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Debug)]
pub struct Selection {
    first: Option<Range<usize>>,
    cursor: Range<usize>,
}

fn words(text: &str) -> impl DoubleEndedIterator<Item = Range<usize>> + '_ {
    text.unicode_word_indices().map(|(i, w)| i..i + w.len())
}

impl Selection {
    pub fn new(page: &str) -> Option<Self> {
        Some(Self {
            first: None,
            cursor: words(page).next()?,
        })
    }
    pub fn range(&self) -> Range<usize> {
        let first = self.first.as_ref().unwrap_or(&self.cursor);
        first.start.min(self.cursor.start)..first.end.max(self.cursor.end)
    }
    /// Fixed word start and moving word range, for continuing a selection
    /// in a different text window without losing its direction.
    #[cfg(feature = "references")]
    pub fn endpoints(&self) -> (usize, Range<usize>) {
        let fixed = self.first.as_ref().unwrap_or(&self.cursor);
        (fixed.start, self.cursor.clone())
    }

    pub fn anchored(&self) -> bool {
        self.first.is_some()
    }
    pub fn start(&mut self) {
        self.first = Some(self.cursor.clone());
    }
    /// Select whole words between two page-relative hit-test bytes. Start
    /// on a word. Ending in punctuation or a gap keeps the last crossed
    /// word. Preserve direction for subsequent keyboard extension.
    pub fn between(page: &str, from: usize, to: usize) -> Option<Self> {
        if to >= page.len() || !page.is_char_boundary(to) || !page.is_char_boundary(from) {
            return None;
        }
        let mut hits = words(page)
            .skip_while(|w| w.end <= from.min(to))
            .take_while(|w| w.start <= from.max(to));
        let left = hits.next()?;
        let right = hits.last().unwrap_or_else(|| left.clone());
        let (first, cursor) = if from <= to {
            (left, right)
        } else {
            (right, left)
        };
        first.contains(&from).then_some(Self {
            first: Some(first),
            cursor,
        })
    }

    /// A shifted step extends from the initial word. A plain step moves
    /// just the cursor. A boundary miss leaves the selection unchanged.
    pub fn step(&mut self, page: &str, input: Input, extend: bool) -> bool {
        let previous = self.cursor.clone();
        if !self.advance(page, input) {
            return false;
        }
        if extend {
            self.first.get_or_insert(previous);
        } else {
            self.first = None;
        }
        true
    }

    pub fn tap(&mut self, reader: &TextReader<'_>, x: u16, y: u16) -> bool {
        let Some(byte) = reader.page_byte_at(x, y) else {
            return false;
        };
        let Some(word) = words(reader.page_text()).find(|w| w.contains(&byte)) else {
            return false;
        };
        self.cursor = word;
        if !self.anchored() {
            self.start();
        }
        true
    }
    /// Move just one handle to the word under a release. In punctuation
    /// keep the last whole word on the selected side of the gap. Crossing
    /// the fixed word collapses the range to that word.
    pub fn move_edge(&mut self, page: &str, start: bool, byte: usize) -> bool {
        let Some(first) = &self.first else {
            return false;
        };
        let fixed = if (first.start <= self.cursor.start) == start {
            &self.cursor
        } else {
            first
        };
        let Some(next) = Self::between(page, fixed.start, byte) else {
            return false;
        };
        let previous = self.range();
        if (start && next.cursor.start > fixed.start) || (!start && next.cursor.start < fixed.start)
        {
            self.cursor = fixed.clone();
            self.start();
        } else {
            *self = next;
        }
        self.range() != previous
    }

    /// Adjust one edge by a whole word without crossing the opposite edge.
    /// Taps can run backwards. After adjustment the moving edge is the cursor.
    pub fn adjust(&mut self, page: &str, start: bool, direction: Input) -> bool {
        let Some(first) = self.first.as_ref() else {
            return false;
        };
        let (left, right) = if first.start <= self.cursor.start {
            (first, &self.cursor)
        } else {
            (&self.cursor, first)
        };
        let (moving, fixed) = if start { (left, right) } else { (right, left) };
        let mut next = Self {
            first: Some(fixed.clone()),
            cursor: moving.clone(),
        };
        if !next.advance(page, direction)
            || (start && next.cursor.start > fixed.start)
            || (!start && next.cursor.start < fixed.start)
        {
            return false;
        }
        *self = next;
        true
    }

    pub fn advance(&mut self, page: &str, input: Input) -> bool {
        let next = match input {
            Input::Previous => words(page).rev().find(|w| w.end <= self.cursor.start),
            Input::Next => words(page).find(|w| w.start >= self.cursor.end),
        };
        if let Some(word) = next {
            self.cursor = word;
            true
        } else {
            false
        }
    }
}

/// Restrict chapter-local highlights to the current page after pagination.
/// Ignore malformed boundaries. Reading remains available on allocation failure.
pub(crate) fn visible(
    reader: &TextReader<'_>,
    highlights: &[(ReadingPosition, u64)],
) -> Vec<Range<usize>> {
    visible_at(reader.position(), reader.page_text(), highlights)
}

pub(crate) fn visible_at(
    pos: ReadingPosition,
    text: &str,
    highlights: &[(ReadingPosition, u64)],
) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for &(start, end) in highlights {
        if start.chapter != pos.chapter {
            continue;
        }
        let from = start.byte_offset.saturating_sub(pos.byte_offset);
        let to = end.saturating_sub(pos.byte_offset).min(text.len() as u64);
        if from >= to {
            continue;
        }
        let range = from as usize..to as usize;
        if text.get(range.clone()).is_some() && out.try_reserve(1).is_ok() {
            out.push(range);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handles_snap_in_both_directions_and_stop_at_each_other() {
        let page = "Un café, tout chaud";
        let at = page.find("tout").unwrap();
        let mut s = Selection::between(page, at, at).unwrap();
        assert!(s.move_edge(page, true, 4));
        assert!(s.move_edge(page, false, 16));
        assert_eq!(&page[s.range()], "café, tout chaud");
        assert!(s.move_edge(page, false, page.find(',').unwrap()));
        assert_eq!(&page[s.range()], "café");
        assert!(!s.move_edge(page, true, 12));
        assert!(!s.move_edge(page, false, page.find('é').unwrap() + 1)); // interior UTF-8 byte
        assert!(s.adjust(page, false, Input::Next));
        assert_eq!(&page[s.range()], "café, tout");
    }

    #[test]
    fn adjust_either_edge_of_a_reverse_selection() {
        let page = "Un café, tout chaud";
        let mut s = Selection::between(page, page.find("tout").unwrap(), 3).unwrap();
        assert!(s.adjust(page, true, Input::Previous));
        assert!(s.adjust(page, false, Input::Next));
        assert_eq!(&page[s.range()], page);
        assert!(!s.adjust(page, false, Input::Next));
        for _ in 0..3 {
            assert!(s.adjust(page, true, Input::Next));
        }
        assert_eq!(&page[s.range()], "chaud");
        assert!(!s.adjust(page, false, Input::Previous));
    }

    #[test]
    fn drag_end_gaps_and_keyboard_keep_word_boundaries_and_direction() {
        let text = "Un café, résumé. 七";
        let cafe = text.find("café").unwrap();
        let resume = text.find("résumé").unwrap();
        let comma = text.find(',').unwrap();
        assert!(Selection::between(text, comma, resume).is_none());
        assert!(Selection::between(text, cafe, comma - 1).is_none()); // inside é
        assert!(Selection::between(text, cafe, text.len()).is_none());
        let mut s = Selection::between(text, 1, comma).unwrap();
        assert_eq!(&text[s.range()], "Un café");
        assert!(s.step(text, Input::Next, true));
        assert_eq!(&text[s.range()], "Un café, résumé");
        assert!(s.step(text, Input::Previous, false));
        assert_eq!(&text[s.range()], "café");
        let mut s = Selection::between(text, resume, cafe).unwrap();
        assert!(s.step(text, Input::Previous, true));
        assert!(!s.step(text, Input::Previous, false));
        assert_eq!(&text[s.range()], "Un café, résumé");
    }

    #[test]
    fn selection_extends_either_way_without_splitting_accents() {
        let text = "Un café, résumé. 七";
        let mut s = Selection::new(text).unwrap();
        assert!(s.advance(text, Input::Next));
        s.start();
        assert!(s.advance(text, Input::Previous));
        assert_eq!(&text[s.range()], "Un café");
        assert!(!s.advance(text, Input::Previous));
        assert!(s.advance(text, Input::Next));
        assert!(s.advance(text, Input::Next));
        assert_eq!(&text[s.range()], "café, résumé");
    }
}
