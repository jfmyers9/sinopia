//! A combining sequence is one matchable source span. The source and
//! normalized spellings are kept separately so reordering marks cannot
//! change a hit's UTF-8 offsets, excerpt or clipboard text.
use super::{Search, SearchError, collapse, fold};
use alloc::vec::Vec;
use core::ops::Range;
use unicode_normalization::char::{
    canonical_combining_class, decompose_canonical, is_combining_mark,
};

// Each non-ASCII query scalar takes at least two UTF-8 bytes and expands
// to at most four NFD scalars. Longer runs in a book cannot match a whole
// query. Skip them as a boundary rather than growing with the chapter.
const LIMIT: usize = 2 * Search::MAX_QUERY_BYTES;

#[derive(Default)]
pub(super) struct Segment {
    start: usize,
    pub source: Vec<char>,
    decomposed: Vec<char>,
    pub oversized: bool,
    space: bool,
}

impl Segment {
    pub fn folded(&self) -> impl Iterator<Item = char> + '_ {
        self.decomposed.iter().copied().flat_map(fold)
    }

    fn push(&mut self, at: usize, ch: char) -> Result<(), SearchError> {
        if self.oversized {
            return Ok(());
        }
        if self.source.is_empty() {
            self.start = at;
        }
        if self.decomposed.len() == LIMIT {
            self.oversized = true;
            return Ok(());
        }
        self.source.try_reserve(1)?;
        self.source.push(ch);
        // Reserve before invoking the infallible Unicode callback. Insertion
        // is stable and moves at most LIMIT preceding marks, never a starter.
        self.decomposed
            .try_reserve((LIMIT - self.decomposed.len()).min(4))?;
        decompose_canonical(ch, |unit| {
            if self.decomposed.len() == LIMIT {
                self.oversized = true;
                return;
            }
            let class = canonical_combining_class(unit);
            let mut at = self.decomposed.len();
            if class != 0 {
                while at > 0 && canonical_combining_class(self.decomposed[at - 1]) > class {
                    at -= 1;
                }
            }
            self.decomposed.insert(at, unit);
        });
        Ok(())
    }

    fn clear(&mut self) {
        self.source.clear();
        self.decomposed.clear();
        self.oversized = false;
    }

    // The first scalar in the next decoder block can modify the final
    // starter of this one. Hold it until the next boundary or chapter end.
    pub fn feed(
        &mut self,
        base: usize,
        text: &str,
        last: bool,
        mut visit: impl FnMut(&Self, Range<usize>, &str) -> Result<bool, SearchError>,
    ) -> Result<usize, SearchError> {
        for (i, ch) in text.char_indices() {
            if !self.source.is_empty() && (ch.is_ascii() || !is_combining_mark(ch)) {
                let stop = visit(self, self.start..base + i, &text[i..])?;
                self.clear();
                if stop {
                    return Ok(i);
                }
            }
            if let Some(ch) = collapse(ch, &mut self.space) {
                self.push(base + i, ch)?;
            }
        }
        if last {
            if !self.source.is_empty() {
                visit(self, self.start..base + text.len(), "")?;
                self.clear();
            }
            self.space = false;
        }
        Ok(text.len())
    }
}

pub(super) fn pattern(query: &str) -> Result<Vec<char>, SearchError> {
    let mut pattern = Vec::new();
    Segment::default().feed(0, query, true, |segment, _, _| {
        if segment.oversized {
            return Err(SearchError::Limit);
        }
        for unit in segment.folded() {
            pattern.try_reserve(1)?;
            pattern.push(unit);
        }
        Ok(false)
    })?;
    Ok(pattern)
}
