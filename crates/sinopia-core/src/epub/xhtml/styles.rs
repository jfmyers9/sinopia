//! Inherited, text-preserving publisher styles for reflow.
use super::sheets::Sheet;
use super::{StyleFlags as Flags, spacing};
use crate::epub::xml::{MAX_DEPTH, Tag};
use crate::epub::{EpubError, Result};

use alloc::vec::Vec;
use lengths::Lengths;

mod lengths;

// Keep the enlarged per-element state off the decoder's stack. The XML
// walker limits even an entirely empty subtree to MAX_DEPTH levels.
#[derive(Default)]
pub(super) struct Styles {
    parents: Vec<Parent>,
    pub current: Flags,
    indent: Option<u8>,
    before: u8,
    after: u8,
}

struct Parent {
    flags: Flags,
    indent: Option<u8>,
    before: u8,
    after: u8,
}

#[derive(Default)]
pub(super) struct Cascade {
    ranks: [u8; 4],
    lengths: Lengths,
    length_ranks: [u8; 5],
}

impl Styles {
    pub fn indent(&self) -> Option<u8> {
        self.indent
    }

    pub fn before(&self) -> u8 {
        self.before
    }

    pub fn after(&self) -> u8 {
        self.after
    }

    pub fn open(&mut self, tag: &Tag<'_, '_>, sheet: &Sheet) -> Result<()> {
        if self.parents.len() == MAX_DEPTH {
            return Err(EpubError::Limit);
        }
        self.parents.try_reserve(1).map_err(|_| EpubError::Limit)?;
        self.parents.push(Parent {
            flags: self.current,
            indent: self.indent(),
            before: self.before(),
            after: self.after(),
        });
        let mut flags = self.current;
        let block = matches!(tag.name, "body" | "center") || spacing(tag.name) != 0;
        match tag.name {
            "em" | "i" | "cite" | "dfn" | "var" => flags = flags.union(Flags::ITALIC),
            "strong" | "b" | "th" => flags = flags.union(Flags::BOLD),
            "sup" => flags.set(Flags::SCRIPT, Flags::SUPER),
            "sub" => flags.set(Flags::SCRIPT, Flags::SUB),
            "center" => flags.set(Flags::ALIGN, Flags::CENTER),
            _ => {}
        }
        if block && let Some(align) = tag.attr("align").and_then(alignment) {
            flags.set(Flags::ALIGN, align);
        }
        let mut cascade = Cascade::default();
        sheet.apply(tag, block, &mut flags, &mut cascade);
        if let Some(style) = tag.attr("style")
            && style.len() <= 4096
            && !style.contains(['(', '\'', '"', '/', '\\'])
        {
            Declarations::parse(style).apply(64, block, &mut flags, &mut cascade);
        }
        self.current = flags;
        self.indent = cascade.lengths.indent(self.indent);
        (self.before, self.after) = cascade.lengths.edges();
        Ok(())
    }

    pub fn close(&mut self) {
        let parent = self.parents.pop().expect("balanced XML events");
        self.current = parent.flags;
        self.indent = parent.indent;
        self.before = parent.before;
        self.after = parent.after;
    }
}

/// Each supported property has its own importance, specificity and value.
/// Equal priority replaces a previous declaration in source order.
#[derive(Default, Clone, Copy)]
pub(super) struct Declarations {
    mask: Flags,
    values: Flags,
    important: Flags,
    lengths: Lengths,
}

impl Declarations {
    pub fn parse(style: &str) -> Self {
        let mut parsed = Self::default();
        for declaration in style.split(';') {
            let Some((name, value)) = declaration.split_once(':') else {
                continue;
            };
            let (value, priority) = match value.split_once('!') {
                Some((v, p)) if p.trim().eq_ignore_ascii_case("important") => (v, true),
                Some(_) => continue,
                None => (value, false),
            };
            let (name, value) = (name.trim(), value.trim());
            let Some((mask, setting)) = property(name, value) else {
                parsed.lengths.parse(name, value, priority);
                continue;
            };
            if priority || !parsed.important.contains(mask) {
                parsed.mask = parsed.mask.union(mask);
                parsed.values.set(mask, setting);
                if priority {
                    parsed.important = parsed.important.union(mask);
                }
            }
        }
        parsed
    }

