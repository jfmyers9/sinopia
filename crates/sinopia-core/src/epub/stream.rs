//! Sliding normalized text for a single spine item. Offsets exposed to the
//! paginator are absolute within the item even as the prefix is discarded.
use super::{
    EpubError, Publication, Result, Section,
    blocks::{self, Block},
    inflate::{BLOCK, EntryReader},
    xhtml::{Flow, Output},
    xml::Fragments,
};
use alloc::{boxed::Box, rc::Rc, vec};

struct Decoder {
    input: EntryReader,
    block: Box<[u8]>,
    xml: Fragments,
    flow: Flow,
    #[cfg(feature = "references")]
    link: bool,
}

pub(crate) struct Window {
    #[cfg(feature = "illustrations")]
    pub(crate) figures: Option<Box<super::Figures>>,
    pub section: Rc<Section>,
    pub base: usize,
    decoder: Option<Box<Decoder>>,
    more_cached: bool,
}

impl Window {
    pub(super) fn start(index: usize, title: &str, input: EntryReader) -> Self {
        Self {
            section: Rc::new(Section {
                index,
                title: title.into(),
                output: Output::default(),
                #[cfg(feature = "references")]
                links: Some(alloc::vec::Vec::new()),
            }),
            base: 0,
            #[cfg(feature = "illustrations")]
            figures: None,
            more_cached: false,
            decoder: Some(Box::new(Decoder {
                input,
                block: vec![0; BLOCK].into_boxed_slice(),
                xml: Fragments::default(),
                flow: Flow::default(),
                #[cfg(feature = "references")]
                link: false,
            })),
        }
    }

    pub(super) fn cached(section: Rc<Section>) -> Self {
        Self {
            section,
            base: 0,
            #[cfg(feature = "illustrations")]
            figures: None,
            more_cached: false,
            decoder: None,
        }
    }

    pub(super) fn seek(book: &Publication<'_>, index: usize, at: usize) -> Option<Self> {
        let block = Block::load(book, index, at)?;
        Some(Self {
            section: Rc::new(block.section),
            base: block.base,
            decoder: None,
            #[cfg(feature = "illustrations")]
            figures: None,
            more_cached: !block.last,
        })
    }

    pub fn end(&self) -> usize {
        self.base + self.section.text().len()
    }
    pub fn done(&self) -> bool {
        self.decoder.is_none() && !self.more_cached
    }

    /// Clip candidate anchors to this page during the normal layout pass.
    /// Cached text without hints can still resolve a deliberate tap.
    #[cfg(feature = "references")]
    pub fn links(
        &self,
        page: core::ops::Range<usize>,
    ) -> Option<alloc::vec::Vec<core::ops::Range<usize>>> {
        let links = self.section.links.as_ref()?;
        let mut visible = alloc::vec::Vec::new();
        for range in links {
            let start = range.start.max(page.start);
            let end = range.end.min(page.end);
            if start < end {
                visible.try_reserve(1).ok()?;
                visible.push(start - page.start..end - page.start);
            }
        }
        Some(visible)
    }

    pub fn spans(&self) -> &[super::xhtml::StyleSpan] {
        &self.section.output.spans
    }

    pub fn advance(&mut self, book: &Publication<'_>, keep: usize) -> Result<()> {
        if self.done() {
            return Ok(());
        }
        if self.more_cached {
            self.discard(keep);
            let end = self.end();
            let index = self.section.index;
            if let Some(block) = Block::load(book, index, end)
                && block.base == end
            {
                self.more_cached = !block.last;
                block.append(&mut self.section);
                return Ok(());
            }
            // Missing, evicted or incomplete next block. Restart the decoder
            // once, then keep it live for subsequent forward turns.
            *self = book.fresh_reader_window(index)?.ok_or(EpubError::Empty)?;
            while !self.done() && self.end() <= end {
                self.decode(book, keep)?;
            }
            return Ok(());
        }
        self.decode(book, keep)
    }

    fn decode(&mut self, book: &Publication<'_>, keep: usize) -> Result<()> {
        self.discard(keep);
        let before = self.section.text().len();
        self.fill(book, false)?;
        // A normalized block cannot reconstruct diagram geometry. Cache
        // text-only ranges, and restart from the source on the first gap.
        #[cfg(feature = "illustrations")]
        if book.illustrations && self.figures.as_ref().is_none_or(|f| !f.items.is_empty()) {
            return Ok(());
        }
        blocks::store(book, &self.section, self.base, before, self.done());
        Ok(())
    }

