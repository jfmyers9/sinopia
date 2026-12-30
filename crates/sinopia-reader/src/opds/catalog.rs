//! Bounded BookOrbit OPDS 1 browsing. Hosts pin the HTTP origin, enforce
//! the response limit while reading, and validate any redirects separately.
//! No network requests or automatic traversal occur during parsing.

extern crate alloc;

use alloc::{string::String, vec::Vec};
use xml::{Attributes, Event};

pub const ROOT: &str = "/api/v1/opds";
mod path;
/// Recheck a catalog request target immediately before adding credentials.
pub fn valid_path(path: &str) -> bool {
    path::valid(path)
}
mod xml;

/// Streaming import ceiling on the two storage-constrained devices.
pub const DEVICE_EPUB_BYTES: usize = 32 << 20;
pub const MAX_FEED_BYTES: usize = 64 * 1024;
pub const MAX_PATH_BYTES: usize = 1024;
const MAX_ENTRIES: usize = 128;
const MAX_TITLE: usize = 256;
const MAX_AUTHOR: usize = 128;
const MAX_OUTPUT: usize = 24 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub title: String,
    /// First plain Atom author name, or empty when unavailable.
    pub author: String,
    /// Origin-relative request target including any query. Never a filename.
    pub path: String,
    pub epub: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidPath,
    Xml,
    Limit,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::InvalidPath => "Invalid BookOrbit catalog path",
            Self::Xml => "Invalid or unsupported Atom feed",
            Self::Limit => "Catalog page exceeds reader limits",
        })
    }
}

impl core::error::Error for Error {}

type Result<T> = core::result::Result<T, Error>;

#[derive(Default)]
struct Item {
    title: Label,
    author: Label,
    in_author: bool,
    destination: Option<(String, bool)>,
}

#[derive(Default)]
struct Label {
    text: String,
    active: bool,
    seen: bool,
    unsafe_text: bool,
}

