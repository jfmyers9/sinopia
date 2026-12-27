//! Resumable substring search over the same normalized text as pagination.
//! The caller owns the scan and can cancel between any two steps by dropping it.
use super::{Source, TextReader, Window};
use crate::{EpubError, ReadingPosition};
use alloc::{collections::VecDeque, rc::Rc, string::String, vec::Vec};
use core::fmt;

#[cfg(feature = "unicode-find")]
mod canonical;

const CHUNK: usize = 4096;
const PREFIX: usize = 12;
const EXCERPT: usize = 64;
// A nonempty source span cannot start at usize::MAX. Use the offset
// itself to flag expansion continuations, keeping the 32-bit ring compact.
const CONTINUATION: usize = usize::MAX;

#[derive(Debug, Eq, PartialEq)]
pub enum SearchError {
    Empty,
    Limit,
    Changed,
    Epub(EpubError),
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("Enter a search term"),
            Self::Limit => f.write_str("Search exceeds reader limits"),
            Self::Changed => f.write_str("Book changed during search"),
            Self::Epub(error) => error.fmt(f),
        }
    }
}

impl core::error::Error for SearchError {}

impl From<EpubError> for SearchError {
    fn from(error: EpubError) -> Self {
        Self::Epub(error)
    }
}

impl From<alloc::collections::TryReserveError> for SearchError {
    fn from(_: alloc::collections::TryReserveError) -> Self {
        Self::Limit
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct SearchHit {
    pub start: ReadingPosition,
    /// Exclusive UTF-8 byte offset in the same chapter as start.
    pub end: u64,
    /// A short single-line excerpt in the book's original case.
    pub excerpt: String,
}

/// A scan retains one independent stream decoder, a query-sized rolling
/// buffer and at most the requested number of hits (64 scalars per excerpt).
/// Opt-in paged scans hold one additional match to resume at the boundary.
/// With `unicode-find`, both query and source undergo canonical decomposition
/// before case conversion. Only entire base-and-mark sequences can match.
/// One pending sequence retains up to 512 source and 512 decomposed scalars.
/// No pagination, visible window, reading position or cache is changed.
pub struct Search {
    source: Option<usize>,
    chapter: usize,
    offset: usize,
    window: Option<Window>,
    matcher: Matcher,
    finished: bool,
    chunk_end: usize,
}

impl Search {
    pub const MAX_QUERY_BYTES: usize = 256;
    pub const MAX_RESULTS: usize = 256;

    pub fn new(query: &str) -> Result<Self, SearchError> {
        Self::with_limit(query, Self::MAX_RESULTS)
    }

    pub fn with_limit(query: &str, limit: usize) -> Result<Self, SearchError> {
        if query.len() > Self::MAX_QUERY_BYTES || !(1..=Self::MAX_RESULTS).contains(&limit) {
            return Err(SearchError::Limit);
        }
        Ok(Self {
            source: None,
            chapter: 0,
            offset: 0,
            window: None,
            matcher: Matcher::new(query.trim(), limit)?,
            finished: false,
            chunk_end: 0,
        })
    }

    /// Request a resumable batch after skipping the first `skip` matches.
    /// This opt-in mode retains at most MAX_RESULTS hits and one lookahead
    /// while paused, together with the decoder for the unfinished block.
    /// Seeking backwards replays the stream without allocating skipped hits.
    pub fn paged(query: &str, skip: usize) -> Result<Self, SearchError> {
        let mut scan = Self::new(query)?;
        scan.matcher.paged = true;
        scan.matcher.skip = skip;
        Ok(scan)
    }

    /// Move a paged scan to the following batch after truncation. The
    /// lookahead becomes its first hit. Keep calling advance as usual.
    pub fn next_batch(&mut self) -> bool {
        let Some(first) = self.matcher.lookahead.take() else {
            return false;
        };
        self.matcher.hits.clear();
        self.matcher.hits.push(first);
        self.matcher.truncated = false;
        true
    }

    pub fn results(&self) -> &[SearchHit] {
        &self.matcher.hits
    }

    /// True only after finding a further hit beyond the caller's limit.
    pub fn truncated(&self) -> bool {
        self.matcher.truncated
    }

    /// Pass the same reader throughout. Returns true at EOF or truncation.
    /// One step visits at most one chapter, processing 4 KiB of plain or
    /// eager text or one 4 KiB ZIP input/output block plus bounded pending
    /// XML and its normalized output. A step can produce no visible text.
    /// On read error drop the scan. No wall-clock or storage latency bound.
    pub fn advance(&mut self, reader: &TextReader<'_>) -> Result<bool, SearchError> {
        if self.finished || self.truncated() {
            return Ok(true);
        }
        // Check the active allocation, not a content hash. Computing a new
        // plain-text BookId would scan the entire input before the first step.
        let source = match &reader.source {
            Source::Plain(text) => text.as_ptr() as usize,
            Source::Epub(book) => Rc::as_ptr(book) as usize,
            Source::Stream(book, _) => Rc::as_ptr(book) as usize,
        };
        if *self.source.get_or_insert(source) != source {
            return Err(SearchError::Changed);
        }
        let count = reader.chapter_count().max(1);
        let chapter = reader.chapter_index().map(|_| self.chapter as u32);
        let done = match &reader.source {
            Source::Stream(book, _) => {
                if self.window.is_none() {
                    self.window = Some(book.search_window(self.chapter)?);
                }
                let window = self.window.as_mut().ok_or(SearchError::Changed)?;
                // A paged match at a block boundary can pause before
                // consuming even the first byte of the lookahead block.
                if self.offset == self.chunk_end {
                    window.search_step(book)?;
                    self.offset = 0;
                }
                let text = window.section.text();
                self.chunk_end = text.len();
                self.offset += self.matcher.feed(
                    chapter,
                    window.base + self.offset,
                    &text[self.offset..],
                    window.done(),
                )?;
                let consumed = self.offset == text.len();
                consumed && window.done()
            }
            source => {
                let mut text = source.text();
                if let Source::Epub(book) = source {
                    let chapters = book.chapters();
                    let start = chapters
                        .get(self.chapter)
                        .ok_or(SearchError::Changed)?
                        .start;
                    let end = chapters
                        .get(self.chapter + 1)
                        .map_or(text.len(), |c| c.start);
                    text = &text[start..end];
                }
                if self.offset == self.chunk_end {
                    self.chunk_end = text.floor_char_boundary(self.offset.saturating_add(CHUNK));
                }
                let chunk = text
                    .get(self.offset..self.chunk_end)
                    .ok_or(SearchError::Changed)?;
                self.offset +=
                    self.matcher
                        .feed(chapter, self.offset, chunk, self.chunk_end == text.len())?;
                self.offset == text.len()
            }
        };
        if done {
            self.chapter += 1;
            self.offset = 0;
            self.chunk_end = 0;
            self.matcher.reset();
        }
        self.finished = self.chapter >= count;
        if done || (self.truncated() && !self.matcher.paged) {
            self.window = None;
        }
        Ok(self.finished || self.truncated())
    }
}

// A case mapping may yield multiple scalars. Preserve the original character
// once, and only accept matches on source character boundaries.
fn fold(ch: char) -> impl Iterator<Item = char> {
    ch.to_lowercase().flat_map(char::to_uppercase)
}

fn collapse(ch: char, space: &mut bool) -> Option<char> {
    let previous = *space;
    *space = ch.is_whitespace();
    if *space {
        (!previous).then_some(' ')
    } else {
        Some(ch)
    }
}

// Knuth-Morris-Pratt keeps matching linear even for long repeated prefixes.
// The ring remembers source offsets across blocks and arbitrary whitespace.
struct Matcher {
    pattern: Vec<char>,
    failure: Vec<usize>,
    matched: usize,
    #[cfg(not(feature = "unicode-find"))]
    space: bool,
    #[cfg(feature = "unicode-find")]
    segment: canonical::Segment,
    recent: VecDeque<(usize, Option<char>)>,
    hits: Vec<SearchHit>,
    limit: usize,
    truncated: bool,
    paged: bool,
    skip: usize,
    lookahead: Option<SearchHit>,
}

impl Matcher {
    fn new(query: &str, limit: usize) -> Result<Self, SearchError> {
        if query.is_empty() {
            return Err(SearchError::Empty);
        }
        #[cfg(feature = "unicode-find")]
        let pattern = canonical::pattern(query)?;
        #[cfg(not(feature = "unicode-find"))]
        let pattern = {
            let mut space = false;
            let mut pattern = Vec::new();
            for ch in query
                .chars()
                .filter_map(|c| collapse(c, &mut space))
                .flat_map(fold)
            {
                pattern.try_reserve(1)?;
                pattern.push(ch);
            }
            pattern
        };
        let mut recent = VecDeque::new();
        recent.try_reserve_exact(pattern.len() + PREFIX)?;
        let mut failure = Vec::new();
        failure.try_reserve_exact(pattern.len())?;
        failure.push(0);
        for i in 1..pattern.len() {
            let mut k = failure[i - 1];
            while k > 0 && pattern[k] != pattern[i] {
                k = failure[k - 1];
            }
            failure.push(k + usize::from(pattern[k] == pattern[i]));
        }
        Ok(Self {
            pattern,
            failure,
            matched: 0,
            #[cfg(not(feature = "unicode-find"))]
            space: false,
            #[cfg(feature = "unicode-find")]
            segment: canonical::Segment::default(),
            recent,
            hits: Vec::new(),
            limit,
            truncated: false,
            paged: false,
            skip: 0,
            lookahead: None,
        })
    }

    fn reset(&mut self) {
        self.matched = 0;
        #[cfg(not(feature = "unicode-find"))]
        {
            self.space = false;
        }
        self.recent.clear();
    }

    #[cfg(feature = "unicode-find")]
    fn feed(
        &mut self,
        chapter: Option<u32>,
        base: usize,
        text: &str,
        last: bool,
    ) -> Result<usize, SearchError> {
        // Borrow the reusable buffers separately while advancing KMP.
        let mut segment = core::mem::take(&mut self.segment);
        let result = segment.feed(base, text, last, |part, span, tail| {
            if part.oversized {
                self.reset();
                return Ok(false);
            }
            self.accept(
                chapter,
                span,
                tail,
                part.folded(),
                part.source.iter().copied(),
            )
        });
        self.segment = segment;
        result
    }

    #[cfg(not(feature = "unicode-find"))]
    fn feed(
        &mut self,
        chapter: Option<u32>,
        base: usize,
        text: &str,
        _last: bool,
    ) -> Result<usize, SearchError> {
        for (i, original) in text.char_indices() {
            let Some(ch) = collapse(original, &mut self.space) else {
                continue;
            };
            let end = i + original.len_utf8();
            if self.accept(
                chapter,
                base + i..base + end,
                &text[end..],
                fold(ch),
                core::iter::once(ch),
            )? {
                return Ok(end);
            }
        }
        Ok(text.len())
    }

    // Every spelling yields at least as many folded units as source
    // scalars. Store the original sequence in order, only once, and
    // require matches to start and end at a complete source boundary.
    fn accept(
        &mut self,
        chapter: Option<u32>,
        span: core::ops::Range<usize>,
        tail: &str,
        folded: impl Iterator<Item = char>,
        mut raw: impl Iterator<Item = char>,
    ) -> Result<bool, SearchError> {
        let mut folded = folded.enumerate().peekable();
        while let Some((index, unit)) = folded.next() {
            if self.recent.len() == self.pattern.len() + PREFIX {
                self.recent.pop_front();
            }
            let offset = if index == 0 { span.start } else { CONTINUATION };
            self.recent.push_back((offset, raw.next()));
            while self.matched > 0 && self.pattern[self.matched] != unit {
                self.matched = self.failure[self.matched - 1];
            }
            self.matched += usize::from(self.pattern[self.matched] == unit);
            if self.matched != self.pattern.len() {
                continue;
            }
            self.matched = self.failure[self.matched - 1];
            let (offset, _) = self.recent[self.recent.len() - self.pattern.len()];
            if offset == CONTINUATION || folded.peek().is_some() {
                continue;
            }
            if self.skip > 0 {
                self.skip -= 1;
                continue;
            }
            self.truncated = self.hits.len() == self.limit;
            if self.truncated && !self.paged {
                return Ok(true);
            }
            let hit = SearchHit {
                start: ReadingPosition {
                    chapter,
                    byte_offset: offset as u64,
                },
                end: span.end as u64,
                excerpt: self.excerpt(tail)?,
            };
            if self.truncated {
                self.lookahead = Some(hit);
                return Ok(true);
            }
            self.hits.try_reserve(1)?;
            self.hits.push(hit);
        }
        Ok(false)
    }

    fn excerpt(&self, tail: &str) -> Result<String, SearchError> {
        let mut excerpt = String::new();
        excerpt.try_reserve_exact(4 * EXCERPT)?;
        let mut space = false;
        let next = tail
            .chars()
            .take(EXCERPT)
            .filter_map(|c| collapse(c, &mut space));
        for c in self
            .recent
            .iter()
            .filter_map(|(_, c)| *c)
            .chain(next)
            .skip_while(|c| *c == ' ')
            .take(EXCERPT)
        {
            excerpt.push(c);
        }
        excerpt.truncate(excerpt.trim_end().len());
        Ok(excerpt)
    }
}
