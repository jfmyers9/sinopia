//! Small, replaceable FAT hints. Never use a stored path or trust a
//! filename to identify the publication when opening the local copy.
use super::super::download_dir;
use crate::x4::connect::{Form, parse_origin, parse_tailnet};
use alloc::format;
use sinopia_core::{BookId, Publication};
use sinopia_reader::Limits;
use sinopia_storage::{ReadSeekReader, fat};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

// Direct mapped. A slot collision evicts a hint, never aliases its book.
// Only the fingerprint, canonical local ID, file length and CRC reach SD.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Acquisition(u64);

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

impl Acquisition {
    /// BookOrbit's stable acquisition route also works for Atom entries
    /// without an id. Unknown query parameters may select another edition.
    /// Never index those links, signed URLs, titles, or account fields.
    pub fn new(form: &Form, path: &str) -> Option<Self> {
        let origin = form.fields().2;
        let (_, host, port) = if form.uses_tailnet() {
            parse_tailnet(origin)?
        } else {
            parse_origin(origin)?
        };
        let (route, query) = path.split_once('?').unwrap_or((path, ""));
        let book = route
            .strip_prefix("/api/v1/opds/")?
            .strip_suffix("/download")?;
        if !identifier(book) {
            return None;
        }
        let (mut file, mut variant) = ("", "");
        for pair in query.split_terminator('&') {
            let (name, value) = pair.split_once('=')?;
            if !identifier(value) {
                return None;
            }
            match name {
                "fileId" if file.is_empty() => file = value,
                "variant" if variant.is_empty() => variant = value,
                _ => return None,
            }
        }
        // Stable FNV-1a lookup tag, not a security or integrity check.
        let mut hash = 0xcbf29ce484222325u64;
        let mut add = |b: u8| hash = (hash ^ u64::from(b)).wrapping_mul(0x100000001b3);
        add(u8::from(form.uses_tailnet()));
        port.to_be_bytes().into_iter().for_each(&mut add);
        host.bytes().for_each(|b| add(b.to_ascii_lowercase()));
        for field in [book, file, variant] {
            add(0);
            field.bytes().for_each(&mut add);
        }
        Some(Self(hash))
    }

    fn slot(self, books: &Path, create: bool) -> io::Result<PathBuf> {
        let dir = books.with_file_name("OPDS");
        if create
            && let Err(e) = fs::create_dir(&dir)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e);
        }
        if !metadata(&dir)?.is_dir() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let path = dir.join(format!("{:03x}.idx", self.0 & 0xfff));
        #[cfg(not(target_os = "espidf"))]
        for ext in ["idx", "bak", "new"] {
            match metadata(&path.with_extension(ext)) {
                Ok(m) if !regular(&m) => return Err(io::ErrorKind::InvalidData.into()),
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => (),
            }
        }
        Ok(path)
    }

    pub(super) fn record(self, root: &Path, id: BookId, duplicate: bool) -> io::Result<()> {
        let (path, size) = local(root, id).ok_or(io::ErrorKind::InvalidData)?;
        if duplicate {
            // A previous import (including one made before indexing) or
            // a name collision. Never bless an unrelated file.
            let source = ReadSeekReader::new(fs::File::open(&path)?);
            let book = Publication::with_limits(source, Limits::embedded().epub)
                .map_err(|_| io::ErrorKind::InvalidData)?;
            if book.book_id() != id {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        let slot = self.slot(path.parent().unwrap(), true)?;
        if fat::load(&slot, decode)? == Some((self, id, size)) {
            return Ok(());
        }
        let fields = format!("1 {:016x} {id} {size:08x}", self.0);
        let line = format!("{fields} {:08x}", crc32fast::hash(fields.as_bytes()));
        fat::save(&slot, &line, decode)
    }

    pub(crate) fn lookup(self, root: &Path) -> Option<BookId> {
        let books = download_dir(root, false).ok()??;
        let slot = self.slot(&books, false).ok()?;
        let (key, id, size) = fat::load(&slot, decode).ok()??;
        (key == self && local(root, id)?.1 == size).then_some(id)
    }
}

fn decode(line: &str) -> Option<(Acquisition, BookId, u64)> {
    let (fields, crc) = line.rsplit_once(' ')?;
    if crc.len() != 8 || u32::from_str_radix(crc, 16).ok()? != crc32fast::hash(fields.as_bytes()) {
        return None;
    }
    let mut parts = fields.split(' ');
    if parts.next()? != "1" {
        return None;
    }
    let key = parts.next()?;
    let id = BookId::from_key(parts.next()?)?;
    let size = parts.next()?;
    if key.len() != 16 || size.len() != 8 || parts.next().is_some() {
        return None;
    }
    Some((
        Acquisition(u64::from_str_radix(key, 16).ok()?),
        id,
        u64::from_str_radix(size, 16).ok()?,
    ))
}

fn metadata(path: &Path) -> io::Result<fs::Metadata> {
    #[cfg(target_os = "espidf")]
    return path.metadata();
    #[cfg(not(target_os = "espidf"))]
    path.symlink_metadata()
}

fn regular(m: &fs::Metadata) -> bool {
    #[cfg(all(unix, not(target_os = "espidf")))]
    if std::os::unix::fs::MetadataExt::nlink(m) != 1 {
        return false;
    }
    m.is_file()
}

pub(super) fn local(root: &Path, id: BookId) -> Option<(PathBuf, u64)> {
    let path = download_dir(root, false).ok()??.join(format!("{id}.epub"));
    let m = metadata(&path).ok()?;
    (regular(&m) && (1..=super::Download::MAX_BYTES as u64).contains(&m.len()))
        .then_some((path, m.len()))
}
