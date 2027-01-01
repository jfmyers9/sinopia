//! Chapter pagination over a sliding input window. The committed page owns
//! its text so indexing, seeking and failed reads cannot disturb the display.
mod prerender;
use super::{Line, Metrics, Start};
use crate::{
    CacheKey, EpubError, Publication,
    epub::{StyleSpan, Window, slice_spans},
};
use alloc::{collections::VecDeque, string::String, vec::Vec};
use core::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

type Result<T> = core::result::Result<T, EpubError>;
const HISTORY: usize = 8192;
const MAX_PAGE: usize = 32 * 1024;
const CHECKPOINTS: usize = 512;

// Keep every Nth page end, doubling N when full. The frontier stays exact
// so sequential pagination never has to remeasure a completed page.
#[derive(Default)]
struct Index {
    ends: Vec<usize>,
    // Exact recent starts avoid replay when restoring or stepping backwards.
    recent: VecDeque<usize>,
    shift: u32,
    count: usize,
    end: usize,
    complete: bool,
}

impl Index {
    fn append(&mut self, end: usize, done: bool) {
        if self.recent.len() == 32 {
            self.recent.pop_front();
        }
        self.recent.push_back(self.end);
        self.count += 1;
        self.end = end;
        self.complete = done;
        if self.ends.len() == CHECKPOINTS {
            for i in 0..CHECKPOINTS / 2 {
                self.ends[i] = self.ends[i * 2 + 1];
            }
            self.ends.truncate(CHECKPOINTS / 2);
            self.shift += 1;
        }
        if self.count.is_multiple_of(1 << self.shift) {
            self.ends.push(end);
        }
    }

    // Snapshot the bounded index occasionally, independently of the
    // position store. A resume only needs to extend the last few pages.
    fn save(&self, book: &Publication<'_>, chapter: usize, metrics: &Metrics<'_>, first: usize) {
        let Some(cache) = book.cache.as_deref() else {
            return;
        };
        if self.end > u32::MAX as usize {
            return;
        }
        let mut data = Vec::with_capacity(32 + 4 * (self.ends.len() + self.recent.len()));
        for n in [first, self.count, self.end, self.complete as usize]
            .iter()
            .chain(&self.ends)
            .chain(&self.recent)
        {
            data.extend_from_slice(&(*n as u32).to_le_bytes());
        }
        CacheKey::layout(book.cache_id(), chapter, metrics.index_key()).write(cache, data);
    }

    fn load(
        book: &Publication<'_>,
        chapter: usize,
        metrics: &Metrics<'_>,
        first: usize,
    ) -> Option<Self> {
        let data = CacheKey::layout(book.cache_id(), chapter, metrics.index_key())
            .read(book.cache.as_deref()?)?;
        let mut fields = data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&b| u32::from_le_bytes(b) as usize);
        if fields.next()? != first {
            return None;
        }
        let count = fields.next()?;
        let end = fields.next()?;
        let complete = match fields.next()? {
            0 => false,
            1 => true,
            _ => return None,
        };
        if count < 2 || end <= first || count > end {
            return None;
        }
        let mut shift = 0;
        while count.div_ceil(1 << shift) > CHECKPOINTS {
            shift += 1;
        }
        let len = count >> shift;
        if data.len() != 4 * (4 + len + count.min(32)) {
            return None;
        }
        let ends: Vec<_> = fields.by_ref().take(len).collect();
        let recent: VecDeque<_> = fields.collect();
        if !ends.is_sorted()
            || !recent.iter().is_sorted()
            || *ends.last()? > end
            || *recent.back()? >= end
        {
            return None;
        }
        Some(Self {
            ends,
            recent,
            shift,
            count,
            end,
            complete,
        })
    }

    fn checkpoint(&self, n: usize) -> (usize, usize) {
        (n << self.shift, if n == 0 { 0 } else { self.ends[n - 1] })
    }
}

#[derive(Default)]
pub(super) struct Page {
    pub number: usize,
    pub range: Range<usize>,
    pub text: String,
    pub lines: Vec<Line>,
    #[cfg(feature = "illustrations")]
    figures: Vec<crate::Figure>,
    pub spans: Vec<StyleSpan>,
    #[cfg(feature = "references")]
    pub links: Option<Vec<Range<usize>>>,
}

