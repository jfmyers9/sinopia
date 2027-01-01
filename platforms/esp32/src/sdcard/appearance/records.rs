//! Independent, checksummed FAT records in Sinopia/appearance. Each has
//! a primary and one previous copy. Ignore unfinished .new files on load.
use super::{Preferences, TextStyle, TypeCatalog, TypeSettings, valid, valid_layout};
use crate::{DEFAULT_SIZE, sdcard::decode_size};
use alloc::{format, string::ToString};
use sinopia_core::{BookId, IndentMode, LayoutOptions};
use sinopia_storage::fat;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

use sinopia_device::typography::{PackedType as Stored, face_id};

// Version 2 fits all fields in the original 64-byte FAT limit, including
// book key, face ID, CRC and newline. Nine one-byte fields use hex pairs,
// followed by one hex flag digit. FF is reserved for an inherited edge.
// The high bit selects Quiet page. Older records leave it clear.
const VERSION: u8 = 2;
// Only use v3 for the two new choices. Older readers can still open
// ordinary v2 preferences. Restrict this encoding to X4 records since
// other devices have their own ranges and use the shared PackedType.
const SPACING_VERSION: u8 = 3;
const FIXED_ZERO: u16 = 97;
const IGNORE_SPACING: u16 = 0x80;
const _: () = assert!(super::MAX_INDENT + 1 == FIXED_ZERO && FIXED_ZERO < IGNORE_SPACING);

fn version(layout: LayoutOptions) -> u8 {
    if layout.ignore_publisher_spacing
        || (layout.indent == 0 && layout.indent_mode == IndentMode::Fixed)
    {
        SPACING_VERSION
    } else {
        VERSION
    }
}

fn encode(mut stored: Stored) -> Option<alloc::string::String> {
    let layout = &mut stored.layout;
    if layout.indent == 0 && layout.indent_mode == IndentMode::Fixed {
        layout.indent = FIXED_ZERO;
    }
    if layout.ignore_publisher_spacing {
        layout.indent |= IGNORE_SPACING;
    }
    stored.encode()
}

