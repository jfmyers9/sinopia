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
        if payload.len() != 35 || !payload.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let face = u64::from_str_radix(&payload[..16], 16).ok()?;
        let mut rest = &payload[16..];
        let mut px = || {
            let (field, tail) = rest.split_at(2);
            rest = tail;
            u16::from_str_radix(field, 16).ok()
        };
        let style = TextStyle {
            font_size: px()?,
            margin: px()?,
            line_gap: px()?,
        };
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
        let Self {
            face,
            style,
            layout,
            justified,
            quiet,
        } = self;
        if [layout.left, layout.right, layout.top, layout.bottom]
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
        let packed = format!(
            "{face:016x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{flags:x}",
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
