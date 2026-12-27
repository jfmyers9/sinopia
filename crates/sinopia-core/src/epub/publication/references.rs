//! Optional chapter references. Stream the very same Flow used for reading,
//! discarding per-event output. No placeholders, chapter copies, page cache
//! changes or paragraph reflow. A scan completes at EOF to validate the CRC.
use super::{
    BookId, Borrowed, Budget, EntryReader, Epub, EpubError, Event, Files, Publication,
    ReadingPosition, Result, resolve,
};
use crate::epub::{
    cover::Media,
    inflate::BLOCK,
    media_type,
    xhtml::{Flow, Output},
    xml::{Fragments, Tag},
};
use alloc::{string::String, vec::Vec};
use percent_encoding::percent_decode_str;

mod preview;
pub use preview::ReferencePreview;

const MAX_ITEMS: usize = 512;
const MAX_BYTES: usize = 256 * 1024;
const MAX_URI: usize = 2048;
const MAX_LABEL: usize = 192;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReferenceKind {
    Link,
    Footnote,
    Image,
}

/// Half-open UTF-8 byte range in the normalized chapter. Images without
/// alternative text have a zero-width range at their insertion point.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reference {
    pub start: usize,
    pub end: usize,
    pub label: String,
    pub kind: ReferenceKind,
    origin: (BookId, usize),
    target: Target,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Target {
    Passage(usize, String),
    Supplement(String, String),
    Image(String, Media),
}

