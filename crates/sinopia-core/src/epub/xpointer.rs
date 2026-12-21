//! KOReader EPUB text positions. A fragment counts every spine reference,
//! a chapter counts linear XHTML only, and a text offset counts Unicode
//! scalars within one sibling text node. Never infer a position from a
//! percentage, search for similar prose, or snap to a nearby character.
use super::{
    Borrowed, Epub, EpubError, EpubLimits, Event, Files, Result,
    xhtml::{Flow, Output},
    xml::Fragments,
};
use crate::ReadingPosition;
use alloc::{string::String, vec::Vec};
use core::fmt::Write;

const MAX_PATH: usize = 1024;
const MAX_DEPTH: usize = 64;
const MAX_NAME: usize = 64;

struct Step<'a> {
    name: &'a str,
    ordinal: Option<usize>,
}

fn number(s: &str) -> Option<usize> {
    if s.len() > 1 && s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

impl<'a> Step<'a> {
    fn parse(part: &'a str) -> Option<Self> {
        let (name, ordinal) = match part.split_once('[') {
            None => (part, None),
            Some((name, index)) => {
                let n = number(index.strip_suffix(']')?)?;
                (name, Some(n.checked_sub(1)? + 1))
            }
        };
        if name.is_empty() || name.len() > MAX_NAME || name.contains(']') {
            return None;
        }
        Some(Self { name, ordinal })
    }

    // Never accept the first hit until later siblings have also been seen.
    fn matches(&self, name: &str, index: usize) -> Result<bool> {
        if self.name != name {
            return Ok(false);
        }
        match self.ordinal {
            Some(n) => Ok(index == n),
            None if index == 1 => Ok(true),
            None => Err(EpubError::Xml),
        }
    }
}

enum Target<'a> {
    Local {
        chapter: usize,
        byte: usize,
    },
    Remote {
        fragment: Option<usize>,
        steps: Vec<Step<'a>>,
        scalar: usize,
    },
}

impl<'a> Target<'a> {
    fn parse(pointer: &'a str) -> Option<Self> {
        if pointer.len() > MAX_PATH {
            return None;
        }
        let (path, index) = pointer.strip_prefix('/')?.rsplit_once('.')?;
        let mut parts = path.split('/');
        let body = |s: &str| matches!(s, "body" | "body[1]");
        if !body(parts.next()?) {
            return None;
        }
        let fragment = Step::parse(parts.next()?)?;
        if fragment.name != "DocFragment" || !body(parts.next()?) {
            return None;
        }
        let mut steps = Vec::new();
        for part in parts {
            if steps.len() == MAX_DEPTH {
                return None;
            }
            steps.try_reserve(1).ok()?;
            steps.push(Step::parse(part)?);
        }
        if steps.last()?.name != "text()" {
            return None;
        }
        Some(Self::Remote {
            fragment: fragment.ordinal,
            steps,
            scalar: number(index)?,
        })
    }

    fn matches(&self, depth: usize, name: &str, ordinal: usize) -> Result<bool> {
        match self {
            Self::Local { .. } => Ok(true),
            Self::Remote { steps, .. } => match steps.get(depth) {
                Some(step) if (depth + 1 == steps.len()) == (name == "text()") => {
                    step.matches(name, ordinal)
                }
                _ => Ok(false),
            },
        }
    }
}

struct Found {
    position: ReadingPosition,
    pointer: String,
}

/// Resolve a text character start. Omitted indices require unique siblings.
pub fn resolve(epub: &[u8], pointer: &str) -> Option<ReadingPosition> {
    Some(convert(epub, Target::parse(pointer)?).ok()?.position)
}

/// Produce an explicitly indexed path, including singleton nodes.
pub fn encode(epub: &[u8], position: ReadingPosition) -> Option<String> {
    let target = Target::Local {
        chapter: position.chapter? as usize,
        byte: usize::try_from(position.byte_offset).ok()?,
    };
    Some(convert(epub, target).ok()?.pointer)
}

