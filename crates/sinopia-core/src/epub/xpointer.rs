//! KOReader EPUB text positions. A fragment counts every spine reference,
//! a chapter counts linear XHTML only, and a text offset counts Unicode
//! scalars within one sibling text node. Never infer a position from a
//! percentage, search for similar prose, or snap to a nearby character.
//!
//! Each synchronous call parses the bounded ZIP index and package, then
//! streams one XHTML resource to EOF (including CRC and sibling checks).
//! Default EPUB limits apply, including 4096 spine references and 8 MiB
//! expanded per chapter. In addition to the shared decoder and metadata,
//! retain at most 64 open levels with 64 distinct child names each (64 bytes
//! per name), one 1 KiB path and the flow's current output. No chapter copy,
//! DOM or per-character index. Child lookup costs at most 64 comparisons
//! per element. Schedule or cancel between calls, outside the display loop.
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
                let n = number(index.strip_suffix(']')?).filter(|&n| n > 0)?;
                (name, Some(n))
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
    let (_, paths) = Epub::metadata_with::<_, true>(&mut files, |event| {
        if let Event::Open(tag) = event {
            if tag.name == "spine" {
                if spine || tag.parent != "package" {
                    return Err(EpubError::Package);
                }
                spine = true;
            }
            if tag.parent == "spine" && tag.name == "itemref" {
                fragments += 1;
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
    if fragments != paths.len()
        || paths.iter().any(|path| !files.contains(path))
        || fragments != 1 && matches!(target, Target::Remote { fragment: None, .. })
    {
        return Err(EpubError::Package);
    }
    let (chapter, fragment) = selected.ok_or(EpubError::Chapter)?;
    let mut scan = Scan::default();
    let mut xml = Fragments::default();
    files.blocks(&paths[fragment - 1], limits.chapter_bytes, |block, done| {
        xml.feed_with::<true>(block, done, |event| scan.event(&target, fragment, event))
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
    node: Option<Text>,
    uncertain_numbering: bool,
    matched: bool,
}

impl Level {
    fn child(&mut self, name: &str) -> Result<usize> {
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

// One logical text node can span many inflater blocks. Wait for its end:
// later whitespace may make the apparent match unsafe, and crengine may
// discard whitespace-only nodes when numbering subsequent siblings.
#[derive(Default)]
struct Text {
    scalars: usize,
    prose: bool,
    drift: bool,
    candidate: Option<(usize, usize)>,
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
        if self.pending_space
            && matches!(&event, Event::Text(s) if s.as_bytes().first().is_some_and(u8::is_ascii_whitespace))
        {
            return Err(EpubError::Xml);
        }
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

    fn finish_text(&mut self, fragment: usize) -> Result<()> {
        let Some(parent) = self.levels.last_mut() else {
            return Ok(());
        };
        let Some(node) = parent.node.take() else {
            return Ok(());
        };
        parent.uncertain_numbering |= !node.prose;
        if let Some((byte, scalar)) = node.candidate {
            if node.drift || parent.uncertain_numbering || self.found.is_some() {
                return Err(EpubError::Xml);
            }
            self.found = Some((byte, self.path(fragment, scalar)?));
        }
        Ok(())
    }

    fn text(&mut self, target: &Target<'_>, text: &str) -> Result<()> {
        let depth = self.levels.len() - 1;
        let leaf = &mut self.levels[depth];
        if text.is_empty() {
            // A comment or processing instruction between elements is
            // harmless. Inside text it may split or merge sibling nodes.
            leaf.uncertain_numbering |= leaf.node.is_some();
            return Ok(());
        }
        if leaf.node.is_none() {
            leaf.text += 1;
        }
        let mut node = leaf.node.take().unwrap_or_default();
        node.prose |= text
            .chars()
            .any(|c| !c.is_ascii_whitespace() && c != '\u{ad}');
        if leaf.matched && target.matches(depth, "text()", leaf.text)? && self.found.is_none() {
            for ch in text.chars() {
                let delayed = ch == ' ' && self.flow.source_space();
                self.feed(Event::Text(ch.encode_utf8(&mut [0; 4])))?;
                // An omitted, merged or replaced scalar invalidates offsets
                // in this node. Never count the generated gap or list bullet.
                if !delayed && !self.output.text.ends_with(ch) || matches!(ch, '\r' | '\n' | '\t') {
                    node.drift = true;
                }
                if !node.drift {
                    let byte = self.bytes - if delayed { 0 } else { ch.len_utf8() };
                    let hit = match target {
                        Target::Local { byte: wanted, .. } => byte == *wanted,
                        Target::Remote { scalar, .. } => node.scalars == *scalar,
                    };
                    if hit {
                        node.candidate = Some((byte, node.scalars));
                        self.pending_space = delayed;
                    }
                }
                node.scalars += 1;
            }
        } else {
            self.feed(Event::Text(text))?;
        }
        self.levels[depth].node = Some(node);
        Ok(())
    }

    fn event(&mut self, target: &Target<'_>, fragment: usize, event: Event<'_, '_>) -> Result<()> {
        let depth = self.levels.len();
        if !matches!(event, Event::Text(_)) {
            self.finish_text(fragment)?;
        }
        match &event {
            Event::Open(tag) if tag.parent.is_empty() != (tag.name == "html") => {
                return Err(EpubError::Xml);
            }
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
                return self.text(target, text);
            }
            _ => {}
        }
        self.feed(event)
    }
}

#[cfg(test)]
mod tests;
