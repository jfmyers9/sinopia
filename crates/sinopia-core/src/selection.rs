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
    pub fn anchored(&self) -> bool {
        self.first.is_some()
    }
    pub fn start(&mut self) {
        self.first = Some(self.cursor.clone());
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
    let mut out = Vec::new();
    let pos = reader.position();
    let text = reader.page_text();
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