impl Page {
    fn finish(
        &mut self,
        w: &Window,
        metrics: &Metrics<'_>,
        number: usize,
        range: Range<usize>,
    ) -> Result<()> {
        let local = range.start - w.base..range.end - w.base;
        let text = &w.section.text()[local.clone()];
        self.text
            .try_reserve_exact(text.len())
            .map_err(|_| EpubError::Limit)?;
        self.text.push_str(text);
        self.spans = slice_spans(w.spans(), local)?;
        if metrics.justified {
            metrics.balance(&mut self.lines, 0, text, &self.spans);
        }
        #[cfg(feature = "references")]
        {
            self.links = w.links(range.clone());
        }
        self.number = number;
        self.range = range;
        Ok(())
    }
}

pub(super) struct Pages {
    pub chapter: usize,
    pub title: String,
    pub visible: Page,
    index: Index,
    window: Option<Window>,
    first_end: usize,
    // An optional idle scan must never evict the live decoder. Its results
    // go into the same bounded sparse index used by forward navigation.
    idle: Option<Window>,
    idle_failed: bool,
    ahead: prerender::Cache,
}

impl Pages {
    pub fn new(window: Window, book: &Publication<'_>, metrics: &Metrics<'_>) -> Result<Self> {
        let mut pages = Self {
            chapter: window.section.index,
            title: window.section.title().into(),
            window: Some(window),
            first_end: 0,
            idle: None,
            idle_failed: false,
            ahead: Default::default(),
            index: Index::default(),
            visible: Page::default(),
        };
        pages.relayout(book, metrics)?;
        Ok(pages)
    }

    pub(super) fn relayout(&mut self, book: &Publication<'_>, metrics: &Metrics<'_>) -> Result<()> {
        // At startup the first window is already live. Do not restart its decoder.
        self.idle = None;
        self.idle_failed = false;
        self.ahead = Default::default();
        self.index = Index::default();
        self.visible = Page::default();
        self.first_end = self.measure(book, metrics, 0, 0, true)?;
        if !self.last()
            && let Some(index) = Index::load(book, self.chapter, metrics, self.first_end)
        {
            self.index = index;
        }
        Ok(())
    }

    pub fn indexed_pages(&self) -> usize {
        self.index.count
    }

    pub fn total_pages(&self) -> Option<usize> {
        self.index.complete.then_some(self.index.count)
    }

    pub fn total_bytes(&self) -> Option<usize> {
        self.index.complete.then_some(self.index.end)
    }

    pub fn last(&self) -> bool {
        self.index.complete && self.visible.number + 1 == self.index.count
    }

    // Run the same line breaker as the contiguous reader. Hold back the last
    // grapheme, which may gain a combining mark, ZWJ suffix or LF. Refill if
    // layout touches that boundary (including consumed paragraph separators).
    pub(super) fn layout_ready(
        w: &Window,
        metrics: &Metrics<'_>,
        start: usize,
        mut page: Option<&mut Page>,
    ) -> Result<Option<usize>> {
        let offset = start - w.base;
        if let Some(text) = w.section.text().get(offset..) {
            let safe = if w.done() {
                text.len()
            } else {
                text.grapheme_indices(true)
                    .next_back()
                    .map_or(0, |(i, _)| i)
            };
            let mut end = 0;
            if let Some(dst) = &mut page {
                dst.lines.clear();
                #[cfg(feature = "illustrations")]
                dst.figures.clear();
            }
            #[cfg(feature = "illustrations")]
            let mut flow = DiagramLayout::new(w, start, metrics);
            let initial = Start::at(
                start == 0,
                super::breaks::paragraph(&w.section.text()[..offset], true),
            );
            for line in metrics.lines(&text[..safe], 0, true, offset, w.spans(), initial) {
                #[cfg(feature = "illustrations")]
                let Some(line) = flow.place(line, end == 0, &mut page)? else {
                    break;
                };
                end = line.end;
                if let Some(dst) = &mut page {
                    dst.lines.try_reserve(1).map_err(|_| EpubError::Limit)?;
                    dst.lines.push(line);
                }
            }
            // A figure may make the page fill before Metrics reaches its
            // usual bottom-of-page check. Keep the trailing paragraph
            // separator on this page, so the next anchor is source text.
            #[cfg(feature = "illustrations")]
            if flow.shift > 0 && end > 0 && text.as_bytes()[end - 1] == b'\n' {
                while end < safe
                    && text.as_bytes()[end] == b'\n'
                    && flow.remaining.first().is_none_or(|f| f.at > start + end)
                {
                    end += 1;
                }
                if let Some(last) = page.as_mut().and_then(|p| p.lines.last_mut()) {
                    last.end = end;
                }
            }
            if end > MAX_PAGE {
                return Err(EpubError::Limit);
            }
            // A word spanning a decode block must get the same dictionary
            // decision as in the eager reader, even on the last visible line.
            let lookahead = if metrics.options.hyphenate {
                crate::hyphenation::WORD + 4
            } else {
                1
            };
            if end > 0 && (w.done() || end + lookahead <= safe) {
                return Ok(Some(start + end));
            }
            if text.len() > MAX_PAGE + lookahead {
                return Err(EpubError::Limit);
            }
        }
        if w.done() {
            return Err(EpubError::Archive);
        }
        Ok(None)
    }

