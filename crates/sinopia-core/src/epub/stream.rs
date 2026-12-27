//! Sliding normalized text for a single spine item. Offsets exposed to the
//! paginator are absolute within the item even as the prefix is discarded.
use super::{
    EpubError, Publication, Result, Section,
    archive::PayloadRead,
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
}

pub(crate) struct Window {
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
            }),
            base: 0,
            more_cached: false,
            decoder: Some(Box::new(Decoder {
                input,
                block: vec![0; BLOCK].into_boxed_slice(),
                xml: Fragments::default(),
                flow: Flow::default(),
            })),
        }
    }

    pub(super) fn cached(section: Rc<Section>) -> Self {
        Self {
            section,
            base: 0,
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
            more_cached: !block.last,
        })
    }

    pub fn end(&self) -> usize {
        self.base + self.section.text().len()
    }
    pub fn done(&self) -> bool {
        self.decoder.is_none() && !self.more_cached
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
            *self = book.window(index)?.ok_or(EpubError::Empty)?;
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
        self.fill(&book.read_at, false)?;
        blocks::store(book, &self.section, self.base, before, self.done());
        Ok(())
    }

    fn discard(&mut self, keep: usize) {
        let out = &mut Rc::get_mut(&mut self.section)
            .expect("live windows are private")
            .output;
        let n = out
            .text
            .ceil_char_boundary(keep.saturating_sub(self.base).min(out.text.len()));
        if n == 0 {
            return;
        }
        out.text.drain(..n);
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
        self.fill(&book.read_at, true)
    }

    // Stop at the first block that produces output, even for very long
    // paragraphs. Hidden subtrees and empty entries need no extra storage.
    fn fill(&mut self, read: &PayloadRead<'_>, single: bool) -> Result<()> {
        let Some(d) = self.decoder.as_mut() else {
            return Ok(());
        };
        let section = Rc::get_mut(&mut self.section).expect("live windows are private");
        let out = &mut section.output;
        let before = out.text.len();
        loop {
            let (n, done) = d.input.read_blocks(read, &mut d.block, single)?;
            d.xml
                .feed(&d.block[..n], done, |event| d.flow.event(out, event))?;
            if let Some(title) = d.flow.label()
                && section.title != title
            {
                section.title = title.into();
            }
            if done {
                d.flow.finish()?;
                if self.base > 0 || !out.text.is_empty() {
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
