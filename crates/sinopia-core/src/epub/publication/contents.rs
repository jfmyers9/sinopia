//! A richer, on-demand alternative to the single label per spine item.
//! Retain the publisher's order and defer anchor lookup until selection.
use super::{Borrowed, Budget, Epub, EpubError, Event, Files, Publication, Result, resolve};
use crate::epub::media_type;
use alloc::{string::String, vec::Vec};

const MAX_ENTRIES: usize = 4096;
const MAX_STRINGS: usize = 512 << 10;
const MAX_LABEL: usize = 160;
const MAX_FRAGMENT: usize = 2048;

/// One destination in the EPUB navigation document or NCX navMap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentsEntry {
    pub title: String,
    /// Zero-based index in the linear reading spine.
    pub chapter: usize,
    /// Raw URI fragment without '#'. Empty means the start of the chapter.
    pub fragment: String,
}

impl Publication<'_> {
    /// Read only the package and navigation metadata. If the publisher
    /// supplies no usable destinations, callers can use the ordinary spine.
    /// An invalid or oversized optional table never changes the reader.
    pub fn contents_entries(&self) -> Result<Vec<ContentsEntry>> {
        let archive = tinyzip::Archive::open(Borrowed(self))?;
        let mut files = Files::new(self, &archive, self.limits)?;
        let limit = MAX_STRINGS.min(self.limits.metadata_string_bytes);
        let mut ncx = Vec::new();
        let mut requested = None;
        let mut strings = Budget(limit);
        let (package, paths) = Epub::metadata_with::<_, false>(&mut files, |opf, event| {
            if let Event::Open(tag) = event {
                if tag.parent == "manifest"
                    && tag.name == "item"
                    && tag.attr("media-type").is_some_and(|m| {
                        media_type(m).eq_ignore_ascii_case("application/x-dtbncx+xml")
                    })
                    && let (Some(id), Some(href)) = (tag.attr("id"), tag.attr("href"))
                    && let Ok(path) = resolve(opf, href)
                {
                    strings.charge(path.len())?;
                    ncx.try_reserve(1).map_err(|_| EpubError::Limit)?;
                    ncx.push((strings.copy(id)?, path));
                } else if tag.parent == "package"
                    && tag.name == "spine"
                    && let Some(id) = tag.attr("toc")
                {
                    requested = Some(strings.copy(id)?);
                }
            }
            Ok(())
        })?;
        if paths.len() != self.spine.len() {
            return Err(EpubError::Package);
        }
        let ncx = match requested {
            Some(id) => ncx.into_iter().find(|(key, _)| *key == id),
            None if ncx.len() == 1 => ncx.pop(),
            _ => None,
        };
        let mut index = Vec::new();
        index
            .try_reserve_exact(paths.len())
            .map_err(|_| EpubError::Limit)?;
        index.extend(paths.iter().enumerate().map(|(i, p)| (p.as_str(), i)));
        index.sort_unstable();
        if let Some(nav) = package.nav {
            let mut contents = Contents::new(&nav, &index, limit);
            let mut parser = Nav::default();
            let result = files.walk(&nav, |event| parser.visit(event, &mut contents));
            // Some EPUB 3 books ship a compatibility NCX as well.
            if result.is_ok() && !contents.rows.is_empty() {
                return Ok(contents.rows);
            }
            if ncx.is_none() {
                result?;
            }
        }
        if let Some((_, path)) = ncx {
            let mut contents = Contents::new(&path, &index, limit);
            let mut parser = Ncx::default();
            files.walk(&path, |event| parser.visit(event, &mut contents))?;
            return Ok(contents.rows);
        }
        Ok(Vec::new())
    }
}

struct Contents<'a> {
    base: &'a str,
    index: &'a [(&'a str, usize)],
    rows: Vec<ContentsEntry>,
    strings: Budget,
    limit: usize,
}