    fn layout(
        w: &mut Window,
        book: &Publication<'_>,
        metrics: &Metrics<'_>,
        start: usize,
        mut page: Option<&mut Page>,
    ) -> Result<usize> {
        loop {
            if let Some(end) = Self::layout_ready(w, metrics, start, page.as_deref_mut())? {
                return Ok(end);
            }
            w.advance(book, start.saturating_sub(HISTORY))?;
        }
    }

    // A cached window may begin exactly at a page boundary. Keep enough
    // preceding bytes for two LFs or a UTF-8 paragraph separator.
    fn context(metrics: &Metrics<'_>, start: usize) -> usize {
        let options = metrics.options;
        let needs_indent = match options.indent_mode {
            crate::IndentMode::Publisher => !options.ignore_publisher_spacing,
            crate::IndentMode::Auto => true,
            crate::IndentMode::Fixed => false,
        };
        if needs_indent || options.indent != 0 {
            start.saturating_sub(3)
        } else {
            start
        }
    }

    fn measure(
        &mut self,
        book: &Publication<'_>,
        metrics: &Metrics<'_>,
        page: usize,
        start: usize,
        show: bool,
    ) -> Result<usize> {
        // Only put a decoder back after a successful read. A failed attempt
        // is retryable via a fresh stream, with the visible page untouched.
        let context = Self::context(metrics, start);
        let mut w = match self.window.take() {
            Some(w) if w.base <= context && (start <= w.end() || book.cache.is_none()) => w,
            _ => book
                .reader_window(self.chapter, context)?
                .ok_or(EpubError::Empty)?,
        };
        let mut snapshot = Page::default();
        let end = Self::layout(&mut w, book, metrics, start, show.then_some(&mut snapshot))?;
        if show {
            snapshot.finish(&w, metrics, page, start..end)?;
            self.visible = snapshot;
        }
        self.record(book, metrics, page, end, w.done() && end == w.end());
        if self.title != w.section.title() {
            self.title = w.section.title().into();
        }
        self.window = Some(w);
        Ok(end)
    }

    fn record(
        &mut self,
        book: &Publication<'_>,
        metrics: &Metrics<'_>,
        page: usize,
        end: usize,
        last: bool,
    ) {
        if page == self.index.count {
            self.index.append(end, last);
            if self.index.complete {
                self.idle = None;
            }
            if page > 0 && (self.index.complete || self.index.count.is_multiple_of(16)) {
                self.index.save(book, self.chapter, metrics, self.first_end);
            }
        }
    }

