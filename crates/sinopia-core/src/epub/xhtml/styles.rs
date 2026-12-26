//! Inherited, text-preserving publisher styles. Parse only simple inline
//! declarations. No stylesheet loading, selector matching or URL resolution.
use super::{StyleFlags as Flags, spacing};
use crate::epub::xml::{MAX_DEPTH, Tag};
use crate::epub::{EpubError, Result};

// One byte per open, visible element. The XML walker limits nesting even
// for documents that never emit a character.
pub(super) struct Styles {
    parents: [Flags; MAX_DEPTH],
    depth: usize,
    pub current: Flags,
}

impl Default for Styles {
    fn default() -> Self {
        Self {
            parents: [Flags::NONE; MAX_DEPTH],
            depth: 0,
            current: Flags::NONE,
        }
    }
}

impl Styles {
    pub fn open(&mut self, tag: &Tag<'_, '_>) -> Result<()> {
        *self.parents.get_mut(self.depth).ok_or(EpubError::Limit)? = self.current;
        self.depth += 1;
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
        if let Some(style) = tag.attr("style") {
            // Bound the extra work per tag. Ignore complex declarations as a
            // unit to avoid interpreting delimiters inside comments or strings.
            if style.len() <= 4096 && !style.contains(['(', '\'', '"', '/', '\\']) {
                let mut important = Flags::NONE;
                for declaration in style.split(';') {
                    let Some((name, value)) = declaration.split_once(':') else {
                        continue;
                    };
                    let (value, priority) = match value.split_once('!') {
                        Some((v, p)) if p.trim().eq_ignore_ascii_case("important") => (v, true),
                        Some(_) => continue,
                        None => (value, false),
                    };
                    if let Some((mask, setting)) = property(name.trim(), value.trim(), block)
                        && (priority || !important.contains(mask))
                    {
                        flags.set(mask, setting);
                        if priority {
                            important = important.union(mask);
                        }
                    }
                }
            }
        }
        self.current = flags;
        Ok(())
    }

    pub fn close(&mut self) {
        self.depth -= 1;
        self.current = self.parents[self.depth];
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

fn property(name: &str, value: &str, block: bool) -> Option<(Flags, Flags)> {
    let is = |s| value.eq_ignore_ascii_case(s);
    if block && name.eq_ignore_ascii_case("text-align") {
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
