//! Text-first reflow for EPUB 2/3, independent of filesystems and browser APIs.
mod archive;
mod blocks;
#[cfg(test)]
mod compatibility;
mod cover;
mod inflate;
mod limits;
mod publication;
mod stream;
mod xhtml;
mod xml;
#[cfg(feature = "sync")]
pub mod xpointer;

use limits::Budget;
pub use limits::EpubLimits;
#[cfg(feature = "illustrations")]
pub use publication::figures::Figure;
#[cfg(feature = "illustrations")]
pub(crate) use publication::figures::Figures;
#[cfg(feature = "references")]
pub use publication::{ContentsEntry, Reference, ReferenceKind, ReferencePreview};
pub use publication::{Publication, Section, SpineItem};
pub(crate) use stream::Window;
pub(crate) use xhtml::{StyleFlags, StyleSpan, flags_at, slice_spans};

use crate::ReadAt;
use alloc::{collections::BTreeSet, format, string::String, vec::Vec};
use archive::{Borrowed, Files};
use core::fmt;
use percent_encoding::percent_decode_str;
use xml::Event;
#[cfg(test)]
use xml::walk;

type Result<T> = core::result::Result<T, EpubError>;

#[derive(Debug, PartialEq, Eq)]
pub enum EpubError {
    Storage(String),
    Archive,
    Compression,
    Encrypted,
    Encoding,
    Missing(String),
    Path,
    Limit,
    Xml,
    Package,
    FixedLayout,
    Empty,
    Chapter,
    Layout(crate::TextError),
}

impl fmt::Display for EpubError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Storage(error) => return write!(f, "Could not read EPUB: {error}"),
            Self::Archive => "Invalid or damaged EPUB archive",
            Self::Compression => "Unsupported EPUB compression method",
            Self::Encrypted => "Encrypted EPUB content is unsupported",
            Self::Encoding => "EPUB XML must use UTF-8 or UTF-16 with a byte-order mark",
            Self::Missing(name) => return write!(f, "Missing EPUB entry {name}"),
            Self::Path => "Invalid EPUB resource path",
            Self::Limit => "EPUB exceeds the reader's size or complexity limits",
            Self::Xml => "Malformed or unsupported EPUB XML",
            Self::Package => "Invalid EPUB package, manifest or spine",
            Self::FixedLayout => "Fixed-layout EPUBs are unsupported",
            Self::Layout(e) => return e.fmt(f),
            Self::Chapter => "Chapter index is out of range",
            Self::Empty => "EPUB contains no readable XHTML text",
        })
    }
}
impl core::error::Error for EpubError {}

/// One nonempty linear spine document. Offsets refer to normalized UTF-8.
#[derive(Debug)]
pub struct Chapter {
    pub title: String,
    pub start: usize,
}

#[derive(Debug)]
pub struct Epub {
    title: String,
    author: String,
    pub(crate) language: crate::hyphenation::Language,
    nav: Option<String>,
    styles: xhtml::sheets::Manifest,
    cover: cover::Art<cover::Paths>,
    text: String,
    chapters: Vec<Chapter>,
    spans: Vec<StyleSpan>,
}

impl Epub {
    fn empty() -> Self {
        Self {
            title: String::new(),
            author: String::new(),
            language: Default::default(),
            nav: None,
            styles: Default::default(),
            cover: Err("absent"),
            text: String::new(),
            chapters: Vec::new(),
            spans: Vec::new(),
        }
    }

    /// Parse a local archive once. The caller may drop the ZIP after loading.
    pub fn load(data: &[u8]) -> Result<Self> {
        Self::open(data)
    }

    /// Read the directory and selected entries directly from a file or device.
    /// Only the decoded publication remains after this method returns.
    pub fn open<R: ReadAt<Error: fmt::Display>>(source: R) -> Result<Self> {
        let archive = tinyzip::Archive::open(Borrowed(&source))?;
        Self::parse(Files::new(&source, &archive, EpubLimits::default())?)
    }

