//! On-demand reading. Only package metadata and owned ZIP descriptors live
//! here. Each active reader owns a sliding window and a sparse page index.
use super::{
    Epub, EpubError, EpubLimits, Files, ReadAt, Result,
    archive::{Borrowed, PayloadRead, Resource},
    inflate::EntryReader,
    limits::Budget,
    resolve,
    stream::Window,
    xhtml::Output,
    xml::Event,
};
use crate::{BookId, ProgressStore, ReaderCache, ReadingPosition};
use alloc::{
    boxed::Box,
    collections::BTreeMap,
    format,
    rc::{Rc, Weak},
    string::{String, ToString},
    vec::Vec,
};
use core::{
    cell::{Cell, RefCell},
    fmt,
    ops::Range,
};

#[cfg(feature = "references")]
mod contents;
#[cfg(feature = "illustrations")]
pub(crate) mod figures;
#[cfg(feature = "references")]
mod references;
#[cfg(feature = "references")]
pub use contents::ContentsEntry;
#[cfg(feature = "references")]
pub use references::{Reference, ReferenceKind, ReferencePreview};

pub struct SpineItem {
    pub title: String,
    part: Option<core::num::NonZeroU16>,
    resource: Resource,
    empty: Cell<bool>,
}

impl SpineItem {
    /// Uncompressed bytes of this spine item, for budgeting whole-book scans.
    pub fn expanded(&self) -> u64 {
        self.resource.expanded
    }
}

/// One decoded spine item. Its bytes and heading ranges are chapter-local.
/// Explicitly collecting a section is optional. TextReader uses a window.
pub struct Section {
    pub(crate) index: usize,
    pub(crate) title: String,
    pub(super) output: Output,
    // Only a hit-test hint. Cached text blocks predate these ranges.
    #[cfg(feature = "references")]
    pub(super) links: Option<Vec<Range<usize>>>,
}

impl Section {
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn text(&self) -> &str {
        &self.output.text
    }
}

pub struct Publication<'a> {
    #[cfg(feature = "illustrations")]
    pub(crate) illustrations: bool,
    title: String,
    author: String,
    pub(crate) language: crate::hyphenation::Language,
    cover: super::cover::Art<super::cover::Cover>,
    spine: Vec<SpineItem>,
    parts: Vec<String>,
    id: BookId,
    cache_id: BookId,
    pub(super) styles: super::xhtml::sheets::Catalogue,
    #[cfg(feature = "references")]
    source_size: u64,
    pub(super) read_at: Box<PayloadRead<'a>>,
    limits: EpubLimits,
    pub(crate) cache: Option<Box<dyn ReaderCache + 'a>>,
    // Only complete, single-window chapters can be reused across reflow.
    recent: RefCell<Weak<Section>>,
}

// Reopen the directory lazily for optional reference lookups without
// retaining a second archive index or reopening a path on the host.
#[cfg(feature = "references")]
impl ReadAt for Publication<'_> {
    type Error = EpubError;

    fn size(&self) -> Result<u64> {
        Ok(self.source_size)
    }

    fn read_exact_at(&self, at: u64, buf: &mut [u8]) -> Result<()> {
        (self.read_at)(at, buf)
    }
}