impl Publication<'_> {
    /// Compatibility API for callers requiring the complete list. For
    /// long chapters use reference_window or page_links instead.
    pub fn references(&self, chapter: usize) -> Result<Vec<Reference>> {
        let (_, total, items) = self.reference_window(chapter, 0, 0, MAX_ITEMS)?;
        if total > MAX_ITEMS {
            return Err(EpubError::Limit);
        }
        Ok(items)
    }

    /// Returns (first zero-based ordinal, chapter count, items in source order). Skip at least `skip` items, and any that end before
    /// `from_byte`. A zero-width image exactly at the anchor is included.
    /// Use from_byte = 0 for ordinal seeks, or skip = 0 at a page start.
    /// The scan retains at most `limit` (1..=512) items plus one active
    /// link and image. It reads one chapter to EOF to validate the CRC.
    /// A byte seek inside a link wrapping multiple images may replay once.
    pub fn reference_window(
        &self,
        chapter: usize,
        skip: usize,
        from_byte: usize,
        limit: usize,
    ) -> Result<(usize, usize, Vec<Reference>)> {
        self.collect_references(chapter, skip, from_byte..usize::MAX, limit, false)
    }

    /// The first `limit` text links overlapping a normalized page range.
    /// A one-byte range selects the link containing a particular character.
    pub fn page_links(
        &self,
        chapter: usize,
        range: core::ops::Range<usize>,
        limit: usize,
    ) -> Result<Vec<Reference>> {
        Ok(self.collect_references(chapter, 0, range, limit, true)?.2)
    }

    fn collect_references(
        &self,
        chapter: usize,
        skip: usize,
        range: core::ops::Range<usize>,
        limit: usize,
        links_only: bool,
    ) -> Result<(usize, usize, Vec<Reference>)> {
        if !(1..=MAX_ITEMS).contains(&limit) {
            return Err(EpubError::Limit);
        }
        let mut budget = Budget(MAX_BYTES.min(self.limits.metadata_string_bytes));
        let mut items = Vec::new();
        let mut first = None;
        let mut replay = false;
        let total = self.scan_references(chapter, |ordinal, item| {
            if ordinal < skip {
                return Ok(());
            }
            if links_only {
                if item.kind == ReferenceKind::Image
                    || item.start >= range.end
                    || item.end <= range.start
                    || item.start == item.end
                    || items.len() == limit
                {
                    return Ok(());
                }
            } else {
                if item.start >= range.start || item.end > range.start {
                    if first.is_some_and(|start| ordinal + 1 < start) {
                        replay = true;
                    }
                    first = Some(first.map_or(ordinal, |start: usize| start.min(ordinal)));
                }
                let Some(start) = first else {
                    return Ok(());
                };
                if ordinal < start || ordinal - start >= limit {
                    return Ok(());
                }
                // The enclosing link closes after its images. If it falls
                // before our window, accept it in place of the trailing row.
                if items.len() == limit {
                    let dropped: Reference = items.pop().unwrap();
                    budget.0 += dropped.bytes();
                }
            }
            budget.charge(item.bytes())?;
            items.try_reserve(1).map_err(|_| EpubError::Limit)?;
            let at = if links_only {
                items.len()
            } else {
                ordinal - first.unwrap()
            };
            items.insert(at.min(items.len()), item);
            Ok(())
        })?;
        let base = first.unwrap_or(total);
        if replay {
            // A parent starting before several nested images can stretch
            // across the requested byte. Replay by ordinal to fill gaps.
            drop(items);
            return self.reference_window(chapter, base, 0, limit);
        }
        Ok((base, total, items))
    }

    // Keep a single active link. Nested images are emitted immediately with
    // their own ordinals, even for a link wrapping thousands of images.
    fn scan_references(
        &self,
        chapter: usize,
        mut emit: impl FnMut(usize, Reference) -> Result<()>,
    ) -> Result<usize> {
        let index = Index::open(self, chapter)?;
        let mut total = 0usize;
        let mut active: Option<(usize, Reference, Option<String>)> = None;
        self.walk_references(chapter, |open, close, at, emitted| {
            if let Some(tag) = open {
                if tag.name == "base" || tag.attr("xml:base").is_some() {
                    return Err(EpubError::Path);
                }
                let mut scratch = Budget(self.limits.metadata_string_bytes.min(MAX_BYTES));
                if let Some((kind, target)) = index.target(tag, &mut scratch)? {
                    let mut item = Reference {
                        start: at,
                        end: at,
                        label: String::new(),
                        kind,
                        target,
                        origin: (self.book_id(), chapter),
                    };
                    let ordinal = total;
                    total = total.checked_add(1).ok_or(EpubError::Limit)?;
                    if kind == ReferenceKind::Image {
                        item.extend(at, emitted, &mut scratch)?;
                        if item.label.is_empty() {
                            item.image_label(tag, &mut scratch)?;
                        }
                        if let Some((_, _, label)) = &mut active
                            && label.is_none()
                        {
                            *label = Some(scratch.copy(&item.label)?);
                        }
                        emit(ordinal, item)?;
                    } else {
                        if active.is_some() {
                            return Err(EpubError::Xml);
                        }
                        active = Some((ordinal, item, None));
                    }
                }
            }
            if let Some((_, item, _)) = &mut active {
                item.extend(at, emitted, &mut Budget(MAX_LABEL))?;
                if close == Some("a") {
                    let (ordinal, mut item, label) = active.take().unwrap();
                    if item.label.is_empty() {
                        if let Some(text) = label {
                            item.label = text;
                        } else {
                            // Empty anchor. No child image got an ordinal.
                            total -= 1;
                            return Ok(());
                        }
                    }
                    emit(ordinal, item)?;
                }
            }
            Ok(())
        })?;
        Ok(total)
    }

    /// Resolve one raw, percent-encoded identifier (without its '#'). Anchor
    /// to the first displayed character after delayed whitespace. Missing,
    /// hidden or ambiguous destinations never default to the chapter start.
    pub fn fragment_position(&self, chapter: usize, fragment: &str) -> Result<ReadingPosition> {
        if chapter >= self.spine.len() {
            return Err(EpubError::Chapter);
        }
        if fragment.len() > MAX_URI {
            return Err(EpubError::Limit);
        }
        let mut position = ReadingPosition {
            chapter: Some(chapter.try_into().map_err(|_| EpubError::Limit)?),
            byte_offset: 0,
        };
        if fragment.is_empty() {
            return Ok(position);
        }
        let id = percent_decode_str(fragment)
            .decode_utf8()
            .map_err(|_| EpubError::Path)?;
        let mut seen = false;
        let mut found = None;
        self.walk_references(chapter, |open, _, at, emitted| {
            if let Some(tag) = open
                && (tag.attr("id") == Some(&id)
                    || tag.attr("xml:id") == Some(&id)
                    || (tag.name == "a" && tag.attr("name") == Some(&id)))
            {
                if seen {
                    return Err(EpubError::Path);
                }
                seen = true;
            }
            if seen
                && found.is_none()
                && let Some(start) = emitted.find(|c: char| !c.is_whitespace())
            {
                found = Some(at + start);
            }
            Ok(())
        })?;
        position.byte_offset = found.ok_or(EpubError::Path)? as u64;
        Ok(position)
    }

    pub fn follow_reference(
        &self,
        chapter: usize,
        reference: &Reference,
    ) -> Result<ReadingPosition> {
        if reference.origin != (self.book_id(), chapter) {
            return Err(EpubError::Chapter);
        }
        let Target::Passage(target, fragment) = &reference.target else {
            return Err(EpubError::Path);
        };
        self.fragment_position(*target, fragment)
    }

    /// Return encoded JPEG, PNG or local SVG. The host separately bounds decoded
    /// dimensions, pixels and decoder scratch before display.
    pub fn reference_image(
        &self,
        chapter: usize,
        reference: &Reference,
        max_bytes: usize,
    ) -> Result<Vec<u8>> {
        if reference.origin != (self.book_id(), chapter) {
            return Err(EpubError::Chapter);
        }
        let Target::Image(path, kind) = &reference.target else {
            return Err(EpubError::Path);
        };
        let archive = tinyzip::Archive::open(Borrowed(self))?;
        let mut files = Files::new(self, &archive, self.limits)?;
        if files.contains("META-INF/encryption.xml") {
            files.walk("META-INF/encryption.xml", |event| {
                if let Event::Open(tag) = event
                    && tag.name == "CipherReference"
                    && resolve("", tag.attr("URI").ok_or(EpubError::Path)?)? == *path
                {
                    return Err(EpubError::Encrypted);
                }
                Ok(())
            })?;
        }
        let max_bytes = max_bytes.min(self.limits.total_metadata_bytes);
        let (size, _) = files.resource(path)?.sizes(max_bytes)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(size)
            .map_err(|_| EpubError::Limit)?;
        files.blocks(path, max_bytes, |block, _| {
            bytes.extend_from_slice(block);
            Ok(())
        })?;
        match kind {
            Media::Png if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => Ok(bytes),
            Media::Jpeg if bytes.starts_with(&[0xff, 0xd8, 0xff]) => Ok(bytes),
            #[cfg(feature = "illustrations")]
            Media::Wrapper if core::str::from_utf8(&bytes).is_ok() => Ok(bytes),
            _ => Err(EpubError::Encoding),
        }
    }

    fn walk_references(
        &self,
        chapter: usize,
        mut visit: impl FnMut(Option<Tag<'_, '_>>, Option<&str>, usize, &str) -> Result<()>,
    ) -> Result<()> {
        let item = self.spine.get(chapter).ok_or(EpubError::Chapter)?;
        self.walk_document(&item.resource, &mut visit)
    }

    fn walk_document(
        &self,
        resource: &crate::epub::archive::Resource,
        mut visit: impl FnMut(Option<Tag<'_, '_>>, Option<&str>, usize, &str) -> Result<()>,
    ) -> Result<()> {
        let mut input = EntryReader::new(resource, self.limits.chapter_bytes)?;
        // Avoid adding a full inflate buffer to the device UI task's stack.
        let mut block = Vec::new();
        block
            .try_reserve_exact(BLOCK)
            .map_err(|_| EpubError::Limit)?;
        block.resize(BLOCK, 0);
        let mut xml = Fragments::default();
        let mut flow = Flow::default();
        let mut output = Output::default();
        let mut at = 0usize;
        let mut svg = Svg::default();
        let mut marker = false;
        loop {
            let (n, done) = input.read(&self.read_at, &mut block)?;
            xml.feed(&block[..n], done, |event| {
                let layer = svg.raster(&event, flow.visible());
                let (open, close) = match event {
                    Event::Open(tag) => (Some(tag), None),
                    Event::Close(tag) if flow.visible() => (None, Some(tag)),
                    _ => (None, None),
                };
                flow.event(&mut output, event)?;
                let open = open.filter(|t| {
                    flow.visible() || layer || t.name == "base" || t.attr("xml:base").is_some()
                });
                // A list item's bullet or ordinal is emitted together with
                // its first text, after any nested link markup. Keep the
                // synthetic prefix out of the actual link's label and hit area.
                if let Some(tag) = open {
                    match tag.name {
                        "li" => marker = true,
                        "hr" | "dd" => marker = false,
                        _ => {}
                    }
                }
                if close == Some("li") {
                    marker = false;
                }
                let end = at.checked_add(output.text.len()).ok_or(EpubError::Limit)?;
                let mut emitted = output.text.as_str();
                if marker && !emitted.is_empty() {
                    marker = false;
                    if let Some((_, source)) = emitted.trim_start().split_once(' ') {
                        emitted = source;
                    }
                }
                visit(open, close, end - emitted.len(), emitted)?;
                at = end;
                output.text.clear();
                output.spans.clear();
                Ok(())
            })?;
            if done {
                return flow.finish();
            }
        }
    }
}