fn convert(epub: &[u8], target: Target<'_>) -> Result<Found> {
    let limits = EpubLimits::default();
    let archive = tinyzip::Archive::open(Borrowed(&epub))?;
    let mut files = Files::new(&epub, &archive, limits)?;
    let (mut fragments, mut linear) = (0, 0);
    let mut selected = None;
    let mut spine = false;
    let (_, paths) = Epub::metadata_with(&mut files, |event| {
        if let Event::Open(tag) = event {
            if tag.name == "spine" {
                if spine || tag.parent != "package" {
                    return Err(EpubError::Package);
                }
                spine = true;
            }
            if tag.parent == "spine" && tag.name == "itemref" {
                fragments += 1;
                if tag.attr("idref").is_none() {
                    return Err(EpubError::Package);
                }
                match tag.attr("linear") {
                    Some("no") => return Ok(()),
                    None | Some("yes") => (),
                    _ => return Err(EpubError::Package),
                }
                if match target {
                    Target::Local { chapter, .. } => chapter == linear,
                    Target::Remote { fragment, .. } => fragment.unwrap_or(1) == fragments,
                } {
                    selected = Some((linear, fragments));
                }
                linear += 1;
            }
        }
        Ok(())
    })?;
    if linear != paths.len()
        || fragments != 1 && matches!(target, Target::Remote { fragment: None, .. })
    {
        return Err(EpubError::Package);
    }
    let (chapter, fragment) = selected.ok_or(EpubError::Chapter)?;
    let mut scan = Scan::default();
    let mut xml = Fragments::default();
    files.blocks(&paths[chapter], limits.chapter_bytes, |block, done| {
        xml.feed(block, done, |event| scan.event(&target, fragment, event))
    })?;
    scan.flow.finish()?;
    if scan.pending_space {
        return Err(EpubError::Chapter);
    }
    let (byte, pointer) = scan.found.ok_or(EpubError::Chapter)?;
    Ok(Found {
        position: ReadingPosition {
            chapter: Some(chapter as u32),
            byte_offset: byte as u64,
        },
        pointer,
    })
}

// Only ancestors of the current node are retained. Each parent counts its
// same-name children independently. Decoder block boundaries do not create
// new text nodes.
#[derive(Default)]
struct Level {
    children: Vec<(String, usize)>,
    active: usize,
    text: usize,
    scalar: Option<usize>,
    matched: bool,
}

impl Level {
    fn child(&mut self, name: &str) -> Result<usize> {
        self.scalar = None;
        self.active = match self.children.iter().position(|(n, _)| n == name) {
            Some(i) => i,
            None => {
                if self.children.len() >= 64 || name.len() > MAX_NAME {
                    return Err(EpubError::Limit);
                }
                let mut owned = String::new();
                owned
                    .try_reserve_exact(name.len())
                    .map_err(|_| EpubError::Limit)?;
                owned.push_str(name);
                self.children.try_reserve(1).map_err(|_| EpubError::Limit)?;
                self.children.push((owned, 0));
                self.children.len() - 1
            }
        };
        let count = &mut self.children[self.active].1;
        *count += 1;
        Ok(*count)
    }
}

#[derive(Default)]
struct Scan {
    levels: Vec<Level>,
    flow: Flow,
    output: Output,
    bytes: usize,
    found: Option<(usize, String)>,
    pending_space: bool,
}

impl Scan {
    fn path(&self, fragment: usize, scalar: usize) -> Result<String> {
        let mut path = String::new();
        path.try_reserve_exact(MAX_PATH)
            .map_err(|_| EpubError::Limit)?;
        write!(path, "/body[1]/DocFragment[{fragment}]/body[1]").map_err(|_| EpubError::Limit)?;
        let (leaf, ancestors) = self.levels.split_last().ok_or(EpubError::Chapter)?;
        for parent in ancestors {
            let (name, index) = &parent.children[parent.active];
            if path.len() + name.len() + 13 > MAX_PATH {
                return Err(EpubError::Limit);
            }
            write!(path, "/{name}[{index}]").map_err(|_| EpubError::Limit)?;
        }
        if path.len() + 30 > MAX_PATH {
            return Err(EpubError::Limit);
        }
        write!(path, "/text()[{}].{scalar}", leaf.text).map_err(|_| EpubError::Limit)?;
        Ok(path)
    }

