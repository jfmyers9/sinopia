//! Shared FAT representation for X4 and Paperwhite. A stable face key,
//! nine hex bytes (FF inherits an edge) and one flag digit fit alongside
//! a version, book ID and checksum in the 64-byte record limit.
use sinopia_core::{LayoutOptions, TextStyle};

const INHERIT: u16 = 255;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PackedType {
    pub face: u64,
    pub style: TextStyle,
    pub layout: LayoutOptions,
    pub justified: bool,
    pub quiet: bool,
}

impl PackedType {
    pub fn decode(payload: &str) -> Option<Self> {
        Self::read(payload, false)
    }

    // Built-in face indices need only one bit. Version 3 trades six hex
    // digits of the face key for 16-bit size, margin and gap.
    pub(super) fn read(payload: &str, wide: bool) -> Option<Self> {
        if payload.len() != 35 || !payload.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let (key, mut rest) = payload.split_at(if wide { 10 } else { 16 });
        let face = u64::from_str_radix(key, 16).ok()?;
        let mut read = |digits| {
            let (field, tail) = rest.split_at(digits);
            rest = tail;
            u16::from_str_radix(field, 16).ok()
        };
        let n = if wide { 4 } else { 2 };
        let style = TextStyle {
            font_size: read(n)?,
            margin: read(n)?,
            line_gap: read(n)?,
        };
        if style.font_size == 0 {
            return None;
        }
        let mut px = || read(2);
        let edge = |n| (n != INHERIT).then_some(n);
        let flags = u8::from_str_radix(&payload[34..], 16).ok()?;
        let layout = LayoutOptions {
            left: edge(px()?),
            right: edge(px()?),
            top: edge(px()?),
            bottom: edge(px()?),
            paragraph_gap: px()?,
            indent: px()?,
            bold: flags & 2 != 0,
            hyphenate: flags & 4 != 0,
            ..Default::default()
        };
        Some(Self {
            face,
            style,
            layout,
            justified: flags & 1 != 0,
            quiet: flags & 8 != 0,
        })
    }

    pub fn encode(self) -> Option<String> {
        self.write(false)
    }

    pub(super) fn write(self, wide: bool) -> Option<String> {
        let Self {
            face,
            style,
            layout,
            justified,
            quiet,
        } = self;
        if style.font_size == 0
            || [layout.left, layout.right, layout.top, layout.bottom]
                .into_iter()
                .flatten()
                .any(|px| px >= INHERIT)
        {
            return None;
        }
        let flags = u8::from(justified)
            | (u8::from(layout.bold) << 1)
            | (u8::from(layout.hyphenate) << 2)
            | (u8::from(quiet) << 3);
        let (key, n) = if wide { (10, 4) } else { (16, 2) };
        let packed = format!(
            "{face:0key$x}{:0n$x}{:0n$x}{:0n$x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{flags:x}",
            style.font_size,
            style.margin,
            style.line_gap,
            layout.left.unwrap_or(INHERIT),
            layout.right.unwrap_or(INHERIT),
            layout.top.unwrap_or(INHERIT),
            layout.bottom.unwrap_or(INHERIT),
            layout.paragraph_gap,
            layout.indent
        );
        (packed.len() == 35).then_some(packed)
    }
}

#[test]
fn zero_size_is_not_an_applicable_typeface() {
    let mut packed = PackedType::decode("00000000000000001c1507ffffffff00007").unwrap();
    packed.style.font_size = 0;
    assert_eq!(packed.encode(), None);
    assert!(PackedType::decode("0000000000000000001507ffffffff00007").is_none());
}