impl Reference {
    fn bytes(&self) -> usize {
        self.label.len()
            + match &self.target {
                Target::Passage(_, fragment) => fragment.len(),
                Target::Supplement(path, fragment) => path.len() + fragment.len(),
                Target::Image(path, _) => path.len(),
            }
    }

    #[cfg(feature = "illustrations")]
    pub fn is_svg(&self) -> bool {
        matches!(self.target, Target::Image(_, Media::Wrapper))
    }

    fn image_label(&mut self, tag: Tag<'_, '_>, budget: &mut Budget) -> Result<()> {
        let title = tag
            .attr("title")
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Illustration");
        self.extend_label(title, budget)
    }

    fn extend(&mut self, at: usize, emitted: &str, budget: &mut Budget) -> Result<()> {
        if let Some(start) = emitted.find(|c: char| !c.is_whitespace()) {
            if self.label.is_empty() {
                self.start = at + start;
            }
            self.end = at + emitted.trim_end().len();
        }
        self.extend_label(emitted, budget)
    }

    fn extend_label(&mut self, value: &str, budget: &mut Budget) -> Result<()> {
        let value = if self.label.is_empty() {
            value.trim_start()
        } else {
            value
        };
        let limit = MAX_LABEL - self.label.len();
        budget.append(&mut self.label, &value[..value.floor_char_boundary(limit)])
    }
}

