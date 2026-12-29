//! A single speculative page owned by its chapter. Never move the visible
//! cursor, publish a page boundary or present pixels during an idle tick.
use super::{HISTORY, Metrics, Page, Pages, Publication, Result};
use crate::{
    Frame, ReadingPosition, TextReader,
    text::{Source, mono},
};

const MAX_BLOCKS: u8 = 8;
const MAX_PAGE_BYTES: usize = 8192;
const LINES_PER_SLICE: usize = 3;

#[derive(Default)]
pub(super) struct Cache {
    job: Option<Job>,
    // Available once, between a successful Next and the ordinary redraw.
    painted: Option<Frame>,
    skipped: bool,
}

struct Job {
    frame: Frame,
    ink: mono::Ink,
    page: Page,
    last: bool,
    line: usize,
    blocks: u8,
}

impl Job {
    fn ready(&self) -> bool {
        !self.page.lines.is_empty() && self.line == self.page.lines.len()
    }
}

impl Pages {
    // Same window and retention policy as a foreground Next. No cache writes
    // or synchronous search for the first visible block. If the foreground
    // overtakes us, it can continue decoding from this exact point.
    fn layout_step(
        &mut self,
        book: &Publication<'_>,
        metrics: &Metrics<'_>,
        job: &mut Job,
    ) -> Result<()> {
        let start = self.visible.range.end;
        let mut w = match self.window.take() {
            Some(w) if w.base <= Self::context(metrics, start) => w,
            _ => book.text_window(self.chapter)?,
        };
        if let Some(end) = Self::layout_ready(&w, metrics, start, Some(&mut job.page))? {
            if end - start > MAX_PAGE_BYTES {
                self.window = Some(w);
                return Err(crate::EpubError::Limit);
            }
            job.page
                .finish(&w, metrics, self.visible.number + 1, start..end)?;
            job.last = w.done() && end == w.end();
        } else {
            // Incomplete line runs are never paintable. Bound work on very
            // long hidden sections or a decoder far behind the current page.
            job.page.lines.clear();
            if job.blocks == MAX_BLOCKS {
                self.window = Some(w);
                return Err(crate::EpubError::Limit);
            }
            w.scan_step(book, start.saturating_sub(HISTORY))?;
            job.blocks += 1;
        }
        self.window = Some(w);
        Ok(())
    }

    pub(super) fn commit_prepared(
        &mut self,
        book: &Publication<'_>,
        metrics: &Metrics<'_>,
    ) -> bool {
        self.ahead.skipped = false;
        self.ahead.painted = None;
        let Some(job) = self.ahead.job.take() else {
            return false;
        };
        if !job.ready()
            || job.page.number != self.visible.number + 1
            || job.page.range.start != self.visible.range.end
        {
            return false;
        }
        self.record(book, metrics, job.page.number, job.page.range.end, job.last);
        if let Some(w) = &self.window
            && self.title != w.section.title()
        {
            self.title = w.section.title().into();
        }
        self.visible = job.page;
        self.ahead.painted = Some(job.frame);
        true
    }
}

impl TextReader<'_> {
    pub(crate) fn discard_prerender(&mut self) {
        if let Source::Stream(_, pages) = &mut self.source {
            pages.ahead = Cache::default();
        }
    }

    pub(crate) fn next_ready(&self) -> bool {
        matches!(&self.source, Source::Stream(_, p) if p.ahead.job.as_ref().is_some_and(Job::ready))
    }

    pub(crate) fn use_prerender(&mut self, frame: &mut Frame) -> bool {
        if let Source::Stream(_, pages) = &mut self.source
            && let Some(painted) = pages.ahead.painted.take()
            && painted.format() == frame.format()
            && painted.width() == frame.width()
            && painted.height() == frame.height()
        {
            *frame = painted;
            return true;
        }
        false
    }

    pub(crate) fn prerender_next(
        &mut self,
        highlights: &[(ReadingPosition, u64)],
        allocate: impl FnOnce() -> Option<Frame>,
    ) -> bool {
        let Source::Stream(book, pages) = &mut self.source else {
            return false;
        };
        if pages.last() || pages.ahead.skipped || book.cache.is_some() {
            return false;
        }
        #[cfg(feature = "illustrations")]
        if book.illustrations {
            return false;
        }
        if pages.ahead.job.as_ref().is_some_and(Job::ready) {
            return false;
        }
        let mut job = match pages.ahead.job.take() {
            Some(job) => job,
            None => {
                let Some(mut frame) = allocate() else {
                    pages.ahead.skipped = true;
                    return false;
                };
                frame.clear();
                Job {
                    ink: mono::Ink::new(frame.format()),
                    frame,
                    page: Page::default(),
                    last: false,
                    line: 0,
                    blocks: 0,
                }
            }
        };
        if job.page.lines.is_empty() {
            if pages.layout_step(book, &self.metrics, &mut job).is_err() {
                pages.ahead.skipped = true;
                return false;
            }
            pages.ahead.job = Some(job);
            return true;
        }
        let pos = ReadingPosition {
            chapter: Some(pages.chapter as u32),
            byte_offset: job.page.range.start as u64,
        };
        let ranges = crate::selection::visible_at(pos, &job.page.text, highlights);
        let end = (job.line + LINES_PER_SLICE).min(job.page.lines.len());
        self.paint_lines(
            &mut job.frame,
            &ranges,
            &mut job.ink,
            job.line..end,
            Some(&job.page),
        );
        job.line = end;
        if job.ready() {
            job.ink = mono::Ink::default();
        }
        let more = !job.ready();
        let Source::Stream(_, pages) = &mut self.source else {
            unreachable!()
        };
        pages.ahead.job = Some(job);
        more
    }
}