impl<'a> Publication<'a> {
    pub fn open<R: ReadAt<Error: fmt::Display> + 'a>(source: R) -> Result<Self> {
        Self::with_limits(source, EpubLimits::default())
    }

    pub fn with_limits<R: ReadAt<Error: fmt::Display> + 'a>(
        source: R,
        limits: EpubLimits,
    ) -> Result<Self> {
        let archive = tinyzip::Archive::open(Borrowed(&source))?;
        let mut files = Files::new(&source, &archive, limits)?;
        let (package, paths) = Epub::metadata(&mut files)?;
        if paths.is_empty() {
            return Err(EpubError::Empty);
        }
        // Navigation is optional. Never open a linear document for a label.
        let labels = package
            .nav
            .as_ref()
            .filter(|p| !paths.contains(p))
            .and_then(|p| navigation(p, &mut files, &paths).ok())
            .unwrap_or_default();
        let mut spine = Vec::new();
        spine
            .try_reserve_exact(paths.len())
            .map_err(|_| EpubError::Limit)?;
        let mut id = BookId::publication(b"spine-v2", &package.title, &package.author, paths.len());
        for (i, path) in paths.iter().enumerate() {
            let resource = files.resource(path)?;
            id.feed(&resource.expanded.to_le_bytes());
            id.feed(&resource.crc.to_le_bytes());
            let title = labels
                .entries
                .get(path.as_str())
                .map(|entry| entry.title.clone())
                .unwrap_or_else(|| format!("Chapter {}", i + 1));
            spine.push(SpineItem {
                title,
                part: labels
                    .entries
                    .get(path.as_str())
                    .and_then(|entry| entry.part),
                resource,
                empty: Cell::new(false),
            });
        }
        // Resolve the ZIP descriptor while the directory is live. A bad
        // local header disables art without affecting the reading spine.
        let cover = package.cover.and_then(|paths| paths.locate(&files));
        let mut styles =
            super::xhtml::sheets::Catalogue::load(&mut files, package.styles, &paths, 0);
        let parts = labels.parts;
        styles.bind(paths);
        drop(files);
        Ok(Self {
            title: package.title,
            author: package.author,
            language: package.language,
            cover,
            spine,
            parts,
            id,
            cache_id: styles.cache_id(id),
            styles,
            #[cfg(feature = "references")]
            source_size: source
                .size()
                .map_err(|e| EpubError::Storage(e.to_string()))?,
            read_at: Box::new(move |at, buf| {
                source
                    .read_exact_at(at, buf)
                    .map_err(|e| EpubError::Storage(e.to_string()))
            }),
            limits,
            cache: None,
            #[cfg(feature = "illustrations")]
            illustrations: false,
            recent: RefCell::default(),
        })
    }

    /// Enable page-local diagrams in the streamed reader. Text-only
    /// APIs and transfer positions retain the original normalization.
    #[cfg(feature = "illustrations")]
    pub fn with_illustrations(mut self) -> Self {
        if !self.illustrations {
            self.cache_id.feed(b"illustrated-layout-v2");
            self.illustrations = true;
        }
        self
    }
    #[cfg(feature = "illustrations")]
    pub(crate) fn illustrated_window(&self, chapter: usize) -> Result<Window> {
        let mut window = self.search_window(chapter)?;
        Rc::get_mut(&mut window.section)
            .expect("fresh decoder")
            .title
            .clone_from(&self.spine[chapter].title);
        window.figures = Some(Box::default());
        Ok(window)
    }

    /// Attach a local, disposable cache shared by layouts of this book.
    /// Opening without a cache keeps the original streaming behavior.
    pub fn with_cache(mut self, cache: impl ReaderCache + 'a) -> Self {
        self.cache = Some(Box::new(cache));
        self
    }

    /// Apply the same admission limits when a host reopens a file for
    /// optional, cancellable indexing.
    #[cfg(feature = "references")]
    pub fn reference_limits(&self) -> EpubLimits {
        self.limits
    }

    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn author(&self) -> &str {
        &self.author
    }
    pub(crate) fn part(&self, index: usize) -> Option<(usize, &str)> {
        let part = usize::from(self.spine.get(index)?.part?.get()) - 1;
        Some((part, self.parts.get(part)?.as_str()))
    }
    pub(crate) fn cover_jpeg(&self, max_bytes: usize) -> super::cover::Art<Vec<u8>> {
        self.cover
            .as_ref()
            .map_err(|&code| code)?
            .read(&self.read_at, max_bytes, false)
    }

    /// Read the declared JPEG or PNG cover on demand. The caller limits
    /// encoded bytes and must separately bound decoded pixels and scratch.
    pub fn cover_image(&self, max_bytes: usize) -> core::result::Result<Vec<u8>, &'static str> {
        self.cover
            .as_ref()
            .map_err(|&code| code)?
            .read(&self.read_at, max_bytes, true)
    }

    /// ZIP size and CRC of the declared encoded cover, without reading it.
    /// Use for disposable cache lookup. `cover_image` validates the payload.
    pub fn cover_image_key(&self) -> Option<(u64, u32)> {
        self.cover.as_ref().ok()?.image_key()
    }

    pub fn spine(&self) -> &[SpineItem] {
        &self.spine
    }
    pub(crate) fn cache_id(&self) -> BookId {
        self.cache_id
    }
    pub fn book_id(&self) -> BookId {
        self.id
    }

    /// Explicitly collect an entire item for callers that need contiguous
    /// text. The interactive reader and progress migration use windows.
    pub fn open_chapter(&self, index: usize) -> Result<Option<Rc<Section>>> {
        let item = self.spine.get(index).ok_or(EpubError::Chapter)?;
        if item.resource.expanded > self.limits.collected_chapter_bytes as u64 {
            return Err(EpubError::Limit);
        }
        let Some(mut window) = self.window(index)? else {
            return Ok(None);
        };
        while !window.done() {
            window.advance(self, 0)?;
        }
        Ok(Some(window.section))
    }

    // Searching must yield even when the first block has no visible text.
    // Do not touch the reader's recent section, empty flags or block cache.
    pub(crate) fn search_window(&self, index: usize) -> Result<Window> {
        let item = self.spine.get(index).ok_or(EpubError::Chapter)?;
        let input = EntryReader::new(&item.resource, self.limits.chapter_bytes)?;
        Ok(Window::start(index, "", input))
    }

    // Open a text stream without reading the first block. Idle pagination
    // must yield even if the chapter starts with a large hidden subtree.
    pub(crate) fn text_window(&self, index: usize) -> Result<Window> {
        let item = self.spine.get(index).ok_or(EpubError::Chapter)?;
        let input = EntryReader::new(&item.resource, self.limits.chapter_bytes)?;
        Ok(Window::start(index, &item.title, input))
    }

    pub(crate) fn window(&self, index: usize) -> Result<Option<Window>> {
        let item = self.spine.get(index).ok_or(EpubError::Chapter)?;
        if item.empty.get() {
            return Ok(None);
        }
        if let Some(active) = self.recent.borrow().upgrade().filter(|s| s.index == index) {
            return Ok(Some(Window::cached(active)));
        }
        let mut window = self.text_window(index)?;
        window.advance(self, 0)?;
        if window.section.text().is_empty() {
            // A text-only scan may encounter an image-only chapter.
            #[cfg(feature = "illustrations")]
            if self.illustrations {
                return Ok(None);
            }
            item.empty.set(true);
            return Ok(None);
        }
        if window.done() {
            self.recent.replace(Rc::downgrade(&window.section));
        }
        Ok(Some(window))
    }

    // Only the paginator seeks into cached ranges. Whole-section requests
    // and legacy key migration always verify the original archive.
    pub(crate) fn reader_window(&self, index: usize, at: usize) -> Result<Option<Window>> {
        let item = self.spine.get(index).ok_or(EpubError::Chapter)?;
        item.resource.sizes(self.limits.chapter_bytes)?;
        if let Some(window) = Window::seek(self, index, at) {
            return Ok(Some(window));
        }
        self.fresh_reader_window(index)
    }

    pub(super) fn fresh_reader_window(&self, index: usize) -> Result<Option<Window>> {
        #[cfg(feature = "illustrations")]
        if self.illustrations {
            let mut window = self.illustrated_window(index)?;
            window.advance(self, 0)?;
            self.spine[index].empty.set(window.end() == 0);
            return Ok((window.end() > 0).then_some(window));
        }
        self.window(index)
    }

    pub(crate) fn possible(&self, range: Range<usize>) -> bool {
        self.spine[range].iter().any(|s| !s.empty.get())
    }

    pub(crate) fn first_readable(
        &self,
        indices: impl Iterator<Item = usize>,
    ) -> Result<Option<Window>> {
        for index in indices {
            if let Some(section) = self.reader_window(index, 0)? {
                return Ok(Some(section));
            }
        }
        Ok(None)
    }

    /// The old key hashed the complete normalized book *after* its chapter
    /// starts. Reconstruct it in two passes, never retaining the book text.
    fn legacy_key(&self) -> Result<(BookId, Vec<usize>)> {
        // Older readers rejected publications with more than 32 MiB of
        // expanded input. Never exceed that work budget during migration.
        let mut budget = 32u64 << 20;
        for item in &self.spine {
            budget = budget
                .checked_sub(item.resource.expanded)
                .ok_or(EpubError::Limit)?;
        }
        let mut offsets = Vec::new();
        let mut indices = Vec::new();
        let mut offset = 0u64;
        for index in 0..self.spine.len() {
            if let Some(mut w) = self.window(index)? {
                offsets.push(offset);
                indices.push(index);
                while !w.done() {
                    w.advance(self, w.end())?;
                }
                offset += w.end() as u64;
            }
        }
        let mut id = BookId::publication(b"epub", &self.title, &self.author, offsets.len());
        for start in offsets {
            id.feed(&start.to_le_bytes());
        }
        for &i in &indices {
            let mut w = self.window(i)?.ok_or(EpubError::Empty)?;
            loop {
                id.feed(w.section.text().as_bytes());
                if w.done() {
                    break;
                }
                w.advance(self, w.end())?;
            }
        }
        Ok((id, indices))
    }

    /// Check the cheap directory-based key before considering migration.
    /// A failed legacy scan must not prevent opening a readable first chapter.
    pub fn saved_position<S: ProgressStore>(
        &self,
        store: &mut S,
    ) -> core::result::Result<Option<ReadingPosition>, S::Error> {
        if let Some(pos) = store.load(self.id)? {
            return Ok(Some(pos));
        }
        if !store.has_legacy_epub()? {
            return Ok(None);
        }
        let Ok((old, indices)) = self.legacy_key() else {
            return Ok(None);
        };
        let saved = store.load(old)?.and_then(|pos| {
            let index = *indices.get(pos.chapter? as usize)?;
            Some(ReadingPosition {
                chapter: Some(index as u32),
                ..pos
            })
        });
        // Also remember a miss so an unrelated legacy record cannot trigger
        // repeated scans of this publication.
        let start = ReadingPosition {
            chapter: Some(0),
            byte_offset: 0,
        };
        let _ = store.save(self.id, saved.unwrap_or(start));
        Ok(saved)
    }
}