// Temporary, bounded lookup tables. Drop the ZIP and OPF before decoding
// any chapter. Never issue a payload read for a link while listing a page.
pub(super) struct Index {
    origin: usize,
    base: String,
    spine: Vec<(String, usize)>,
    images: Vec<(String, Media)>,
    documents: Vec<String>,
}

impl Index {
    pub(super) fn open(book: &Publication<'_>, chapter: usize) -> Result<Self> {
        let archive = tinyzip::Archive::open(Borrowed(book))?;
        let mut files = Files::new(book, &archive, book.limits)?;
        let mut images = Vec::new();
        let mut documents = Vec::new();
        let mut budget = Budget(book.limits.metadata_string_bytes);
        let (_, paths) = Epub::metadata_with::<_, false>(&mut files, |package, event| {
            if let Event::Open(tag) = event
                && tag.parent == "manifest"
                && tag.name == "item"
            {
                if tag.attr("media-type").map(media_type).is_some_and(|mime| {
                    mime.eq_ignore_ascii_case("application/xhtml+xml")
                        || mime.eq_ignore_ascii_case("text/html")
                }) && let Some(href) = tag.attr("href")
                    && let Ok(path) = resolve(package, href)
                    && !path.starts_with("META-INF/")
                    && path != "mimetype"
                {
                    budget.charge(path.len())?;
                    documents.try_reserve(1).map_err(|_| EpubError::Limit)?;
                    documents.push(path);
                }
                let kind = Media::parse(tag.attr("media-type").map(media_type), false);
                if (matches!(kind, Media::Jpeg | Media::Png)
                    || (cfg!(feature = "illustrations") && kind == Media::Wrapper))
                    && let Some(href) = tag.attr("href")
                    && let Ok(path) = resolve(package, href)
                    && !path.starts_with("META-INF/")
                    && path != "mimetype"
                {
                    budget.charge(path.len())?;
                    images.try_reserve(1).map_err(|_| EpubError::Limit)?;
                    images.push((path, kind));
                }
            }
            Ok(())
        })?;
        images.retain(|(path, _)| files.contains(path));
        let base = budget.copy(paths.get(chapter).ok_or(EpubError::Chapter)?)?;
        let mut spine = Vec::new();
        spine
            .try_reserve_exact(paths.len())
            .map_err(|_| EpubError::Limit)?;
        for (i, path) in paths.into_iter().enumerate() {
            spine.push((path, i));
        }
        spine.sort_unstable();
        documents.sort_unstable();
        images.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Ok(Self {
            origin: chapter,
            base,
            spine,
            images,
            documents,
        })
    }