impl Label {
    fn push(&mut self, mut ch: char, limit: usize) -> Result<()> {
        if ch.is_whitespace() {
            if self.text.is_empty() || self.text.ends_with(' ') {
                return Ok(());
            }
            ch = ' ';
        }
        if ch.is_control()
            || matches!(ch, '<' | '>' | '\u{061c}' | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        {
            self.unsafe_text = true;
        }
        if self.text.len() + ch.len_utf8() > limit {
            return Err(Error::Limit);
        }
        self.text
            .try_reserve(ch.len_utf8())
            .map_err(|_| Error::Limit)?;
        self.text.push(ch);
        Ok(())
    }

    fn value<'a>(&'a self, fallback: &'a str) -> &'a str {
        if self.unsafe_text || self.text.is_empty() {
            fallback
        } else {
            self.text.trim_end()
        }
    }
}

#[derive(PartialEq, Eq)]
enum Link {
    Epub,
    Folder,
    Next,
}

fn link(attrs: &Attributes<'_>, feed: bool) -> Result<Option<Link>> {
    let rel = attrs.get("rel", 256)?;
    let kind = attrs.get("type", 256)?;
    let mime = kind.split(';').next().unwrap_or_default().trim();
    let atom = mime.eq_ignore_ascii_case("application/atom+xml");
    let has = |needle| rel.split_ascii_whitespace().any(|r| r == needle);
    Ok(if feed {
        (has("next") && (atom || kind.is_empty())).then_some(Link::Next)
    } else if mime.eq_ignore_ascii_case("application/epub+zip")
        && (has("http://opds-spec.org/acquisition")
            || has("http://opds-spec.org/acquisition/open-access"))
    {
        Some(Link::Epub)
    } else if (has("subsection") && (atom || kind.is_empty()))
        || (atom && (has("alternate") || rel.is_empty()))
    {
        Some(Link::Folder)
    } else {
        None
    })
}

struct Budget {
    remaining: usize,
    authors: bool,
}

fn append(
    entries: &mut Vec<Entry>,
    budget: &mut Budget,
    title: &str,
    author: &str,
    path: String,
    epub: bool,
) -> Result<()> {
    // Author names are optional. If they would displace a title, path or
    // pagination link, reclaim them once and finish this feed without them.
    if budget.authors && title.len() + author.len() + path.len() > budget.remaining {
        for row in entries.iter_mut() {
            budget.remaining += row.author.len();
            row.author = String::new();
        }
        budget.authors = false;
    }
    let author = if budget.authors { author } else { "" };
    budget.remaining = budget
        .remaining
        .checked_sub(title.len() + author.len() + path.len())
        .ok_or(Error::Limit)?;
    let copy = |text: &str| -> Result<String> {
        let mut label = String::new();
        label
            .try_reserve_exact(text.len())
            .map_err(|_| Error::Limit)?;
        label.push_str(text);
        Ok(label)
    };
    // Leave room for pagination without doubling the 128-row allocation.
    if entries.len() == MAX_ENTRIES {
        entries.try_reserve_exact(1).map_err(|_| Error::Limit)?;
    } else {
        entries.try_reserve(1).map_err(|_| Error::Limit)?;
    }
    entries.push(Entry {
        title: copy(title)?,
        author: copy(author)?,
        path,
        epub,
    });
    Ok(())
}

/// Parse one UTF-8 Atom feed. Keep the first safe EPUB per entry, otherwise
/// the first safe subsection or alternate feed. Append a single Next page.
/// Unsafe and unsupported links are omitted. Malformed XML, xml:base, a bad
/// current path or exhausted budgets fail the whole page.
///
/// Limits: 64 KiB XML, depth 16, 24 attributes per element, 32 active
/// namespace declarations, 128 Atom entries plus pagination, 256 UTF-8
/// bytes per plain title or link relation/media type, 64 per title type,
/// 1024 per request target and 24 KiB total output text. Author names over
/// 128 bytes are omitted. All names are dropped if the page would otherwise
/// exceed the output budget. Relative references replace the final path
/// segment. Use a trailing slash for a directory.
pub fn parse(xml: &[u8], current_path: &str) -> Result<Vec<Entry>> {
    if xml.len() > MAX_FEED_BYTES {
        return Err(Error::Limit);
    }
    if !path::valid(current_path) {
        return Err(Error::InvalidPath);
    }
    let xml = core::str::from_utf8(xml).map_err(|_| Error::Xml)?;
    let mut entries = Vec::new();
    let mut budget = Budget {
        remaining: MAX_OUTPUT,
        authors: true,
    };
    let mut count = 0;
    let mut next = None;
    let mut item: Option<Item> = None;

    xml::walk(xml, |event| {
        match event {
            Event::Start(2, "entry", _) => {
                count += 1;
                if count > MAX_ENTRIES {
                    return Err(Error::Limit);
                }
                item = Some(Item::default());
            }
            Event::Start(3, "title", attrs) if let Some(i) = item.as_mut() => {
                let kind = attrs.get("type", 64)?;
                i.title.unsafe_text |=
                    i.title.seen || !matches!(kind.as_ref(), "" | "text" | "text/plain");
                i.title.seen = true;
                i.title.active = true;
            }
            Event::Start(3, "author", _) if let Some(i) = item.as_mut() => i.in_author = true,
            Event::Start(4, "name", _)
                if budget.authors
                    && let Some(i) = item.as_mut()
                    && i.in_author
                    && !i.author.seen =>
            {
                i.author.seen = true;
                i.author.active = true;
            }
            Event::Start(_, _, _)
                if let Some(i) = item.as_mut()
                    && (i.title.active || i.author.active) =>
            {
                i.title.unsafe_text |= i.title.active;
                i.author.unsafe_text |= i.author.active;
            }
            Event::Text(text, cdata) => {
                let mut emit = |ch| {
                    if let Some(i) = item.as_mut() {
                        if i.title.active {
                            i.title.push(ch, MAX_TITLE)?;
                        } else if i.author.active
                            && !i.author.unsafe_text
                            && i.author.push(ch, MAX_AUTHOR).is_err()
                        {
                            // Still validate every XML character even when
                            // the optional display name cannot be retained.
                            i.author.unsafe_text = true;
                        }
                    }
                    Ok(())
                };
                if cdata {
                    text.chars().try_for_each(&mut emit)?;
                } else {
                    xml::characters(text, emit)?;
                }
            }
            Event::End(3, "title") if let Some(i) = item.as_mut() => i.title.active = false,
            Event::End(4, "name") if let Some(i) = item.as_mut() => i.author.active = false,
            Event::End(3, "author") if let Some(i) = item.as_mut() => i.in_author = false,
            Event::Start(depth, "link", attrs) if depth == 2 || (depth == 3 && item.is_some()) => {
                let Some(kind) = link(attrs, depth == 2)? else {
                    return Ok(());
                };
                let href = attrs.get("href", MAX_PATH_BYTES)?;
                let Some(path) = path::resolve(current_path, &href)? else {
                    return Ok(());
                };
                if kind == Link::Next {
                    next.get_or_insert(path);
                } else if let Some(i) = item.as_mut()
                    && (i.destination.is_none()
                        || (kind == Link::Epub && matches!(i.destination, Some((_, false)))))
                {
                    i.destination = Some((path, kind == Link::Epub));
                }
            }
            Event::End(2, "entry") => {
                let i = item.take().ok_or(Error::Xml)?;
                if let Some((path, epub)) = i.destination {
                    let author = if epub { i.author.value("") } else { "" };
                    append(
                        &mut entries,
                        &mut budget,
                        i.title.value("Untitled"),
                        author,
                        path,
                        epub,
                    )?;
                }
            }
            _ => {}
        }
        Ok(())
    })?;
    if let Some(path) = next {
        append(&mut entries, &mut budget, "Next page", "", path, false)?;
    }
    Ok(entries)
}

#[cfg(test)]
mod tests;