#[derive(Default, Debug, PartialEq)]
struct Navigation<'a> {
    entries: BTreeMap<&'a str, Label>,
    parts: Vec<String>,
}
#[derive(Debug, PartialEq)]
struct Label {
    title: String,
    part: Option<core::num::NonZeroU16>,
}

// Keep the first label per spine item and its outermost named list group.
// A single streaming pass, two bounded scratch strings and at most one part
// per recognized spine entry. Deeper lists flatten under the outer part.
fn navigation<'a, R: ReadAt<Error: fmt::Display>>(
    path: &str,
    files: &mut Files<'_, R>,
    paths: &'a [String],
) -> Result<Navigation<'a>> {
    // Borrow only actual spine paths. Charge a label for its temporary
    // entry and every copy that will be retained in the final spine.
    let mut labels = Navigation::default();
    let mut copies = BTreeMap::new();
    for name in paths {
        *copies.entry(name.as_str()).or_insert(0usize) += 1;
    }
    let mut budget = Budget(files.limits.metadata_string_bytes);
    let mut href = None;
    let mut label = String::new();
    let mut heading = String::new();
    let mut depth = 0usize;
    let mut part = None;
    let mut parent = None;
    let mut capture = false;
    files.walk(path, |event| {
        match event {
            Event::Open(tag) if tag.name == "li" => {
                depth += 1;
                if depth == 1 {
                    heading.clear();
                    capture = true;
                    part = None;
                    parent = None;
                } else {
                    capture = false;
                }
            }
            Event::Close("li") => {
                depth -= 1;
                capture = false;
            }
            Event::Open(tag) if tag.name == "a" => {
                href = tag
                    .attr("href")
                    .and_then(|s| resolve(path, s).ok())
                    .and_then(|p| copies.get_key_value(p.as_str()))
                    .filter(|(key, _)| !labels.entries.contains_key(*key));
                label.clear();
            }
            Event::Text(s) => {
                if capture {
                    heading.extend(s.chars().take(160 - heading.chars().count()));
                }
                if href.is_some() {
                    label.extend(s.chars().take(160 - label.chars().count()));
                }
            }
            Event::Close("a") => {
                if let Some((&key, &count)) = href.take()
                    && !label.trim().is_empty()
                {
                    let text = label.trim();
                    budget.charge(count.saturating_mul(text.len()))?;
                    if depth == 1 {
                        parent = Some(key);
                    }
                    if depth > 1 && part.is_none() && !heading.trim().is_empty() {
                        let number =
                            u16::try_from(labels.parts.len() + 1).map_err(|_| EpubError::Limit)?;
                        part = core::num::NonZeroU16::new(number);
                        labels.parts.try_reserve(1).map_err(|_| EpubError::Limit)?;
                        labels.parts.push(budget.copy(heading.trim())?);
                        // A linked part opener is also a readable spine item.
                        if let Some(first) = parent.and_then(|path| labels.entries.get_mut(path)) {
                            first.part = part;
                        }
                    }
                    labels.entries.insert(
                        key,
                        Label {
                            title: budget.copy(text)?,
                            part: if depth > 1 { part } else { None },
                        },
                    );
                }
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(labels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Frame, Input, TextReader, TextStyle, View};
    use alloc::vec;
    const SAMPLE: &[u8] = include_bytes!("../../tests/fixtures/the-tide-clock.epub");
    const FONT: &[u8] = include_bytes!("../../tests/fixtures/LiberationSerif-Regular.ttf");

    struct Traced<'a>(&'a RefCell<Vec<(u64, usize)>>);
    impl ReadAt for Traced<'_> {
        type Error = &'static str;
        fn size(&self) -> core::result::Result<u64, Self::Error> {
            Ok(SAMPLE.len() as u64)
        }
        fn read_exact_at(&self, at: u64, out: &mut [u8]) -> core::result::Result<(), Self::Error> {
            self.0.borrow_mut().push((at, out.len()));
            SAMPLE.read_exact_at(at, out).map_err(|_| "short read")
        }
    }

    #[test]
    fn navigation_charges_repeated_titles_and_skips_unrelated_labels() {
        let archive = tinyzip::Archive::open(Borrowed(&SAMPLE)).unwrap();
        let paths = vec![String::from("OPS/text/part 1.xhtml"); 3];
        let nav = "OPS/package/nav.xhtml";
        let bytes = "The Harbour Bell".len() * (1 + paths.len());
        let limits = EpubLimits {
            metadata_string_bytes: bytes,
            ..EpubLimits::embedded()
        };
        let mut files = Files::new(&SAMPLE, &archive, limits).unwrap();
        let labels = navigation(nav, &mut files, &paths).unwrap();
        assert_eq!(labels.entries.len(), 1);
        assert_eq!(labels.entries[paths[0].as_str()].title, "The Harbour Bell");
        files.limits.metadata_string_bytes -= 1;
        assert_eq!(navigation(nav, &mut files, &paths), Err(EpubError::Limit));
    }

    #[test]
    fn direct_access_indexes_only_the_requested_item_and_evicts_it() {
        let trace = RefCell::new(Vec::new());
        let book = Rc::new(Publication::open(Traced(&trace)).unwrap());
        assert_eq!(book.spine().len(), 3);
        // The ZIP footer search may overlap payloads in a short archive.
        // No chapter is requested independently during metadata discovery.
        let archive = tinyzip::Archive::open(SAMPLE).unwrap();
        let range = |n| {
            let item = archive
                .find_file(format!("OPS/text/part {n}.xhtml"))
                .unwrap();
            (
                item.data_range().unwrap().data_range.start,
                item.compressed_size() as usize,
            )
        };
        for n in 1..=3 {
            assert!(!trace.borrow().contains(&range(n)));
        }
        trace.borrow_mut().clear();
        let frame = Frame::new(480, 550, 384000).unwrap();
        let mut reader =
            TextReader::from_publication(book.clone(), 1, FONT, &frame, TextStyle::new(24))
                .unwrap();
        let old = book.recent.borrow().clone();
        assert!(reader.index_more(100).is_some());
        assert!(reader.try_turn(Input::Next).unwrap());
        let saved = reader.position();
        assert_eq!(saved.chapter, Some(1));
        assert!(saved.byte_offset > 0);
        let mut other =
            TextReader::from_publication(book.clone(), 1, FONT, &frame, TextStyle::new(32))
                .unwrap();
        assert!(other.try_restore_position(saved).unwrap());
        assert!(other.page_range().contains(&(saved.byte_offset as usize)));
        drop(other);
        assert_eq!(*trace.borrow(), vec![range(2)]);
        assert!(reader.go_to_chapter(2).unwrap());
        assert!(old.upgrade().is_none());
        assert_eq!(*trace.borrow(), vec![range(2), range(3)]);
        assert!(reader.try_turn(Input::Previous).unwrap());
        assert_eq!(reader.position(), saved);
        assert_eq!(*trace.borrow(), vec![range(2), range(3), range(2)]);
    }

    #[test]
    fn bad_or_oversize_payload_keeps_the_previous_page() {
        let trace = RefCell::new(Vec::new());
        let limits = EpubLimits {
            chapter_bytes: 900,
            ..EpubLimits::default()
        };
        let book = Rc::new(Publication::with_limits(Traced(&trace), limits).unwrap());
        let frame = Frame::new(480, 800, 384000).unwrap();
        let mut reader =
            TextReader::from_publication(book, 0, FONT, &frame, TextStyle::new(24)).unwrap();
        let before = reader.position();
        trace.borrow_mut().clear();
        assert_eq!(reader.try_turn(Input::Next), Err(EpubError::Limit));
        assert!(trace.borrow().is_empty());
        assert_eq!(reader.position(), before);
        assert!(reader.go_to_chapter(2).unwrap());
        assert_eq!(reader.chapter_title(), Some("The Other Key"));
        assert_eq!(reader.try_turn(Input::Previous), Err(EpubError::Limit));
        assert_eq!(reader.chapter_index(), Some(2));
    }

    #[test]
    fn empty_items_keep_stable_indices_and_legacy_mapping() {
        // Replace the stored opening XHTML body with whitespace, keeping ZIP
        // offsets intact and updating the central directory CRC.
        let mut bytes = SAMPLE.to_vec();
        let archive = tinyzip::Archive::open(SAMPLE).unwrap();
        let range = archive
            .find_file("OPS/text/part 1.xhtml")
            .unwrap()
            .data_range()
            .unwrap()
            .data_range;
        let chapter = &mut bytes[range.start as usize..range.end as usize];
        let body = chapter.windows(6).position(|v| v == b"<body>").unwrap() + 6;
        let end = chapter.windows(7).position(|v| v == b"</body>").unwrap();
        chapter[body..end].fill(b' ');
        let crc = crc32fast::hash(chapter).to_le_bytes();
        let name = b"OPS/text/part 1.xhtml";
        let header = bytes.windows(name.len()).rposition(|v| v == name).unwrap() - 46;
        bytes[header + 16..header + 20].copy_from_slice(&crc);
        let eager = Epub::load(&bytes).unwrap();
        let book = Rc::new(Publication::open(&bytes[..]).unwrap());
        let (id, mapping) = book.legacy_key().unwrap();
        assert_eq!(id, BookId::for_source(eager.text(), Some(&eager)));
        assert_eq!(mapping, [1, 2]);
        let frame = Frame::new(480, 800, 384000).unwrap();
        let reader =
            TextReader::from_publication(book, 0, FONT, &frame, TextStyle::new(24)).unwrap();
        assert!(reader.is_first());
        assert_eq!(reader.position().chapter, Some(1));
    }
}

#[cfg(test)]
mod streaming_tests {
    use super::*;
    use crate::{
        Frame, Input, TextReader, TextStyle, View,
        epub::{Chapter, inflate::BLOCK, xhtml},
    };
    use alloc::vec;
    use core::fmt::Write;
    use tinyzip::Compression;
    const FONT: &[u8] = include_bytes!("../../tests/fixtures/LiberationSerif-Regular.ttf");

    // Exercise the actual entry cursor independently of ZIP directory I/O.
    fn publication<'a>(xml: &str, deflate: bool, reads: &'a Cell<usize>) -> Publication<'a> {
        let bytes = if deflate {
            miniz_oxide::deflate::compress_to_vec(xml.as_bytes(), 5)
        } else {
            xml.as_bytes().to_vec()
        };
        let resource = Resource {
            offset: 0,
            compressed: bytes.len() as u64,
            expanded: xml.len() as u64,
            crc: crc32fast::hash(xml.as_bytes()),
            compression: if deflate {
                Compression::Deflated
            } else {
                Compression::Stored
            },
        };
        Publication {
            title: String::new(),
            author: String::new(),
            language: Default::default(),
            cover: Err("absent"),
            spine: vec![SpineItem {
                title: "Chapter 1".into(),
                part: None,
                resource,
                empty: Cell::new(false),
            }],
            parts: Vec::new(),
            id: BookId::publication(b"test", "", "", 1),
            cache_id: BookId::publication(b"test", "", "", 1),
            styles: Default::default(),
            #[cfg(feature = "references")]
            source_size: bytes.len() as u64,
            read_at: Box::new(move |offset, out| {
                assert!(out.len() <= BLOCK);
                reads.set(reads.get() + out.len());
                let start = offset as usize;
                out.copy_from_slice(&bytes[start..start + out.len()]);
                Ok(())
            }),
            limits: EpubLimits::default(),
            cache: None,
            #[cfg(feature = "illustrations")]
            illustrations: false,
            recent: RefCell::default(),
        }
    }

    #[test]
    fn idle_paint_matches_styled_pages_and_highlights_through_the_last_page() {
        use crate::{
            PixelFormat,
            controls::{Change, Command, ReaderScreen},
        };
        let xml = format!("<body>{}</body>",
            "<blockquote>A <em>tide</em> moved in.</blockquote><p>Été, <strong>sun</strong> and water. The wind rose again.</p>".repeat(120));
        for deflate in [false, true] {
            let reads = Cell::new(0);
            let book = Rc::new(publication(&xml, deflate, &reads));
            let payload = book.spine[0].resource.compressed as usize;
            let blank = || Frame::with_format(320, 480, PixelFormat::Mono1, 19200).ok();
            let mut frame = blank().unwrap();
            let reader =
                TextReader::from_publication(book, 0, FONT, &frame, TextStyle::new(22)).unwrap();
            let mut screen = ReaderScreen::new(reader, FONT, 22);
            screen.set_justified(true);
            let start = screen.anchor();
            while screen.prerender_next(blank) {}
            assert!(screen.next_ready());
            screen.set_highlights(vec![(start, 2000)]);
            assert!(!screen.next_ready());
            while screen.prerender_next(blank) {}
            screen.set_justified(false);
            assert!(!screen.next_ready());
            screen.set_justified(true);
            let mut turns = 0;
            loop {
                let anchor = screen.anchor();
                for _ in 0..32 {
                    let before = reads.get();
                    let more = screen.prerender_next(blank);
                    assert!(reads.get() - before <= BLOCK);
                    assert_eq!(screen.anchor(), anchor);
                    if !more {
                        break;
                    }
                }
                if !screen.next_ready() {
                    assert!(screen.reader().is_last());
                    break;
                }
                assert_eq!(screen.handle(Command::Right, &frame), Ok(Change::Turned));
                assert!(screen.use_prerender(&mut frame));
                assert!(!screen.use_prerender(&mut frame));
                let mut painted = blank().unwrap();
                screen.render(&mut painted, FONT).unwrap();
                assert_eq!(painted.pixels(), frame.pixels());
                turns += 1;
            }
            assert!(turns > 10);
            assert_eq!(reads.get(), payload);
        }
    }

    #[test]
    fn collection_limit_does_not_restrict_streamed_reads() {
        let reads = Cell::new(0);
        let xml = format!("<body>{}</body>", "word ".repeat(16_000));
        let mut book = publication(&xml, true, &reads);
        book.limits = EpubLimits::embedded();
        assert!(matches!(book.open_chapter(0), Err(EpubError::Limit)));
        assert_eq!(reads.get(), 0);
        let frame = Frame::new(480, 800, 384000).unwrap();
        let mut reader =
            TextReader::from_publication(Rc::new(book), 0, FONT, &frame, TextStyle::new(24))
                .unwrap();
        assert!(reader.try_index_more(usize::MAX).unwrap().unwrap() > 1);
    }

    #[test]
    fn stored_and_deflated_windows_match_contiguous_pages_through_sparse_seeks() {
        let mut xml = String::from("<html><body><h1>Été</h1><p>");
        for i in 0..1800 {
            if i % 197 == 0 {
                xml.push_str("</p><h2>New section</h2><p>");
            }
            write!(xml, "Abc <em>{i}</em> 🦀&amp; e\u{301} ").unwrap();
        }
        xml.push_str("</p></body></html>");
        let mut eager = Epub::empty();
        xhtml::append(&xml, &mut eager.text, &mut eager.spans).unwrap();
        eager.text.push('\n');
        eager.chapters.push(Chapter {
            title: "Été".into(),
            start: 0,
        });
        let eager = Rc::new(eager);
        let mut frame = Frame::new(180, 110, 20000).unwrap();
        let style = TextStyle::new(18);
        let mut reference = TextReader::from_epub(eager.clone(), FONT, &frame, style).unwrap();
        let count = reference.index_more(usize::MAX).unwrap();
        assert!(count > 512);
        for deflate in [false, true] {
            let reads = Cell::new(0);
            let book = Rc::new(publication(&xml, deflate, &reads));
            let payload = book.spine[0].resource.compressed as usize;
            let mut reader =
                TextReader::from_publication(book.clone(), 0, FONT, &frame, style).unwrap();
            assert!(reads.get() < payload);
            assert_eq!(reader.chapter_title(), Some("Été"));
            for page in 1..=count {
                reference.go_to_page(page);
                assert_eq!(reader.page_range(), reference.page_range());
                assert_eq!(reader.page_text(), reference.page_text());
                assert_eq!(reader.try_turn(Input::Next).unwrap(), page < count);
            }
            assert_eq!(reads.get(), payload, "forward turns must not replay");
            assert_eq!(reader.try_index_more(0), Ok(Some(count)));
            for page in [count - 1, 2, 511, 512, 513, count - 8, 1] {
                reference.go_to_page(page);
                let byte = reference.page_range().end - 1;
                assert_eq!(reader.try_page_at(byte), Ok(Some(page)));
                assert!(reader.try_go_to_page(page).unwrap());
                assert_eq!(reader.page_text(), reference.page_text());
                reference.render(&mut frame);
                let pixels = frame.pixels().to_vec();
                reader.render(&mut frame);
                assert_eq!(frame.pixels(), pixels);
            }
            let mut reflow =
                TextReader::from_publication(book.clone(), 0, FONT, &frame, TextStyle::new(20))
                    .unwrap();
            reader.try_go_to_page(count - 8).unwrap();
            let saved = reader.position();
            assert!(reflow.try_restore_position(saved).unwrap());
            assert!(reflow.page_range().contains(&(saved.byte_offset as usize)));
            assert_eq!(
                book.legacy_key().unwrap().0,
                BookId::for_source(eager.text(), Some(&eager))
            );
        }
    }

    #[derive(Default, Clone)]
    struct TracedCache {
        records: Rc<RefCell<BTreeMap<crate::CacheKey, Vec<u8>>>>,
        loads: Rc<Cell<usize>>,
    }

    impl ReaderCache for TracedCache {
        fn load(&self, key: crate::CacheKey) -> Option<Vec<u8>> {
            self.loads.set(self.loads.get() + 1);
            self.records.borrow().get(&key).cloned()
        }
        fn store(&self, key: crate::CacheKey, data: &[u8]) {
            assert!(data.len() <= crate::MAX_CACHE_RECORD);
            self.records.borrow_mut().insert(key, data.to_vec());
        }
    }

    #[test]
    fn cache_seeks_without_source_reads_and_reflows_from_normalized_bytes() {
        let mut xml = String::from("<body><h1>Open water</h1>");
        for i in 0..1800 {
            if i % 73 == 0 {
                write!(xml, "<h2>⚓ Section {i}</h2>").unwrap();
            }
            write!(xml, "<p>Crème {i} &amp; water 🌊 𐀀 e\u{301}</p>").unwrap();
        }
        xml.push_str("</body>");
        let cache = TracedCache::default();
        let reads = Cell::new(0);
        let frame = Frame::new(182, 120, 30000).unwrap();
        let open = |size| {
            let book = publication(&xml, true, &reads).with_cache(cache.clone());
            TextReader::from_publication(Rc::new(book), 0, FONT, &frame, TextStyle::new(size))
                .unwrap()
        };
        let mut first = open(18);
        let count = first.try_index_more(usize::MAX).unwrap().unwrap();
        assert!(count > 1024);
        let target = count * 3 / 4;
        reads.set(0);
        assert!(first.try_go_to_page(target).unwrap());
        let saved = first.position();
        let text = first.page_text().to_string();
        assert!(first.try_turn(Input::Previous).unwrap());
        assert!(first.try_go_to_page(5).unwrap());
        assert_eq!(reads.get(), 0);
        drop(first);
        cache.loads.set(0);
        let mut warm = open(18);
        assert_eq!(warm.index_more(0), Some(count));
        assert!(warm.try_restore_position(saved).unwrap());
        assert_eq!(warm.page_number(), Some(target));
        assert_eq!(warm.page_text(), text);
        assert!(
            cache.loads.get() < 12,
            "seek must skip intervening text blocks"
        );
        assert_eq!(reads.get(), 0);
        let mut larger = open(21);
        assert_eq!(larger.index_more(0), None);
        let mut reference = TextReader::from_publication(
            Rc::new(publication(&xml, false, &reads)),
            0,
            FONT,
            &frame,
            TextStyle::new(21),
        )
        .unwrap();
        let mut expected = Vec::new();
        loop {
            expected.push(reference.page_range());
            if !reference.try_turn(Input::Next).unwrap() {
                break;
            }
        }
        reads.set(0);
        for (i, range) in expected.iter().enumerate() {
            assert_eq!(&larger.page_range(), range);
            assert_eq!(
                larger.try_turn(Input::Next).unwrap(),
                i + 1 < expected.len()
            );
        }
        assert_eq!(reads.get(), 0);
    }

    #[test]
    fn partial_cache_resumes_then_streams_past_the_frontier_and_recovers_from_bad_records() {
        let xml = format!("<body><p>{}</p></body>", "near and far 漢🌊 ".repeat(7000));
        let cache = TracedCache::default();
        let reads = Cell::new(0);
        let frame = Frame::new(480, 800, 384000).unwrap();
        let open = || {
            TextReader::from_publication(
                Rc::new(publication(&xml, false, &reads).with_cache(cache.clone())),
                0,
                FONT,
                &frame,
                TextStyle::new(24),
            )
            .unwrap()
        };
        let mut reader = open();
        for _ in 0..40 {
            assert!(reader.try_turn(Input::Next).unwrap());
        }
        let pos = reader.position();
        let page = reader.page_text().to_string();
        assert!(reads.get() < xml.len());
        drop(reader);
        reads.set(0);
        let mut second = open();
        assert!(second.try_restore_position(pos).unwrap());
        assert_eq!(second.page_text(), page);
        assert_eq!(reads.get(), 0);
        assert!(second.try_index_more(usize::MAX).unwrap().is_some());
        assert_eq!(reads.get(), xml.len(), "reconnect to the archive once");
        let key = crate::CacheKey::text(second.book_id(), 0, pos.byte_offset as usize / BLOCK);
        cache.records.borrow_mut().get_mut(&key).unwrap()[0] ^= 1;
        reads.set(0);
        let mut third = open();
        assert!(third.try_restore_position(pos).unwrap());
        assert_eq!(third.page_text(), page);
        assert!(reads.get() > 0);
        let mut limited = publication(&xml, false, &reads).with_cache(cache);
        limited.limits.chapter_bytes = 512;
        assert!(matches!(limited.reader_window(0, 0), Err(EpubError::Limit)));
    }

    #[test]
    fn long_unbroken_text_discards_consumed_bytes_and_caps_pathological_pages() {
        let reads = Cell::new(0);
        let xml = format!("<body>{}</body>", "a".repeat(BLOCK * 256));
        let book = publication(&xml, true, &reads);
        let mut window = book.window(0).unwrap().unwrap();
        while !window.done() {
            assert!(window.section.text().len() <= 3 * BLOCK);
            window
                .advance(&book, window.end().saturating_sub(2 * BLOCK))
                .unwrap();
        }
        assert_eq!(window.end(), BLOCK * 256 + 1);
        assert!(window.base > 250 * BLOCK);
        assert!(window.section.text().len() <= 3 * BLOCK + 1);

        let huge_cluster = format!("<body>x{}</body>", "\u{301}".repeat(20000));
        let book = Rc::new(publication(&huge_cluster, false, &reads));
        let frame = Frame::new(480, 800, 384000).unwrap();
        assert!(matches!(
            TextReader::from_publication(book, 0, FONT, &frame, TextStyle::new(24)),
            Err(EpubError::Limit)
        ));
    }

    #[test]
    fn late_crc_and_xml_errors_preserve_the_visible_page_and_anchor() {
        let reads = Cell::new(0);
        let frame = Frame::new(480, 800, 384000).unwrap();
        for (close, expected) in [("</body>", EpubError::Archive), ("</html>", EpubError::Xml)] {
            let xml = format!("<body>{}{close}", "🌊 sea and sky ".repeat(2000));
            let mut book = publication(&xml, true, &reads);
            if expected == EpubError::Archive {
                book.spine[0].resource.crc ^= 1;
            }
            let mut r =
                TextReader::from_publication(Rc::new(book), 0, FONT, &frame, TextStyle::new(24))
                    .unwrap();
            assert!(r.try_turn(Input::Next).unwrap());
            let text = r.page_text().to_string();
            let position = r.position();
            assert_eq!(r.try_index_more(usize::MAX), Err(expected));
            assert_eq!(r.position(), position);
            assert_eq!(r.page_text(), text);
            assert!(r.try_turn(Input::Previous).unwrap());
        }
    }

    #[test]
    fn formatted_blocks_survive_streaming_cache_reflow_and_mono_rendering() {
        use crate::{FontFamily, PixelFormat};
        let mut xml = String::from("<html><body><h1>Harbour Notes</h1>");
        xml.push_str(
            "<ol start='3'><li>First item<ul><li>Sub item</li></ul></li><li>Second</li></ol>",
        );
        xml.push_str("<hr/>");
        xml.push_str("<blockquote>");
        for i in 0..160 {
            if i % 4 == 0 {
                xml.push_str(
                    "<p style='text-align:right'>Tide <sup>2</sup> and H<sub>2</sub>O.</p>",
                );
            }
            write!(
                xml,
                "<p>Quoted <em>italic {i}</em> and <strong>bold {i}</strong> passage crossing cache blocks.</p>"
            )
            .unwrap();
        }
        xml.push_str("</blockquote><dl><dt>Tide</dt><dd>Rising sea.</dd></dl></body></html>");

        let mut eager = Epub::empty();
        xhtml::append(&xml, &mut eager.text, &mut eager.spans).unwrap();
        eager.text.push('\n');
        eager.chapters.push(Chapter {
            title: "Harbour Notes".into(),
            start: 0,
        });
        let eager = Rc::new(eager);

        let cache = TracedCache::default();
        let reads = Cell::new(0);
        let fonts = FontFamily::regular(FONT).with_synthetic_styles();
        let style = TextStyle::new(20);

        for format in [PixelFormat::Gray8, PixelFormat::Mono1] {
            let mut frame = Frame::with_format(240, 260, format, 240 * 260).unwrap();
            let mut reference =
                TextReader::from_epub_with_fonts(eager.clone(), fonts, &frame, style).unwrap();
            let count = reference.index_more(usize::MAX).unwrap();
            assert!(count > 12);

            let book = Rc::new(publication(&xml, true, &reads).with_cache(cache.clone()));
            let mut streamed =
                TextReader::from_publication_with_fonts(book, 0, fonts, &frame, style).unwrap();
            assert_eq!(streamed.try_index_more(usize::MAX).unwrap(), Some(count));

            // Sample early, mid-blockquote (across 4 KiB blocks), and tail pages.
            for page in [1, 2, count / 2, count - 1, count] {
                reference.go_to_page(page);
                streamed.try_go_to_page(page).unwrap();
                assert_eq!(streamed.page_range(), reference.page_range());
                assert_eq!(streamed.page_text(), reference.page_text());
                reference.render(&mut frame);
                let expected = frame.pixels().to_vec();
                streamed.render(&mut frame);
                assert_eq!(frame.pixels(), expected, "{format:?} page {page}");
            }

            // Warm cache reopen must render the mid-blockquote page with zero archive reads.
            streamed.try_go_to_page(count / 2).unwrap();
            let anchor = streamed.position();
            streamed.render(&mut frame);
            let mid_pixels = frame.pixels().to_vec();
            reads.set(0);
            let warm_book = Rc::new(publication(&xml, true, &reads).with_cache(cache.clone()));
            let mut warm =
                TextReader::from_publication_with_fonts(warm_book, 0, fonts, &frame, style)
                    .unwrap();
            assert!(warm.try_restore_position(anchor).unwrap());
            assert_eq!(reads.get(), 0);
            warm.render(&mut frame);
            assert_eq!(frame.pixels(), mid_pixels);

            // Reflowing to a larger font preserves the blockquote anchor and cache readability.
            assert!(
                warm.try_restyle_with_fonts(fonts, TextStyle::new(24))
                    .unwrap()
            );
            assert!(warm.page_range().contains(&(anchor.byte_offset as usize)));
        }

        // Corrupt block 1's span flags (with a re-computed valid CRC) so Block::load
        // itself rejects the bad span metadata and falls back to archive streaming.
        let key = crate::CacheKey::text(publication(&xml, true, &reads).book_id(), 0, 1);
        let mut bad = cache.records.borrow().get(&key).unwrap().clone();
        let payload_len = bad.len() - 16;
        // First span entry's flags byte sits at HEADER (6) + start (2) + end (2) = 10.
        bad[10] = 0xc0; // simultaneous superscript and subscript
        let crc = crc32fast::hash(&bad[..payload_len + 12]).to_le_bytes();
        bad[payload_len + 12..].copy_from_slice(&crc);
        cache.records.borrow_mut().insert(key, bad);

        reads.set(0);
        let frame = Frame::new(240, 260, 240 * 260).unwrap();
        let recovered_book = Rc::new(publication(&xml, true, &reads).with_cache(cache));
        let mut recovered =
            TextReader::from_publication_with_fonts(recovered_book, 0, fonts, &frame, style)
                .unwrap();
        let pos = ReadingPosition {
            chapter: Some(0),
            byte_offset: BLOCK as u64 + 100,
        };
        assert!(recovered.try_restore_position(pos).unwrap());
        assert!(reads.get() > 0);
    }
}