    // Flow delays a single separator space until more text is emitted.
    // It can be a source position only when it actually survived.
    fn feed(&mut self, event: Event<'_, '_>) -> Result<()> {
        self.output.text.clear();
        self.output.headings.clear();
        self.flow.event(&mut self.output, event)?;
        let emitted = &self.output.text;
        if self.pending_space && !emitted.is_empty() {
            if !emitted.starts_with(' ') {
                self.found = None;
            }
            self.pending_space = false;
        }
        self.bytes += emitted.len();
        Ok(())
    }

    fn event(&mut self, target: &Target<'_>, fragment: usize, event: Event<'_, '_>) -> Result<()> {
        let depth = self.levels.len();
        match &event {
            Event::Open(tag) if depth > 0 || tag.name == "body" => {
                if depth == MAX_DEPTH {
                    return Err(EpubError::Limit);
                }
                let matched = if let Some(parent) = self.levels.last_mut() {
                    let ordinal = parent.child(tag.name)?;
                    parent.matched && target.matches(depth - 1, tag.name, ordinal)?
                } else {
                    tag.parent == "html"
                };
                self.levels.try_reserve(1).map_err(|_| EpubError::Limit)?;
                self.levels.push(Level {
                    matched,
                    ..Level::default()
                });
            }
            Event::Close(_) if depth > 0 => {
                self.levels.pop();
            }
            Event::Text(text) if depth > 0 && self.flow.visible() => {
                let leaf = &mut self.levels[depth - 1];
                let start = leaf.scalar.unwrap_or_else(|| {
                    leaf.text += 1;
                    0
                });
                leaf.scalar = Some(start + text.chars().count());
                if leaf.matched && target.matches(depth - 1, "text()", leaf.text)? {
                    for (i, ch) in text.chars().enumerate() {
                        self.feed(Event::Text(ch.encode_utf8(&mut [0; 4])))?;
                        let pending = ch == ' ' && self.output.text.is_empty();
                        if !pending && !self.output.text.ends_with(ch) {
                            continue;
                        }
                        let byte = self.bytes - if pending { 0 } else { ch.len_utf8() };
                        let scalar = start + i;
                        let hit = match target {
                            Target::Local { byte: wanted, .. } => byte == *wanted,
                            Target::Remote { scalar: wanted, .. } => scalar == *wanted,
                        };
                        if hit {
                            if self.found.is_some() {
                                return Err(EpubError::Xml);
                            }
                            self.found = Some((byte, self.path(fragment, scalar)?));
                            self.pending_space = pending;
                        }
                    }
                    return Ok(());
                }
            }
            _ => {}
        }
        self.feed(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Publication;

    const SAMPLE: &[u8] = include_bytes!("../../tests/fixtures/the-tide-clock.epub");

    #[test]
    fn synthetic_text_positions_match_the_actual_epub() {
        let book = Publication::open(SAMPLE).unwrap();
        for row in include_str!("../../../../tools/koreader/synthetic.tsv")
            .lines()
            .skip(1)
        {
            let mut fields = row.split('\t');
            let chapter = fields.next().unwrap().parse().unwrap();
            let byte_offset = fields.next().unwrap().parse().unwrap();
            let pointer = fields.next().unwrap();
            let expected = ReadingPosition {
                chapter: Some(chapter),
                byte_offset,
            };
            assert_eq!(resolve(SAMPLE, pointer), Some(expected), "{pointer}");
            let encoded = encode(SAMPLE, expected).unwrap();
            assert_eq!(resolve(SAMPLE, &encoded), Some(expected), "{encoded}");
            let section = book.open_chapter(chapter as usize).unwrap().unwrap();
            assert!(section.text()[byte_offset as usize..].starts_with(fields.next().unwrap()));
        }
    }
}