    fn parse<R: ReadAt<Error: fmt::Display>>(mut files: Files<'_, R>) -> Result<Self> {
        let (mut book, spine) = Self::metadata(&mut files)?;
        // The eager reader releases its archive and cannot fetch artwork.
        book.cover = Err("absent");
        // Optional style reads must leave room for all required XHTML.
        let mut reserve = 0usize;
        if !book.styles.is_empty() {
            for name in &spine {
                let size = files.resource(name)?.sizes(files.limits.chapter_bytes)?.0;
                reserve = reserve.saturating_add(size);
            }
        }
        let styles = xhtml::sheets::Catalogue::load(
            &mut files,
            core::mem::take(&mut book.styles),
            &spine,
            reserve,
        );
        for name in spine {
            let start = book.text.len();
            let label = xhtml::append_styled(
                &styles,
                &name,
                &files.read(&name, files.limits.chapter_bytes)?,
                &mut book.text,
                &mut book.spans,
            )?;
            if book.text.len() > start {
                let title = label.unwrap_or_else(|| format!("Chapter {}", book.chapters.len() + 1));
                book.chapters.push(Chapter { title, start });
                book.text.push('\n');
            }
        }
        if book.chapters.is_empty() {
            return Err(EpubError::Empty);
        }
        Ok(book)
    }

    fn metadata<R: ReadAt<Error: fmt::Display>>(
        files: &mut Files<'_, R>,
    ) -> Result<(Self, Vec<String>)> {
        Self::metadata_with::<_, false>(files, |_, _| Ok(()))
    }

    // Sync also needs the original itemref ordinals, before the reader
    // filters out non-linear documents. Do not retain them on every book.
    fn metadata_with<R: ReadAt<Error: fmt::Display>, const ALL_REFS: bool>(
        files: &mut Files<'_, R>,
        mut observe: impl FnMut(&str, &Event<'_, '_>) -> Result<()>,
    ) -> Result<(Self, Vec<String>)> {
        if files.contains("mimetype")
            && files
                .read("mimetype", files.limits.metadata_bytes.min(256))?
                .trim()
                != "application/epub+zip"
        {
            return Err(EpubError::Package);
        }
        let mut path = None;
        files.walk("META-INF/container.xml", |event| {
            if let Event::Open(tag) = event
                && tag.name == "rootfile"
                && tag.parent == "rootfiles"
                && path.is_none()
                && tag.attr("media-type").is_none_or(|t| {
                    media_type(t).eq_ignore_ascii_case("application/oebps-package+xml")
                })
            {
                path = Some(resolve(
                    "",
                    tag.attr("full-path").ok_or(EpubError::Package)?,
                )?);
            }
            Ok(())
        })?;
        let path = path.ok_or(EpubError::Package)?;
        let mut book = Self::empty();
        let spine = book.parse_package::<ALL_REFS>(&path, files.limits, |visit| {
            files.walk(&path, |event| {
                observe(&path, &event)?;
                visit(event)
            })
        })?;
        // Encryption metadata can also describe obfuscated fonts. We use
        // the host's font and only reject encryption of reading documents.
        if files.contains("META-INF/encryption.xml") {
            let reading_files: BTreeSet<_> = spine.iter().map(String::as_str).collect();
            files.walk("META-INF/encryption.xml", |event| {
                if let Event::Open(tag) = event
                    && tag.name == "CipherReference"
                    && let Some(uri) = tag.attr("URI")
                {
                    let path = resolve("", uri)?;
                    if reading_files.contains(path.as_str()) {
                        return Err(EpubError::Encrypted);
                    }
                    book.styles.encrypted(&path);
                    if book.cover.as_ref().is_ok_and(|art| art.contains(&path)) {
                        book.cover = Err("encrypted");
                    }
                }
                Ok(())
            })?;
        }
        Ok((book, spine))
    }

    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn author(&self) -> &str {
        &self.author
    }
    pub fn chapters(&self) -> &[Chapter] {
        &self.chapters
    }
    pub fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn chapter_at(&self, byte: usize) -> usize {
        self.chapters
            .partition_point(|c| c.start <= byte)
            .saturating_sub(1)
    }

    pub(crate) fn spans(&self) -> &[StyleSpan] {
        &self.spans
    }

    #[cfg(test)]
    pub(crate) fn flags_at(&self, at: usize) -> StyleFlags {
        flags_at(&self.spans, at)
    }

    #[cfg(test)]
    pub(crate) fn is_heading(&self, at: usize) -> bool {
        self.flags_at(at).contains(StyleFlags::HEADING)
    }

    #[cfg(test)]
    fn package(&mut self, path: &str, xml: &str) -> Result<Vec<String>> {
        self.parse_package::<false>(path, EpubLimits::default(), |visit| walk(xml, visit))
    }

