//! Keep visual breaks separate from the normalized text used by saved
//! positions. A boundary can span several closing and opening tags or
//! decoder fragments. Only its first visible scalar gets extra style bits.
use super::{StyleFlags, styles::Styles};

#[derive(Default)]
pub(super) struct Boundary {
    before: u8,
    indent: Option<u8>,
    breaks: u8,
    prose: bool,
    empty_p: bool,
    flush: bool,
    scene: bool,
}

impl Boundary {
    // Collapse adjacent margins instead of adding the enclosing elements'
    // spacing. Compare mixed units at a nominal 16 px, then preserve the
    // winning value's units until the actual font size is known.
    fn offer(&mut self, value: u8) {
        fn nominal(length: u8) -> u8 {
            if length < 128 { length } else { length - 128 }
        }
        if nominal(value) > nominal(self.before) {
            self.before = value;
        }
    }

    pub fn open(&mut self, name: &str, style: &Styles, previous: bool) {
        self.offer(style.before());
        self.indent = style.indent();
        self.prose = matches!(name, "p" | "div" | "section" | "article");
        self.empty_p = name == "p";
        self.scene |= previous && matches!(name, "section" | "article");
        self.flush |= matches!(name, "pre" | "li" | "dt" | "dd" | "figcaption" | "tr");
    }

    pub fn close(&mut self, name: &str, style: &Styles, previous: bool) {
        self.offer(style.after());
        self.scene |=
            previous && (matches!(name, "section" | "article") || (name == "p" && self.empty_p));
        self.flush |= name == "hr" || super::HEADINGS.contains(&name);
        self.empty_p = false;
        self.indent = None;
        self.prose = false;
    }

    pub fn hard_break(&mut self) {
        self.breaks = self.breaks.saturating_add(1);
    }

    pub fn take(&mut self, gap: usize, previous: bool) -> StyleFlags {
        let b = core::mem::take(self);
        let mut flags = StyleFlags::NONE;
        if previous && (b.scene || b.breaks >= 2) {
            flags = flags.union(StyleFlags::SCENE).union(StyleFlags::FLUSH);
        }
        if b.flush {
            flags = flags.union(StyleFlags::FLUSH);
        }
        // Ordinary <p> elements already have a normalized paragraph
        // separator. Only label prose that would otherwise look like <br>.
        if b.prose && gap == 1 && b.breaks == 0 && previous {
            flags = flags.union(StyleFlags::PROSE);
        }
        if let Some(indent) = b.indent {
            flags.0 |= (u32::from(indent) + 1) << 8;
        }
        flags.0 |= u32::from(b.before) << 16;
        flags
    }
}