    // At most one layout attempt and one 4 KiB decoder step. A normal
    // turn can overtake the scan between ticks. Skip already indexed
    // text, keeping only paragraph context, even on markup-only blocks.
    pub fn idle_step(&mut self, book: &Publication<'_>, metrics: &Metrics<'_>) -> Result<bool> {
        if self.index.complete || self.idle_failed {
            return Ok(false);
        }
        self.idle_failed = true;
        let start = self.index.end;
        let mut w = match self.idle.take() {
            Some(w) => w,
            None => {
                #[cfg(feature = "illustrations")]
                if book.illustrations {
                    // Illustrated windows can require synchronous setup.
                    return Ok(false);
                }
                book.search_window(self.chapter)?
            }
        };
        if w.end() >= start
            && let Some(end) = Self::layout_ready(&w, metrics, start, None)?
        {
            self.index.append(end, w.done() && end == w.end());
        } else {
            if w.done() {
                return Err(EpubError::Archive);
            }
            w.scan_step(book, start.saturating_sub(3))?;
        }
        if !self.index.complete {
            self.idle = Some(w);
        }
        self.idle_failed = false;
        Ok(!self.index.complete)
    }

    pub fn index_more(
        &mut self,
        book: &Publication<'_>,
        metrics: &Metrics<'_>,
        limit: usize,
    ) -> Result<Option<usize>> {
        for _ in 0..limit {
            if self.index.complete {
                break;
            }
            self.measure(book, metrics, self.index.count, self.index.end, false)?;
        }
        Ok(self.index.complete.then_some(self.index.count))
    }

    pub fn go(
        &mut self,
        book: &Publication<'_>,
        metrics: &Metrics<'_>,
        target: usize,
    ) -> Result<bool> {
        if target == self.visible.number || target >= self.index.count {
            return Ok(false);
        }
        let recent = self.index.count - self.index.recent.len();
        if target >= recent {
            self.measure(
                book,
                metrics,
                target,
                self.index.recent[target - recent],
                true,
            )?;
            return Ok(true);
        }
        let (mut page, mut start) = self.index.checkpoint(target >> self.index.shift);
        if (page..target).contains(&self.visible.number) {
            page = self.visible.number + 1;
            start = self.visible.range.end;
        }
        while page < target {
            start = self.measure(book, metrics, page, start, false)?;
            page += 1;
        }
        self.measure(book, metrics, page, start, true)?;
        Ok(true)
    }

    pub fn next(&mut self, book: &Publication<'_>, metrics: &Metrics<'_>) -> Result<()> {
        if self.commit_prepared(book, metrics) {
            return Ok(());
        }
        self.measure(
            book,
            metrics,
            self.visible.number + 1,
            self.visible.range.end,
            true,
        )?;
        Ok(())
    }

    pub fn valid(&self, book: &Publication<'_>, byte: usize) -> Result<bool> {
        if self.visible.range.contains(&byte) {
            return Ok(self
                .visible
                .text
                .is_char_boundary(byte - self.visible.range.start));
        }
        if let Some(w) = &self.window
            && (w.base..w.end()).contains(&byte)
        {
            return Ok(w.section.text().is_char_boundary(byte - w.base));
        }
        if self.index.complete && byte >= self.index.end {
            return Ok(false);
        }
        let mut w = book
            .reader_window(self.chapter, byte)?
            .ok_or(EpubError::Empty)?;
        while byte >= w.end() && !w.done() {
            w.advance(book, w.end())?;
        }
        Ok(byte < w.end() && w.section.text().is_char_boundary(byte - w.base))
    }

    pub fn page_at(
        &self,
        book: &Publication<'_>,
        metrics: &Metrics<'_>,
        byte: usize,
    ) -> Result<Option<usize>> {
        if byte >= self.index.end {
            return Ok(None);
        }
        if self.visible.range.contains(&byte) {
            return Ok(Some(self.visible.number + 1));
        }
        let recent = self.index.recent.partition_point(|&at| at <= byte);
        if recent > 0 {
            return Ok(Some(self.index.count - self.index.recent.len() + recent));
        }
        let n = self.index.ends.partition_point(|&end| end <= byte);
        let (mut page, mut start) = self.index.checkpoint(n);
        if self.index.shift == 0 || start == byte {
            return Ok(Some(page + 1));
        }
        // The byte falls between sparse checkpoints. Replay at most one
        // checkpoint interval of layout without moving the display cursor.
        let mut w = book
            .reader_window(self.chapter, Self::context(metrics, start))?
            .ok_or(EpubError::Empty)?;
        while start <= byte {
            start = Self::layout(&mut w, book, metrics, start, None)?;
            page += 1;
        }
        Ok(Some(page))
    }