    fn parse_package<const ALL_REFS: bool>(
        &mut self,
        path: &str,
        limits: EpubLimits,
        parse: impl FnOnce(&mut dyn FnMut(Event<'_, '_>) -> Result<()>) -> Result<()>,
    ) -> Result<Vec<String>> {
        let mut strings = Budget(limits.metadata_string_bytes);
        let mut manifest = Vec::new();
        let mut order = Vec::new();
        let mut field = None;
        let mut layout = String::new();
        let mut language = String::new();
        let mut cover = cover::Selection::default();
        let mut guide = cover::Selection::default();
        parse(&mut |event| {
            match event {
                Event::Open(tag) => match (tag.parent, tag.name) {
                    ("", root) if root != "package" => return Err(EpubError::Package),
                    ("metadata", "language") if language.is_empty() => field = Some("language"),
                    ("metadata", "title") if self.title.is_empty() => field = Some("title"),
                    ("metadata", "creator") if self.author.is_empty() => field = Some("creator"),
                    ("metadata", "meta") if tag.attr("property") == Some("rendition:layout") => {
                        layout.clear();
                        field = Some("meta")
                    }
                    ("metadata", "meta") if tag.attr("name") == Some("cover") => {
                        cover.mark(tag.attr("content"));
                    }
                    ("guide", "reference") if tag.attr("type") == Some("cover") => {
                        guide.mark(tag.attr("href"));
                    }
                    ("manifest", "item") => {
                        if manifest.len() >= limits.manifest_items {
                            return Err(EpubError::Limit);
                        }
                        let id = tag.attr("id").ok_or(EpubError::Package)?;
                        let href = tag.attr("href").ok_or(EpubError::Package)?;
                        let media = tag.attr("media-type");
                        let xhtml = media.map(media_type).is_some_and(|mime| {
                            mime.eq_ignore_ascii_case("application/xhtml+xml")
                                || mime.eq_ignore_ascii_case("text/html")
                        });
                        if !ALL_REFS
                            && media
                                .map(media_type)
                                .is_some_and(|m| m.eq_ignore_ascii_case("text/css"))
                        {
                            self.styles.offer(path, href, limits);
                        }
                        let art = cover::Media::parse(media.map(media_type), xhtml);
                        let has = |key| {
                            tag.attr("properties")
                                .is_some_and(|p| p.split_ascii_whitespace().any(|v| v == key))
                        };
                        if has("cover-image") {
                            cover.mark(Some(id));
                        }
                        if xhtml && has("nav") {
                            self.nav = resolve(path, href).ok();
                            if let Some(nav) = &self.nav {
                                strings.charge(nav.len())?;
                            }
                        }
                        manifest.try_reserve(1).map_err(|_| EpubError::Limit)?;
                        manifest.push((strings.copy(id)?, strings.copy(href)?, xhtml, art));
                    }
                    ("spine", "itemref") if ALL_REFS || tag.attr("linear") != Some("no") => {
                        if order.len() >= limits.spine_items {
                            return Err(EpubError::Limit);
                        }
                        order.try_reserve(1).map_err(|_| EpubError::Limit)?;
                        order.push(strings.copy(tag.attr("idref").ok_or(EpubError::Package)?)?);
                    }
                    _ => {}
                },
                Event::Text(s) => match field {
                    Some("language") => strings.append(&mut language, s)?,
                    Some("title") => strings.append(&mut self.title, s)?,
                    Some("creator") => strings.append(&mut self.author, s)?,
                    Some("meta") => strings.append(&mut layout, s)?,
                    _ => {}
                },
                Event::Close(name) if field == Some(name) => {
                    if name == "meta" && layout.trim() == "pre-paginated" {
                        return Err(EpubError::FixedLayout);
                    }
                    field = None;
                }
                _ => {}
            }
            Ok(())
        })?;
        if !language.trim().is_empty() {
            self.language = crate::hyphenation::Language::from_tag(&language);
        }
        for value in [&mut self.title, &mut self.author] {
            value.truncate(value.trim_end().len());
            value.drain(..value.len() - value.trim_start().len());
        }
        manifest.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        if order.is_empty() || manifest.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err(EpubError::Package);
        }
        let mut spine = Vec::new();
        spine
            .try_reserve_exact(order.len())
            .map_err(|_| EpubError::Limit)?;
        for id in order {
            let i = manifest
                .binary_search_by(|item| item.0.cmp(&id))
                .map_err(|_| EpubError::Package)?;
            let (_, href, xhtml, _) = &manifest[i];
            if *xhtml {
                let resolved = resolve(path, href)?;
                strings.charge(resolved.len())?;
                spine.push(resolved);
            }
        }
        // A cover may use only the budget left after all reading paths.
        self.cover = cover.select(
            guide,
            path,
            &manifest,
            &mut strings,
            &spine,
            self.nav.as_deref(),
        );
        self.styles.fit(&mut strings);
        Ok(spine)
    }
}