fn unpack(payload: &str, v: u8) -> Option<Stored> {
    let mut stored = Stored::decode(payload)?;
    let layout = &mut stored.layout;
    if v == SPACING_VERSION {
        layout.ignore_publisher_spacing = layout.indent & IGNORE_SPACING != 0;
        layout.indent &= !IGNORE_SPACING;
    }
    // Old zero records did not distinguish the default from a user
    // selecting zero. Give them Auto without rewriting the file.
    layout.indent_mode = match layout.indent {
        0 => IndentMode::Auto,
        FIXED_ZERO if v == SPACING_VERSION => {
            layout.indent = 0;
            IndentMode::Fixed
        }
        _ => IndentMode::Fixed,
    };
    (version(*layout) == v).then_some(stored)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Record {
    version: u8,
    book: Option<BookId>,
    // None is a durable reset. Legacy records remain available to older readers.
    value: Option<Stored>,
}

fn legacy(payload: &str) -> Option<Stored> {
    let mut fields = payload.split(' ');
    let id = fields.next()?;
    let style = TextStyle {
        font_size: fields.next()?.parse().ok()?,
        margin: fields.next()?.parse().ok()?,
        line_gap: fields.next()?.parse().ok()?,
    };
    let justified = match fields.next()? {
        "0" => false,
        "1" => true,
        _ => return None,
    };
    if id.len() != 16 || fields.next().is_some() {
        return None;
    }
    Some(Stored {
        face: u64::from_str_radix(id, 16).ok()?,
        style,
        layout: LayoutOptions {
            indent_mode: IndentMode::Auto,
            ..Default::default()
        },
        justified,
        quiet: false,
    })
}

fn decode(text: &str) -> Option<Record> {
    let (fields, crc) = text.strip_suffix('\n')?.rsplit_once(' ')?;
    if crc.len() != 8 || u32::from_str_radix(crc, 16).ok()? != crc32fast::hash(fields.as_bytes()) {
        return None;
    }
    let (version, rest) = fields.split_once(' ')?;
    let version = match version {
        "1" => 1,
        "2" => VERSION,
        "3" => SPACING_VERSION,
        _ => return None,
    };
    let (scope, payload) = rest.split_once(' ')?;
    let book = match scope {
        "global" => None,
        id => Some(BookId::from_key(id)?),
    };
    let value = if payload == "inherit" && book.is_some() && version <= VERSION {
        None
    } else {
        let stored = if version == 1 {
            legacy(payload)?
        } else {
            unpack(payload, version)?
        };
        if !valid(stored.style) || !valid_layout(stored.layout) {
            return None;
        }
        Some(stored)
    };
    Some(Record {
        version,
        book,
        value,
    })
}

fn path(root: &Path, book: Option<BookId>) -> io::Result<PathBuf> {
    let state = root.join("Sinopia");
    let dir = state.join("appearance");
    let path = dir.join(book.map_or_else(|| "global.txt".into(), |id| format!("{id}.txt")));
    // A real FAT volume has no links. Reject aliases on a host-backed card.
    #[cfg(not(target_os = "espidf"))]
    for (item, directory) in [
        (&state, true),
        (&dir, true),
        (&path, false),
        (&path.with_extension("bak"), false),
    ] {
        match item.symlink_metadata() {
            Ok(m) if (directory && m.is_dir()) || (!directory && m.is_file()) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
    Ok(path)
}

fn save(root: &Path, record: Record) -> io::Result<()> {
    let path = path(root, record.book)?;
    if fat::load(&path, decode)? == Some(record) {
        return Ok(());
    }
    let scope = record
        .book
        .map_or_else(|| "global".into(), |id| id.to_string());
    let fields = match record.value {
        Some(value) => {
            let packed = encode(value).ok_or(io::ErrorKind::InvalidInput)?;
            let version = record.version;
            format!("{version} {scope} {packed}")
        }
        None => format!("{VERSION} {scope} inherit"),
    };
    let text = format!("{fields} {:08x}\n", crc32fast::hash(fields.as_bytes()));
    fs::create_dir_all(root.join("Sinopia/appearance"))?;
    fat::save(&path, &text, decode)
}

pub(crate) fn store(
    root: &Path,
    book: Option<BookId>,
    catalog: &dyn TypeCatalog,
    prefs: Preferences,
) -> io::Result<()> {
    let TypeSettings { font, style } = prefs.settings;
    if !valid(style) || !valid_layout(prefs.layout) || font >= catalog.font_count() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let id = face_id(catalog, font).ok_or(io::ErrorKind::InvalidInput)?;
    save(
        root,
        Record {
            version: version(prefs.layout),
            book,
            value: Some(Stored {
                face: id,
                style,
                layout: prefs.layout,
                justified: prefs.justified,
                quiet: prefs.quiet,
            }),
        },
    )
}

pub(crate) fn reset(root: &Path, book: BookId) -> io::Result<()> {
    save(
        root,
        Record {
            version: VERSION,
            book: Some(book),
            value: None,
        },
    )
}

fn read(root: &Path, book: Option<BookId>) -> Option<Record> {
    fat::load(&path(root, book).ok()?, decode)
        .ok()
        .flatten()
        .filter(|r| r.book == book)
}

fn resolve(record: Record, catalog: &dyn TypeCatalog) -> Option<Preferences> {
    let Stored {
        face,
        style,
        layout,
        justified,
        quiet,
    } = record.value?;
    // Missing face: use the primary face without erasing the stored identity.
    let font = (0..catalog.font_count())
        .find(|&i| face_id(catalog, i) == Some(face))
        .unwrap_or(0);
    Some(Preferences {
        settings: TypeSettings { font, style },
        justified,
        quiet,
        layout,
    })
}

pub(crate) fn overrides(root: &Path, id: BookId) -> bool {
    if let Some(record) = read(root, Some(id)) {
        return record.value.is_some();
    }
    legacy_override(root, id, DEFAULT_SIZE).is_some()
}

fn legacy_override(root: &Path, id: BookId, default: u16) -> Option<TypeSettings> {
    let state = root.join("Sinopia");
    let size = fat::load(&state.join(format!("sizes/{id}.txt")), decode_size)
        .ok()
        .flatten();
    let saved = sinopia_device::typography::load(&state, id, size.unwrap_or(default));
    (size.is_some() || saved.font != 0 || saved.style != TextStyle::new(saved.style.font_size))
        .then_some(saved)
}

pub(crate) fn load(
    root: &Path,
    book: Option<BookId>,
    catalog: &dyn TypeCatalog,
    legacy: TypeSettings,
) -> Preferences {
    let state = root.join("Sinopia");
    let mut fallback = legacy;
    if let Some(id) = book {
        if let Some(record) = read(root, book) {
            if let Some(prefs) = resolve(record, catalog) {
                return prefs;
            }
            // Never let the old per-book size leak through a reset.
            let size = fat::load(&state.join("size.txt"), decode_size)
                .ok()
                .flatten()
                .unwrap_or(DEFAULT_SIZE);
            fallback = TypeSettings {
                font: 0,
                style: TextStyle::new(size),
            };
        } else if let Some(settings) = legacy_override(root, id, legacy.style.font_size) {
            return Preferences {
                settings,
                justified: false,
                quiet: false,
                layout: LayoutOptions {
                    indent_mode: IndentMode::Auto,
                    ..Default::default()
                },
            };
        }
    }
    read(root, None)
        .and_then(|r| resolve(r, catalog))
        .unwrap_or(Preferences {
            settings: fallback,
            justified: true,
            quiet: false,
            layout: Preferences::default_layout(),
        })
}