    fn discard(&mut self, keep: usize) {
        let section = Rc::get_mut(&mut self.section).expect("live windows are private");
        let out = &mut section.output;
        let n = out
            .text
            .ceil_char_boundary(keep.saturating_sub(self.base).min(out.text.len()));
        if n == 0 {
            return;
        }
        out.text.drain(..n);
        #[cfg(feature = "illustrations")]
        if let Some(figures) = &mut self.figures {
            figures.discard(self.base + n);
        }
        #[cfg(feature = "references")]
        if let Some(links) = &mut section.links {
            links.retain(|range| range.end > self.base + n);
        }
        out.spans.retain_mut(|span| {
            if span.range.end <= n {
                return false;
            }
            span.range.start = span.range.start.saturating_sub(n);
            span.range.end -= n;
            true
        });
        self.base += n;
    }

    /// For a fresh search_window only. Use the normal XML and flow state,
    /// dropping consumed output and yielding at hidden and empty blocks too.
    pub(crate) fn search_step(&mut self, book: &Publication<'_>) -> Result<()> {
        self.scan_step(book, self.end())
    }

    /// Retain the unmeasured portion of a private pagination scan. Unlike
    /// ordinary reader lookahead, a scan must yield even on hidden markup.
    pub(crate) fn scan_step(&mut self, book: &Publication<'_>, keep: usize) -> Result<()> {
        self.discard(keep);
        self.fill(book, true)
    }

    // Stop at the first block that produces output, even for very long
    // paragraphs. Hidden subtrees and empty entries need no extra storage.
    fn fill(&mut self, book: &Publication<'_>, single: bool) -> Result<()> {
        let Some(d) = self.decoder.as_mut() else {
            return Ok(());
        };
        let section = Rc::get_mut(&mut self.section).expect("live windows are private");
        let out = &mut section.output;
        let path = book
            .styles
            .paths
            .get(section.index)
            .map_or("", alloc::string::String::as_str);
        let before = out.text.len();
        loop {
            let (n, done) = d.input.read_blocks(&book.read_at, &mut d.block, single)?;
            d.xml.feed(&d.block[..n], done, |event| {
                #[cfg(feature = "references")]
                let start = self.base + out.text.len();
                #[cfg(feature = "references")]
                match &event {
                    super::xml::Event::Open(t) if t.name == "a" && d.flow.visible() => {
                        d.link = t.attr("hidden").is_none()
                            && t.attr("aria-hidden") != Some("true")
                            && t.attr("href").map(str::trim).is_some_and(|href| {
                                let path = href.split('#').next().unwrap_or("");
                                !href.is_empty()
                                    && href.len() <= 2048
                                    && !path.starts_with('/')
                                    && !path.contains([':', '?', '\\'])
                                    && !href.chars().any(char::is_control)
                            })
                    }
                    super::xml::Event::Close("a") if d.flow.visible() => d.link = false,
                    _ => {}
                }
                #[cfg(feature = "illustrations")]
                if let Some(figures) = &mut self.figures {
                    figures.event(book, section.index, start, &event, d.flow.visible());
                }
                d.flow.styled(out, event, &book.styles, path)?;
                // Whitespace before the following paragraph is delayed until
                // its first visible text. Put figures after that separator.
                #[cfg(feature = "illustrations")]
                if let Some(figures) = &mut self.figures
                    && figures.items.last().is_some_and(|f| f.at == start)
                    && out.text.len() > start - self.base
                {
                    let emitted = &out.text[start - self.base..];
                    let skip = emitted.len() - emitted.trim_start().len();
                    for item in figures.items.iter_mut().rev().take_while(|f| f.at == start) {
                        item.at += skip;
                    }
                }
                #[cfg(feature = "references")]
                if d.link
                    && let Some(links) = &mut section.links
                {
                    let end = self.base + out.text.len();
                    if end > start {
                        if let Some(last) = links.last_mut().filter(|l| l.end == start) {
                            last.end = end;
                        } else if links.len() < 512 && links.try_reserve(1).is_ok() {
                            let first = out.text[start - self.base..].trim_start();
                            if !first.is_empty() {
                                links.push(end - first.len()..end);
                            }
                        } else {
                            section.links = None;
                        }
                    }
                }
                Ok(())
            })?;
            if let Some(title) = d.flow.label()
                && section.title != title
            {
                section.title = title.into();
            }
            if done {
                d.flow.finish()?;
                // A graphic-only reader page has an anchor at byte zero.
                // Emit just its normal terminal newline in the layout window.
                // Search, exchange and legacy ID scans use text-only windows.
                #[cfg(feature = "illustrations")]
                let illustrated = self.figures.as_ref().is_some_and(|f| !f.items.is_empty());
                #[cfg(not(feature = "illustrations"))]
                let illustrated = false;
                if self.base > 0 || !out.text.is_empty() || illustrated {
                    out.text.push('\n');
                }
                self.decoder = None;
                break;
            }
            if single || out.text.len() > before {
                break;
            }
        }
        self.base
            .checked_add(out.text.len())
            .ok_or(EpubError::Limit)?;
        Ok(())
    }
}