    pub fn bytes(self) -> [u8; 9] {
        let mut bytes = [0; 9];
        bytes[..3].copy_from_slice(&[self.mask.bits(), self.values.bits(), self.important.bits()]);
        bytes[3..].copy_from_slice(&self.lengths.bytes());
        bytes
    }

    pub fn is_empty(self) -> bool {
        self.mask.is_empty() && self.lengths.is_empty()
    }

    pub fn apply(self, specificity: u8, block: bool, flags: &mut Flags, cascade: &mut Cascade) {
        if block {
            self.lengths
                .cascade(specificity, &mut cascade.lengths, &mut cascade.length_ranks);
        }
        let masks = [Flags::BOLD, Flags::ITALIC, Flags::SCRIPT, Flags::ALIGN];
        for (rank, mask) in cascade.ranks.iter_mut().zip(masks) {
            if !self.mask.contains(mask) || (!block && mask == Flags::ALIGN) {
                continue;
            }
            let score = specificity
                | if self.important.contains(mask) {
                    128
                } else {
                    0
                };
            if score >= *rank {
                *rank = score;
                flags.set(mask, self.values.intersection(mask));
            }
        }
    }
}

fn alignment(value: &str) -> Option<Flags> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("center") {
        Some(Flags::CENTER)
    } else if value.eq_ignore_ascii_case("right") || value.eq_ignore_ascii_case("end") {
        Some(Flags::RIGHT)
    } else if ["left", "start", "justify"]
        .iter()
        .any(|s| value.eq_ignore_ascii_case(s))
    {
        // Restore standard prose, respecting the reader's justification choice.
        Some(Flags::NONE)
    } else {
        None
    }
}

fn property(name: &str, value: &str) -> Option<(Flags, Flags)> {
    let is = |s| value.eq_ignore_ascii_case(s);
    if name.eq_ignore_ascii_case("text-align") {
        Some((Flags::ALIGN, alignment(value)?))
    } else if name.eq_ignore_ascii_case("font-weight") {
        let bold = if is("bold") || is("bolder") {
            true
        } else if is("normal") || is("lighter") {
            false
        } else {
            match value.parse::<u16>().ok()? {
                1..=599 => false,
                600..=1000 => true,
                _ => return None,
            }
        };
        Some((Flags::BOLD, if bold { Flags::BOLD } else { Flags::NONE }))
    } else if name.eq_ignore_ascii_case("font-style") {
        let style = if is("italic") || is("oblique") {
            Flags::ITALIC
        } else if is("normal") {
            Flags::NONE
        } else {
            return None;
        };
        Some((Flags::ITALIC, style))
    } else if name.eq_ignore_ascii_case("vertical-align") {
        let script = if is("super") {
            Flags::SUPER
        } else if is("sub") {
            Flags::SUB
        } else if is("baseline") {
            Flags::NONE
        } else {
            return None;
        };
        Some((Flags::SCRIPT, script))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epub::xml::{Event, walk};

    #[test]
    fn style_state_bounded_even_in_deeply_nested_chapters() {
        let html = "<div style='text-indent:1em;margin:1em'>".repeat(MAX_DEPTH)
            + &"</div>".repeat(MAX_DEPTH);
        let mut styles = Styles::default();
        let sheet = Sheet::default();
        walk(&html, |event| {
            match event {
                Event::Open(tag) => {
                    styles.open(&tag, &sheet)?;
                    if styles.parents.len() == MAX_DEPTH {
                        assert!(matches!(styles.open(&tag, &sheet), Err(EpubError::Limit)));
                        // Includes the style parent buffer, excludes the XML
                        // walker, compiled rules, frames and decoder buffers.
                        assert!(styles.parents.capacity() * size_of::<Parent>() <= 1024);
                    }
                }
                Event::Close(_) => styles.close(),
                Event::Text(_) => {}
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(
            (styles.indent(), styles.before(), styles.after()),
            (None, 0, 0)
        );
        assert!(styles.parents.is_empty());
    }
}