    #[cfg(feature = "illustrations")]
    pub(super) fn image(
        &self,
        tag: Tag<'_, '_>,
        origin: (BookId, usize),
        at: usize,
    ) -> Result<Option<Reference>> {
        let mut budget = Budget(MAX_BYTES);
        let Some((ReferenceKind::Image, target)) = self.target(tag, &mut budget)? else {
            return Ok(None);
        };
        let mut item = Reference {
            start: at,
            end: at,
            label: String::new(),
            kind: ReferenceKind::Image,
            origin,
            target,
        };
        if let Some(alt) = tag
            .attr("alt")
            .or_else(|| tag.attr("aria-label"))
            .filter(|s| !s.trim().is_empty())
        {
            item.extend_label(alt, &mut budget)?;
        } else {
            item.image_label(tag, &mut budget)?;
        }
        Ok(Some(item))
    }

    fn target(
        &self,
        tag: Tag<'_, '_>,
        budget: &mut Budget,
    ) -> Result<Option<(ReferenceKind, Target)>> {
        let raw = match tag.name {
            "img" => tag.attr("src"),
            "image" => tag.attr("href").or_else(|| tag.attr("xlink:href")),
            "a" => tag.attr("href"),
            _ => None,
        };
        let Some(raw) = raw
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= MAX_URI)
        else {
            return Ok(None);
        };
        let (name, fragment) = raw.split_once('#').unwrap_or((raw, ""));
        if name.contains('?') || raw.chars().any(char::is_control) {
            return Ok(None);
        }
        let resolved;
        let path = if name.is_empty() {
            self.base.as_str()
        } else {
            let Ok(value) = resolve(&self.base, name) else {
                return Ok(None);
            };
            resolved = value;
            resolved.as_str()
        };
        if matches!(tag.name, "img" | "image") {
            let Some(media) = unique(&self.images, path) else {
                return Ok(None);
            };
            return Ok(Some((
                ReferenceKind::Image,
                Target::Image(budget.copy(path)?, media),
            )));
        }
        let target = if self.base == path && self.origin != usize::MAX {
            Target::Passage(self.origin, budget.copy(fragment)?)
        } else if let Some(index) = unique(&self.spine, path) {
            Target::Passage(index, budget.copy(fragment)?)
        } else {
            // A supplemental XHTML document may hold endnotes outside the
            // reading order. It has no chapter number or restorable position.
            let first = self.documents.partition_point(|p| p.as_str() < path);
            if !self.documents.get(first).is_some_and(|p| p == path)
                || self.documents.get(first + 1).is_some_and(|p| p == path)
                || self
                    .spine
                    .binary_search_by(|p| p.0.as_str().cmp(path))
                    .is_ok()
            {
                return Ok(None);
            }
            Target::Supplement(budget.copy(path)?, budget.copy(fragment)?)
        };
        let note = |name, token| {
            tag.attr(name)
                .is_some_and(|v| v.split_ascii_whitespace().any(|t| t == token))
        };
        let kind = if note("epub:type", "noteref") || note("role", "doc-noteref") {
            ReferenceKind::Footnote
        } else {
            ReferenceKind::Link
        };
        Ok(Some((kind, target)))
    }
}

fn unique<T: Copy>(list: &[(String, T)], path: &str) -> Option<T> {
    let first = list.partition_point(|(p, _)| p.as_str() < path);
    let (p, entry) = list.get(first)?;
    (p == path && !list.get(first + 1).is_some_and(|(next, _)| next == p)).then_some(*entry)
}

// SVG is hidden by Flow. Allow only passive raster layers under a visible
// inline svg or group. Never follow <use>, execute scripts or parse vectors.
#[derive(Default)]
pub(super) struct Svg {
    depth: usize,
    skipped: usize,
}

impl Svg {
    pub(super) fn raster(&mut self, event: &Event<'_, '_>, visible: bool) -> bool {
        match event {
            Event::Open(tag) if self.depth > 0 || (visible && tag.name == "svg") => {
                self.depth += 1;
                if self.skipped > 0
                    || !matches!(tag.name, "svg" | "g" | "image")
                    || tag.attr("hidden").is_some()
                    || tag.attr("aria-hidden") == Some("true")
                    || tag.attr("display") == Some("none")
                {
                    self.skipped += 1;
                }
                return self.skipped == 0 && tag.name == "image";
            }
            Event::Close(_) if self.depth > 0 => {
                self.depth -= 1;
                self.skipped = self.skipped.saturating_sub(1);
            }
            _ => {}
        }
        false
    }
}

#[cfg(test)]
mod tests;