    pub fn restore(
        &mut self,
        book: &Publication<'_>,
        metrics: &Metrics<'_>,
        byte: usize,
    ) -> Result<bool> {
        while self.index.end <= byte && !self.index.complete {
            self.index_more(book, metrics, 1)?;
        }
        if !self.valid(book, byte)? {
            return Ok(false);
        }
        let Some(page) = self.page_at(book, metrics, byte)? else {
            return Ok(false);
        };
        self.go(book, metrics, page - 1)?;
        Ok(true)
    }
}

#[cfg(feature = "illustrations")]
impl super::TextReader<'_> {
    /// Diagrams on the current page in reading order, independent of zoom.
    pub fn figures(&self) -> &[crate::Figure] {
        if let super::Source::Stream(_, p) = &self.source {
            &p.visible.figures
        } else {
            &[]
        }
    }
}

#[cfg(feature = "illustrations")]
struct DiagramLayout<'a> {
    metrics: &'a Metrics<'a>,
    remaining: &'a [crate::Figure],
    start: usize,
    shift: usize,
    full: bool,
    terminal: Option<usize>,
    count: usize,
}

#[cfg(feature = "illustrations")]
impl<'a> DiagramLayout<'a> {
    fn new(w: &'a Window, start: usize, metrics: &'a Metrics<'a>) -> Self {
        let items = w
            .figures
            .as_ref()
            .map_or(&[][..], |figures| figures.items.as_slice());
        let remaining = &items[items.partition_point(|f| f.at < start)..];
        Self {
            metrics,
            start,
            remaining,
            shift: 0,
            terminal: w.done().then(|| w.end().saturating_sub(1)),
            full: start == 0 && w.done() && w.section.text() == "\n",
            count: 0,
        }
    }

    // Reserve space before the line containing the insertion point. Break
    // before that line when it and its diagram would straddle a page. This
    // same calculation runs for indexing, restores and whole-book jumps.
    fn place(
        &mut self,
        mut line: Line,
        first: bool,
        page: &mut Option<&mut Page>,
    ) -> Result<Option<Line>> {
        let m = self.metrics;
        let n = self
            .remaining
            .partition_point(|f| f.at < self.start + line.end);
        line.top += self.shift;
        if n == 0 && self.shift == 0 {
            return Ok(Some(line));
        }
        use ab_glyph::ScaleFont;
        let h = m.typeface(line.heading).height();
        let ink = h as usize + usize::from(h > (h as usize) as f32);
        let space = m.height.saturating_sub(line.top);
        if space < ink {
            return Ok(None);
        }
        if n == 0 {
            return Ok(Some(line));
        }
        let gap = (m.gap + 4).min(m.height / 12);
        let desired = if self.full { m.height } else { m.height / 3 };
        // A publisher margin above the first line is still an empty page.
        if !first && (space < desired + gap + ink || self.count >= 4) {
            return Ok(None);
        }
        let h = if self.full {
            m.height
        } else {
            desired.min(space.saturating_sub(ink + gap))
        };
        // Four adjacent images share a strip. The chapter list remains
        // available for additional raster references at the same offset.
        let count = n.min(4 - self.count);
        let trailing = !self.full && Some(self.remaining[0].at) == self.terminal;
        if h > 0 && count > 0 {
            if let Some(dst) = page {
                dst.figures
                    .try_reserve(count)
                    .map_err(|_| EpubError::Limit)?;
                let width = m.width as usize / count;
                for (i, figure) in self.remaining[..count].iter().enumerate() {
                    let mut figure = figure.clone();
                    figure.bounds = (
                        m.left() + i * width,
                        m.top() + line.top + if trailing { ink + gap } else { 0 },
                        width.saturating_sub(2),
                        h,
                    );
                    dst.figures.push(figure);
                }
            }
            if !self.full && !trailing {
                self.shift += h + gap;
                line.top += h + gap;
            }
            self.count += count;
        }
        self.remaining = &self.remaining[n..];
        Ok(Some(line))
    }
}
