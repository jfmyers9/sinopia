//! On-demand reading. Only package metadata and owned ZIP descriptors live
//! here. The active reader owns its decoded section and page index.
use super::{
    Epub, EpubError, Files, ReadAt, Result,
    archive::{PayloadRead, Resource},
    resolve, xhtml,
    xml::{Event, walk},
};
use crate::{BookId, ProgressStore, ReadingPosition};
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

/// Expanded byte limits per XML entry. Compressed input may be up to 9/8
/// of this size. These are document limits, not a total heap budget.
#[derive(Clone, Copy)]
pub struct EpubLimits {
    pub chapter_bytes: usize,
    pub metadata_bytes: usize,
}

impl Default for EpubLimits {
    fn default() -> Self {
        Self {
            chapter_bytes: 8 << 20,
            metadata_bytes: 8 << 20,
        }
    }
}

pub struct SpineItem {
    pub title: String,
    resource: Resource,
    empty: Cell<bool>,
}

/// One decoded spine item. Its bytes and heading ranges are chapter-local.
/// A future streaming decoder can supply windows here without exposing ZIP
/// offsets or compression state to the reader hosts.
pub struct Section {
    pub(crate) index: usize,
    pub(crate) title: String,
    pub(crate) text: String,
    pub(crate) headings: Vec<Range<usize>>,
}

impl Section {
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn text(&self) -> &str {
        &self.text
    }
}

pub struct Publication<'a> {
    title: String,
    author: String,
    spine: Vec<SpineItem>,
    id: BookId,
    read_at: Box<PayloadRead<'a>>,
    limits: EpubLimits,
    // Reflow can reuse the active section without pinning any decoded text.
    recent: RefCell<Weak<Section>>,
}

// tinyzip takes its source by value. Borrow it while collecting metadata,
// then retain the source itself for subsequent positioned payload reads.
struct Borrowed<'a, R>(&'a R);
impl<R: ReadAt> ReadAt for Borrowed<'_, R> {
    type Error = R::Error;
    fn size(&self) -> core::result::Result<u64, R::Error> {
        self.0.size()
    }
    fn read_exact_at(&self, at: u64, buf: &mut [u8]) -> core::result::Result<(), R::Error> {
        self.0.read_exact_at(at, buf)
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
        let mut files = Files::new(None, &archive)?;
        files.max_entry = limits.metadata_bytes;
        let (package, paths) = Epub::metadata(&mut files)?;
        if paths.is_empty() {
            return Err(EpubError::Empty);
        }
        // Navigation is optional. Never open a linear document for a label.
        let labels = package
            .nav
            .as_ref()
            .filter(|p| !paths.contains(p))
            .and_then(|p| navigation(p, &files.read(p).ok()?).ok())
            .unwrap_or_default();
        let mut spine = Vec::with_capacity(paths.len());
        let mut id = BookId::publication(b"spine-v2", &package.title, &package.author, paths.len());
        for (i, path) in paths.iter().enumerate() {
            let resource = files.resource(path)?;
            id.feed(&resource.expanded.to_le_bytes());
            id.feed(&resource.crc.to_le_bytes());
            let title = labels
                .get(path)
                .cloned()
                .unwrap_or_else(|| format!("Chapter {}", i + 1));
            spine.push(SpineItem {
                title,
                resource,
                empty: Cell::new(false),
            });
        }
        drop(files);
        Ok(Self {
            title: package.title,
            author: package.author,
            spine,
            id,
            read_at: Box::new(move |at, buf| {
                source
                    .read_exact_at(at, buf)
                    .map_err(|e| EpubError::Storage(e.to_string()))
            }),
            limits,
            recent: RefCell::default(),
        })
    }

    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn author(&self) -> &str {
        &self.author
    }
    pub fn spine(&self) -> &[SpineItem] {
        &self.spine
    }
    pub fn book_id(&self) -> BookId {
        self.id
    }

    /// Load one item. Empty documents keep their indices but have no page.
    pub fn open_chapter(&self, index: usize) -> Result<Option<Rc<Section>>> {
        let item = self.spine.get(index).ok_or(EpubError::Chapter)?;
        if item.empty.get() {
            return Ok(None);
        }
        if let Some(active) = self.recent.borrow().upgrade().filter(|s| s.index == index) {
            return Ok(Some(active));
        }
        let mut text = String::new();
        let mut headings = Vec::new();
        let xml = item
            .resource
            .read(&self.read_at, self.limits.chapter_bytes)?;
        let label = xhtml::append(&xml, &mut text, &mut headings)?;
        drop(xml);
        if text.is_empty() {
            item.empty.set(true);
            return Ok(None);
        }
        text.push('\n');
        let section = Rc::new(Section {
            index,
            title: label.unwrap_or_else(|| item.title.clone()),
            text,
            headings,
        });
        self.recent.replace(Rc::downgrade(&section));
        Ok(Some(section))
    }

    pub(crate) fn possible(&self, range: Range<usize>) -> bool {
        self.spine[range].iter().any(|s| !s.empty.get())
    }

    pub(crate) fn first_readable(
        &self,
        indices: impl Iterator<Item = usize>,
    ) -> Result<Option<Rc<Section>>> {
        for index in indices {
            if let Some(section) = self.open_chapter(index)? {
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
            if let Some(section) = self.open_chapter(index)? {
                offsets.push(offset);
                indices.push(index);
                offset += section.text.len() as u64;
            }
        }
        let mut id = BookId::publication(b"epub", &self.title, &self.author, offsets.len());
        for start in offsets {
            id.feed(&start.to_le_bytes());
        }
        for &i in &indices {
            id.feed(
                self.open_chapter(i)?
                    .ok_or(EpubError::Empty)?
                    .text
                    .as_bytes(),
            );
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

// Use the first navigation label pointing into each spine item.
fn navigation(path: &str, xml: &str) -> Result<BTreeMap<String, String>> {
    let mut labels = BTreeMap::new();
    let mut href = None;
    let mut label = String::new();
    walk(xml, |event| {
        match event {
            Event::Open(tag) if tag.name == "a" => {
                href = tag.attr("href").and_then(|s| resolve(path, s).ok());
                label.clear();
            }
            Event::Text(s) if href.is_some() && label.len() < 640 => {
                label.extend(s.chars().take(160))
            }
            Event::Close("a") => {
                if let Some(key) = href.take()
                    && !label.trim().is_empty()
                {
                    if labels.len() >= 4096 {
                        return Err(EpubError::Limit);
                    }
                    labels
                        .entry(key)
                        .or_insert_with(|| label.trim().chars().take(160).collect());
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
    const SAMPLE: &[u8] = include_bytes!("../../../../examples/the-tide-clock.epub");
    const FONT: &[u8] = include_bytes!("../../../../assets/fonts/LiberationSerif-Regular.ttf");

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
        let frame = Frame::new(480, 800, 384000).unwrap();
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
