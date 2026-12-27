use std::{
    cell::Cell,
    fs,
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    rc::Rc,
};

use sinopia_core::{Input, Publication, ReadAt, TextReader, TextStyle, View};
use sinopia_reader::Limits;
use sinopia_storage::FileReader;

use super::{Error, Operation, copy_body, opds::ImportTarget};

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
    target: ImportTarget,
    operation: &Operation<'_>,
) -> Result<PathBuf, Error> {
    let directory = destination.parent().ok_or(Error::UnsafeName)?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".sinopia-import-")
        .suffix(".part")
        .tempfile_in(directory)?;
    copy_body(body, limit, operation, |chunk| {
        temporary
            .as_file_mut()
            .write_all(chunk)
            .map_err(Error::from)
    })?;

    let source = ValidationReader {
        inner: FileReader::from(temporary.as_file().try_clone()?),
        operation,
        read_budget: Cell::new(256 << 20),
        limit_hit: Cell::new(false),
    };
    let valid = match target {
        ImportTarget::Desktop => validate(&source),
        ImportTarget::Device => validate_device(&source),
    };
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
    // The GUI also reads standalone diagrams in XHTML. Require an actual
    // packaged image or passive vector on its first readable page. The
    // separate embedded-device check still requires visible text.
    #[cfg(feature = "window")]
    if !readable {
        source.operation.remaining()?;
        let frame = Limits::embedded()
            .frame(480, 800)
            .map_err(|_| Error::InvalidEpub)?;
        let book = Rc::new(book.with_illustrations());
        let reader = TextReader::from_publication(
            book.clone(),
            0,
            sinopia_fonts::SERIF,
            &frame,
            TextStyle::new(24),
        )
        .map_err(|_| Error::InvalidEpub)?;
        readable = reader.figures().iter().any(|figure| {
            figure.data(&book, 4 << 20).is_some_and(|bytes| {
                bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                    || bytes.starts_with(&[0xff, 0xd8, 0xff])
                    || (bytes.len() <= 256 * 1024
                        && std::str::from_utf8(&bytes)
                            .ok()
                            .and_then(|s| {
                                roxmltree::Document::parse_with_options(
                                    s,
                                    roxmltree::ParsingOptions {
                                        nodes_limit: 4096,
                                        ..Default::default()
                                    },
                                )
                                .ok()
                            })
                            .is_some_and(|doc| doc.root_element().has_tag_name("svg")))
            })
        });
    }
    if !readable {
        return Err(Error::InvalidEpub);
    }
    Ok(())
}

fn validate_device(source: &ValidationReader<'_, '_>) -> Result<(), Error> {
    const SERIF: &[u8] = sinopia_fonts::SERIF;
    const SANS: &[u8] = sinopia_fonts::SANS;
    let limits = Limits::embedded();
    let book =
        Publication::with_limits(source, limits.epub).map_err(|_| Error::DeviceIncompatible)?;
    let book = Rc::new(book);
    source.operation.remaining()?;
    let mut frame = limits
        .frame(480, 800)
        .map_err(|_| Error::DeviceIncompatible)?;
    let mut first_page = |font: &'static [u8]| {
        source.operation.remaining()?;
        let reader =
            TextReader::from_publication(book.clone(), 0, font, &frame, TextStyle::new(24))
                .map_err(|_| Error::DeviceIncompatible)?;
        source.operation.remaining()?;
        reader.render(&mut frame);
        if reader.page_text().trim().is_empty() || frame.pixels().iter().all(|&byte| byte == 255) {
            return Err(Error::DeviceIncompatible);
        }
        Ok(reader)
    };
    // Each render clears the same frame. Keep only the default face's
    // reader for the remaining pages, with one shared archive read budget.
    drop(first_page(SANS)?);
    let mut reader = first_page(SERIF)?;
    drop(frame);

    // Finish decoding every linear item, including CRC checks. Collecting
    // whole chapters here would reject streamable items larger than 64 KiB.
    loop {
        source.operation.remaining()?;
        if !reader
            .try_turn(Input::Next)
            .map_err(|_| Error::DeviceIncompatible)?
        {
            return Ok(());
        }
    }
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
