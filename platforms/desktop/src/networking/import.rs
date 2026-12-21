use std::{
    cell::Cell,
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

use sinopia_core::{Publication, ReadAt};
use sinopia_storage::FileReader;

use super::{Error, Operation, copy_body};

pub(super) fn destination(directory: &Path, basename: &str) -> Result<PathBuf, Error> {
    let (stem, extension) = basename.rsplit_once('.').ok_or(Error::UnsafeName)?;
    let reserved = stem.to_ascii_uppercase();
    if stem.is_empty()
        || basename.len() > 120
        || !extension.eq_ignore_ascii_case("epub")
        || stem.trim() != stem
        || !stem
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'_' | b'-'))
        || matches!(reserved.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || reserved
            .strip_prefix("COM")
            .or_else(|| reserved.strip_prefix("LPT"))
            .is_some_and(|suffix| suffix.len() == 1 && suffix.as_bytes()[0].is_ascii_digit())
    {
        return Err(Error::UnsafeName);
    }
    let directory = directory.canonicalize()?;
    if !fs::metadata(&directory)?.is_dir() {
        return Err(io::Error::from(ErrorKind::NotADirectory).into());
    }
    let path = directory.join(basename);
    match path.symlink_metadata() {
        Ok(_) => Err(io::Error::from(ErrorKind::AlreadyExists).into()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(path),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn save(
    body: &mut ureq::Body,
    destination: &Path,
    limit: usize,
    operation: &Operation<'_>,
) -> Result<PathBuf, Error> {
    let directory = destination.parent().ok_or(Error::UnsafeName)?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".sinopia-import-")
        .suffix(".part")
        .tempfile_in(directory)?;
    copy_body(body, temporary.as_file_mut(), limit, operation)?;

    let source = ValidationReader {
        inner: FileReader::from(temporary.as_file().try_clone()?),
        operation,
        read_budget: Cell::new(256 << 20),
        limit_hit: Cell::new(false),
    };
    let valid = validate(&source);
    operation.remaining()?;
    if source.limit_hit.get() {
        return Err(Error::TooLarge);
    }
    valid?;
    temporary.as_file().sync_all()?;
    operation.remaining()?;
    temporary
        .persist_noclobber(destination)
        .map_err(|error| error.error)?;
    Ok(destination.to_path_buf())
}

fn validate(source: &ValidationReader<'_, '_>) -> Result<(), Error> {
    let book = Publication::open(source).map_err(|_| Error::InvalidEpub)?;
    let mut readable = false;
    for index in 0..book.spine().len() {
        source.operation.remaining()?;
        readable |= book
            .open_chapter(index)
            .map_err(|_| Error::InvalidEpub)?
            .is_some();
    }
    if !readable {
        return Err(Error::InvalidEpub);
    }
    Ok(())
}

struct ValidationReader<'a, 'op> {
    inner: FileReader,
    operation: &'a Operation<'op>,
    read_budget: Cell<usize>,
    limit_hit: Cell<bool>,
}

impl ReadAt for &ValidationReader<'_, '_> {
    type Error = io::Error;

    fn size(&self) -> io::Result<u64> {
        self.inner.size()
    }

    fn read_exact_at(&self, at: u64, buffer: &mut [u8]) -> io::Result<()> {
        self.operation.remaining().map_err(io::Error::other)?;
        let Some(remaining) = self.read_budget.get().checked_sub(buffer.len()) else {
            self.limit_hit.set(true);
            return Err(io::Error::other("EPUB validation read budget exceeded"));
        };
        self.read_budget.set(remaining);
        self.inner.read_exact_at(at, buffer)
    }
}
