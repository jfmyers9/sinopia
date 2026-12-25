//! Independent, checksummed FAT records in Sinopia/appearance. Each has
//! a primary and one previous copy. Ignore unfinished .new files on load.
use super::{Preferences, TextStyle, TypeCatalog, TypeSettings, valid};
use crate::{DEFAULT_SIZE, sdcard::decode_size};
use alloc::{format, string::ToString};
use sinopia_core::BookId;
use sinopia_storage::fat;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

// Temporary until the device catalog supplies its stable face IDs.
fn face_id(catalog: &dyn TypeCatalog, index: usize) -> Option<u64> {
    let bytes = catalog.font_bytes(index)?;
    Some(bytes.iter().fold(0xcbf29ce484222325u64, |id, b| {
        (id ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    }))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Record {
    book: Option<BookId>,
    // None is a durable reset. Legacy records remain available to older readers.
    value: Option<(u64, TextStyle, bool)>,
}

fn decode(text: &str) -> Option<Record> {
    let (fields, crc) = text.strip_suffix('\n')?.rsplit_once(' ')?;
    if crc.len() != 8 || u32::from_str_radix(crc, 16).ok()? != crc32fast::hash(fields.as_bytes()) {
        return None;
    }
    let mut parts = fields.strip_prefix("1 ")?.split(' ');
    let book = match parts.next()? {
        "global" => None,
        id => Some(BookId::from_key(id)?),
    };
    let value = match parts.next()? {
        "inherit" if book.is_some() => None,
        id if id.len() == 16 => {
            let style = TextStyle {
                font_size: parts.next()?.parse().ok()?,
                margin: parts.next()?.parse().ok()?,
                line_gap: parts.next()?.parse().ok()?,
            };
            let justified = match parts.next()? {
                "0" => false,
                "1" => true,
                _ => return None,
            };
            if !valid(style) {
                return None;
            }
            Some((u64::from_str_radix(id, 16).ok()?, style, justified))
        }
        _ => return None,
    };
    parts.next().is_none().then_some(Record { book, value })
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
        Some((id, style, justified)) => format!(
            "1 {scope} {id:016x} {} {} {} {}",
            style.font_size,
            style.margin,
            style.line_gap,
            u8::from(justified)
        ),
        None => format!("1 {scope} inherit"),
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
    if !valid(style) || font >= catalog.font_count() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let id = face_id(catalog, font).ok_or(io::ErrorKind::InvalidInput)?;
    save(
        root,
        Record {
            book,
            value: Some((id, style, prefs.justified)),
        },
    )
}

pub(crate) fn reset(root: &Path, book: BookId) -> io::Result<()> {
    save(
        root,
        Record {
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
    let (id, style, justified) = record.value?;
    // Missing face: use the primary face without erasing the stored identity.
    let font = (0..catalog.font_count())
        .find(|&i| face_id(catalog, i) == Some(id))
        .unwrap_or(0);
    Some(Preferences {
        settings: TypeSettings { font, style },
        justified,
    })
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
        } else {
            let size = fat::load(&state.join(format!("sizes/{id}.txt")), decode_size)
                .ok()
                .flatten();
            let saved = sinopia_device::typography::load(
                &state,
                id,
                size.unwrap_or(legacy.style.font_size),
            );
            if size.is_some()
                || saved.font != 0
                || saved.style != TextStyle::new(saved.style.font_size)
            {
                return Preferences {
                    settings: saved,
                    justified: false,
                };
            }
        }
    }
    read(root, None)
        .and_then(|r| resolve(r, catalog))
        .unwrap_or(Preferences {
            settings: fallback,
            justified: false,
        })
}