impl<'a> Contents<'a> {
    fn new(base: &'a str, index: &'a [(&'a str, usize)], limit: usize) -> Self {
        Self {
            base,
            index,
            rows: Vec::new(),
            strings: Budget(limit),
            limit,
        }
    }

    fn push(&mut self, href: &str, title: &str) -> Result<()> {
        let href = href.trim();
        if href.is_empty() || title.is_empty() {
            return Ok(());
        }
        let fragment = href.split_once('#').map_or("", |(_, s)| s);
        if fragment.len() > MAX_FRAGMENT || fragment.chars().any(char::is_control) {
            return Ok(());
        }
        let path;
        let name = if href.starts_with('#') {
            self.base
        } else if let Ok(resolved) = resolve(self.base, href) {
            path = resolved;
            &path
        } else {
            return Ok(());
        };
        // Sorting by path and ordinal makes the first occurrence deterministic
        // even when an OPF repeats the same linear item.
        let i = self.index.partition_point(|&(p, _)| p < name);
        let Some(&(p, chapter)) = self.index.get(i) else {
            return Ok(());
        };
        if p != name {
            return Ok(());
        }
        if self.rows.len() >= MAX_ENTRIES {
            return Err(EpubError::Limit);
        }
        self.rows.try_reserve(1).map_err(|_| EpubError::Limit)?;
        self.rows.push(ContentsEntry {
            title: self.strings.copy(title)?,
            chapter,
            fragment: self.strings.copy(fragment)?,
        });
        Ok(())
    }
}

// XML text can be split across stream blocks, inline styles and entities.
#[derive(Default)]
struct Label {
    text: String,
    chars: usize,
    space: bool,
}

impl Label {
    fn add(&mut self, text: &str) -> Result<()> {
        for ch in text.chars() {
            if self.chars >= MAX_LABEL {
                break;
            }
            if ch.is_whitespace() {
                self.space = !self.text.is_empty();
                continue;
            }
            let gap = usize::from(self.space);
            if self.chars + gap == MAX_LABEL {
                break;
            }
            self.text
                .try_reserve(gap + ch.len_utf8())
                .map_err(|_| EpubError::Limit)?;
            if self.space {
                self.text.push(' ');
                self.space = false;
            }
            self.text.push(ch);
            self.chars += gap + 1;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Nav {
    active: bool,
    declared: bool,
    href: Option<String>,
    label: Label,
}

impl Nav {
    fn visit(&mut self, event: Event<'_, '_>, contents: &mut Contents<'_>) -> Result<()> {
        match event {
            Event::Open(tag) if tag.attr("xml:base").is_some() || tag.name == "base" => {
                return Err(EpubError::Path);
            }
            Event::Open(tag) if tag.name == "nav" => {
                if self.active {
                    return Err(EpubError::Xml);
                }
                let kind = tag.attr("epub:type");
                let role = tag.attr("role");
                let toc = kind.is_some_and(|v| v.split_ascii_whitespace().any(|k| k == "toc"))
                    || role.is_some_and(|v| v.split_ascii_whitespace().any(|r| r == "doc-toc"));
                if toc && !self.declared {
                    // Explicit toc wins over an earlier untyped nav.
                    contents.rows.clear();
                    contents.strings = Budget(contents.limit);
                    self.declared = true;
                }
                self.active = toc
                    || (!self.declared
                        && kind.is_none()
                        && role.is_none()
                        && contents.rows.is_empty());
            }
            Event::Close("nav") => self.active = false,
            Event::Open(tag) if self.active && tag.name == "a" => {
                self.label = Label::default();
                if let Some(href) = tag.attr("href") {
                    self.href = Some(Budget(2048 + MAX_FRAGMENT + 1).copy(href)?);
                }
            }
            Event::Open(tag) if self.href.is_some() && tag.name == "img" => {
                self.label.add(tag.attr("alt").unwrap_or_default())?;
            }
            Event::Text(text) if self.href.is_some() => self.label.add(text)?,
            Event::Close("a") => {
                if let Some(href) = self.href.take() {
                    contents.push(&href, &self.label.text)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Default)]
struct Ncx {
    active: bool,
    capture: bool,
    label: Label,
}

impl Ncx {
    fn visit(&mut self, event: Event<'_, '_>, contents: &mut Contents<'_>) -> Result<()> {
        match event {
            Event::Open(tag) if tag.attr("xml:base").is_some() => return Err(EpubError::Path),
            Event::Open(tag) if tag.name == "navMap" => self.active = true,
            Event::Close("navMap") => self.active = false,
            // NCX places a point's own content before nested navPoints, so
            // one label suffices even for deeply nested navigation.
            Event::Open(tag) if self.active && tag.name == "navPoint" => {
                self.label = Label::default();
            }
            Event::Open(tag) if self.active && tag.name == "text" && tag.parent == "navLabel" => {
                self.capture = self.label.text.is_empty();
            }
            Event::Text(text) if self.capture => self.label.add(text)?,
            Event::Close("text") => self.capture = false,
            Event::Open(tag)
                if self.active && tag.name == "content" && tag.parent == "navPoint" =>
            {
                if let Some(src) = tag.attr("src") {
                    contents.push(src, &self.label.text)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