// Producers sometimes include a charset in OPF media types. Compare only
// the full type/subtype. Each XML resource still determines its own encoding.
fn media_type(value: &str) -> &str {
    value
        .split_once(';')
        .map_or(value, |(mime, _)| mime)
        .trim_ascii()
}

// Resolve local IRIs relative to the package without opening external URLs.
fn resolve(base: &str, href: &str) -> Result<String> {
    let path = href.split(['?', '#']).next().unwrap_or_default();
    if path.is_empty() || path.len() > 2048 {
        return Err(EpubError::Path);
    }
    let decoded = percent_decode_str(path)
        .decode_utf8()
        .map_err(|_| EpubError::Path)?;
    if decoded.starts_with('/') || decoded.contains([':', '\\', '\0']) {
        return Err(EpubError::Path);
    }
    // Keep one bounded path even for inputs with thousands of slashes.
    let mut result = String::from(base.rsplit_once('/').map_or("", |(dir, _)| dir));
    for part in decoded.split('/') {
        match part {
            "." | "" => {}
            ".." if result.is_empty() => return Err(EpubError::Path),
            ".." => result.truncate(result.rfind('/').unwrap_or(0)),
            _ => {
                if !result.is_empty() {
                    result.push('/');
                }
                result.push_str(part);
            }
        }
    }
    if result.len() > 2048 {
        return Err(EpubError::Path);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Frame, Input, TextReader, TextStyle, View};
    use alloc::rc::Rc;

    const SAMPLE: &[u8] = include_bytes!("../../tests/fixtures/the-tide-clock.epub");
    const FONT: &[u8] = include_bytes!("../../tests/fixtures/LiberationSerif-Regular.ttf");

    #[test]
    fn random_access_skips_large_unused_regions_and_reports_io_failures() {
        use core::cell::Cell;
        // A prefixed ZIP models a large unused region without allocating it.
        const PREFIX: u64 = 1024 * 1024;
        struct Device<'a> {
            read: &'a Cell<usize>,
            fail: bool,
        }
        impl ReadAt for Device<'_> {
            type Error = &'static str;

            fn size(&self) -> core::result::Result<u64, Self::Error> {
                Ok(PREFIX + SAMPLE.len() as u64)
            }

            fn read_exact_at(
                &self,
                pos: u64,
                buf: &mut [u8],
            ) -> core::result::Result<(), Self::Error> {
                if self.fail {
                    return Err("disconnected");
                }
                self.read.set(self.read.get() + buf.len());
                for (index, dest) in buf.iter_mut().enumerate() {
                    let at = pos + index as u64;
                    *dest = if at < PREFIX {
                        0
                    } else {
                        *SAMPLE.get((at - PREFIX) as usize).ok_or("short read")?
                    };
                }
                Ok(())
            }
        }
        let read = Cell::new(0);
        let epub = Epub::open(Device {
            read: &read,
            fail: false,
        })
        .unwrap();
        assert_eq!(epub.text(), Epub::load(SAMPLE).unwrap().text());
        assert!(read.get() < PREFIX as usize / 2);
        assert_eq!(
            Epub::open(Device {
                read: &read,
                fail: true
            })
            .unwrap_err(),
            EpubError::Storage("disconnected".into())
        );
    }

    #[test]
    fn spine_controls_chapter_order_and_reflow_keeps_every_byte() {
        let book = Rc::new(Epub::load(SAMPLE).unwrap());
        assert_eq!(book.title(), "The Tide Clock");
        assert_eq!(book.author(), "Sinopia");
        let titles: Vec<_> = book.chapters().iter().map(|c| c.title.as_str()).collect();
        assert_eq!(
            titles,
            ["The Harbour Bell", "The Green Buoy", "The Other Key"]
        );
        assert!(!book.text().contains("Contents"));
        let mut counts = Vec::new();
        for size in [18, 32] {
            let frame = Frame::new(480, 800, 384_000).unwrap();
            let mut reader =
                TextReader::from_epub(book.clone(), FONT, &frame, TextStyle::new(size)).unwrap();
            let pages = reader.index_more(100).unwrap();
            counts.push(pages);
            let mut visible = String::new();
            for page in 1..=pages {
                assert_eq!(reader.page_range().start, visible.len());
                assert!(!reader.page_text().trim().is_empty());
                visible.push_str(reader.page_text());
                assert_eq!(reader.handle(Input::Next), page < pages);
            }
            assert_eq!(visible, book.text());
            for (i, chapter) in book.chapters().iter().enumerate() {
                let page = reader.page_at(chapter.start).unwrap();
                reader.go_to_page(page);
                assert_eq!(reader.chapter_index(), Some(i));
                assert_eq!(reader.page_range().start, chapter.start);
                assert_eq!(reader.chapter_title(), Some(chapter.title.as_str()));
            }
        }
        assert!(counts[0] < counts[1]);
    }

    #[test]
    fn epub2_prefixes_entities_nested_markup_and_hidden_content() {
        let mut book = Epub::empty();
        let paths = book.package("OEBPS/content.opf", r#"<opf:package xmlns:opf="http://www.idpf.org/2007/opf" version="2.0">
        <opf:metadata><dc:title xmlns:dc="http://purl.org/dc/elements/1.1/">Fish &amp; Chips</dc:title></opf:metadata>
        <opf:manifest><opf:item href="./text/a%20b.xhtml#start" id="a" media-type="application/xhtml+xml"/></opf:manifest>
        <opf:spine toc="ncx"><opf:itemref idref="a"/></opf:spine></opf:package>"#).unwrap();
        assert_eq!(paths, ["OEBPS/text/a b.xhtml"]);
        assert_eq!(book.title(), "Fish & Chips");
        let label = xhtml::append(r#"<?xml version="1.0"?>
          <!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.1//EN" "http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd">
          <html><head><title>Other</title></head><body>
          <h2>A <em>new</em> day</h2>
          <p>  Caf&#xE9; &amp; <b>tea</b>, to<em>get</em>her.<br/>A&nbsp;B&mdash;C</p>
          <style>ignored</style><div hidden=""><p>secret</p></div>
          <script>ignored()</script><p><img alt="A boat"/>!</p>
          <ul><li>one</li><li><p>two</p></li></ul>
          </body></html>"#, &mut book.text, &mut book.spans).unwrap();
        assert_eq!(label.as_deref(), Some("A new day"));
        assert_eq!(
            book.text(),
            "A new day\n\nCafé & tea, together.\nA\u{a0}B—C\n\nA boat!\n\n• one\n\n• two"
        );
        assert!(book.is_heading(2));
        assert!(!book.is_heading(13));
    }

    #[test]
    fn invalid_xml_paths_spine_and_layout_fail_cleanly() {
        for path in [
            "../../out",
            "%2e%2e/%2e%2e/file",
            "/file",
            "https://remote",
            "a%5cb",
        ] {
            assert_eq!(resolve("OPS/content.opf", path), Err(EpubError::Path));
        }
        let mut book = Epub::empty();
        assert_eq!(
            book.package(
                "p",
                "<package><spine><itemref idref='missing'/></spine></package>"
            ),
            Err(EpubError::Package)
        );
        assert_eq!(book.package("p", "<package><metadata><meta property='rendition:layout'>pre-paginated</meta></metadata></package>"), Err(EpubError::FixedLayout));
        for xml in [
            "<html><body></html>",
            "<body><p>",
            "<!DOCTYPE a [<!ENTITY x 'y'>]><a>&x;</a>",
        ] {
            assert_eq!(walk(xml, |_| Ok(())), Err(EpubError::Xml));
        }
        assert_eq!(
            walk(&"<div>".repeat(129), |_| Ok(())),
            Err(EpubError::Limit)
        );
    }

    #[test]
    fn truncated_corrupt_encrypted_and_oversized_entries_are_rejected() {
        assert_eq!(Epub::load(&SAMPLE[..100]).unwrap_err(), EpubError::Archive);
        let mut damaged = SAMPLE.to_vec();
        let offset = damaged.windows(4).position(|w| w == b"Nell").unwrap();
        damaged[offset] ^= 1;
        assert_eq!(Epub::load(&damaged).unwrap_err(), EpubError::Archive);
        let directory = SAMPLE.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        let mut bad = SAMPLE.to_vec();
        bad[directory + 8] |= 1;
        assert_eq!(Epub::load(&bad).unwrap_err(), EpubError::Encrypted);
        let mut big = SAMPLE.to_vec();
        big[directory + 24..directory + 28].copy_from_slice(&9_000_000u32.to_le_bytes());
        assert_eq!(Epub::load(&big).unwrap_err(), EpubError::Limit);
    }
}
