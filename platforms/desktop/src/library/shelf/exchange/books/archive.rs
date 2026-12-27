//! Same embedded limits, first-page checks and page budget as device staging.
//! Validate one archive at a time. Identity alone cannot prove that every
//! chapter decodes or that two copies have the same bytes for KOReader.
use super::{BookId, Budget, ErrorKind, File, Path, io};
use crate::library::artwork;
use sinopia_core::{Input, Publication, ReadAt, TextReader, TextStyle, View};
use sinopia_device::x4_cover;
use sinopia_reader::Limits;
use sinopia_storage::FileReader;
use std::{
    cell::Cell,
    hash::{BuildHasher, Hasher},
    io::{Read, Write},
    rc::Rc,
};

const MAX_BYTES: u64 = 64 << 20;
const READ_BUDGET: usize = 128 << 20;
const PAGE_LIMIT: usize = 16_384;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Archive {
    pub id: BookId,
    len: u64,
    checksum: u64,
}

struct Source<'a> {
    file: FileReader,
    budget: &'a Budget<'a>,
    left: Cell<Option<usize>>,
}

impl ReadAt for &Source<'_> {
    type Error = io::Error;

    fn size(&self) -> io::Result<u64> {
        self.file.size()
    }

    fn read_exact_at(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        self.budget.charge(buf.len())?;
        let left = self.left.get().and_then(|n| n.checked_sub(buf.len()));
        self.left.set(left);
        left.ok_or(ErrorKind::FileTooLarge)?;
        self.file.read_exact_at(at, buf)
    }
}

fn with_book<T>(
    file: &File,
    budget: &Budget<'_>,
    inspect: impl FnOnce(Rc<Publication<'_>>) -> io::Result<T>,
) -> io::Result<T> {
    let source = Source {
        file: FileReader::from(file.try_clone()?),
        budget,
        left: Cell::new(Some(READ_BUDGET)),
    };
    let book = Publication::with_limits(&source, Limits::embedded().epub)
        .map_err(|_| io::Error::from(ErrorKind::InvalidData))?;
    let result = inspect(Rc::new(book))?;
    // Optional resources may tolerate a failed archive read.
    source.left.get().ok_or(ErrorKind::FileTooLarge)?;
    budget.check()?;
    Ok(result)
}

fn identify(
    book: Rc<Publication<'_>>,
    verify: bool,
    budget: &Budget<'_>,
    title: Option<&mut String>,
) -> io::Result<BookId> {
    let invalid = |_| io::Error::from(ErrorKind::InvalidData);
    if let Some(title) = title {
        title.try_reserve_exact(320).map_err(io::Error::other)?;
        title.extend(book.title().chars().filter(|ch| !ch.is_control()).take(80));
    }
    if verify {
        let mut frame = Limits::embedded()
            .frame(480, 800)
            .map_err(io::Error::other)?;
        let mut first = |font: &'static [u8]| {
            budget.check()?;
            let reader =
                TextReader::from_publication(book.clone(), 0, font, &frame, TextStyle::new(24))
                    .map_err(invalid)?;
            reader.render(&mut frame);
            if reader.page_text().trim().is_empty() || frame.pixels().iter().all(|&b| b == 255) {
                return Err(io::Error::from(ErrorKind::InvalidData));
            }
            Ok(reader)
        };
        drop(first(sinopia_fonts::SANS)?);
        let mut reader = first(sinopia_fonts::SERIF)?;
        drop(frame);
        for page in 1..=PAGE_LIMIT {
            budget.check()?;
            if !reader.try_turn(Input::Next).map_err(invalid)? {
                break;
            }
            if page == PAGE_LIMIT {
                return Err(ErrorKind::FileTooLarge.into());
            }
        }
    }
    Ok(book.book_id())
}

fn open(path: &Path) -> io::Result<File> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(file)
}

fn copy(mut file: &File, mut out: impl Write, budget: &Budget<'_>) -> io::Result<(u64, u64)> {
    let len = file.metadata()?.len();
    if len > MAX_BYTES {
        return Err(ErrorKind::FileTooLarge.into());
    }
    let mut remaining = len;
    let mut buf = [0; 32 * 1024];
    let mut hash = budget.seed.build_hasher();
    while remaining > 0 {
        let n = remaining.min(buf.len() as u64) as usize;
        budget.charge(n)?;
        file.read_exact(&mut buf[..n])?;
        hash.write(&buf[..n]);
        out.write_all(&buf[..n])?;
        remaining -= n as u64;
    }
    if file.read(&mut [0])? != 0 {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok((len, hash.finish()))
}

fn temporary(dir: &Path) -> io::Result<tempfile::NamedTempFile> {
    tempfile::Builder::new()
        .prefix(".sinopia-")
        .suffix(".part")
        .tempfile_in(dir)
}

pub(super) struct Staged {
    epub: tempfile::NamedTempFile,
    cover: Option<(String, tempfile::NamedTempFile)>,
}

impl Staged {
    pub(super) fn publish(self, target: &Path) -> io::Result<()> {
        self.epub.reopen()?;
        if let Some((name, cover)) = self.cover {
            cover.reopen()?;
            // Publish the disposable cache first. If the final rename
            // fails, only a book with the matching artwork can use it.
            cover
                .persist(target.with_file_name(name))
                .map_err(|e| e.error)?;
        }
        self.epub.persist_noclobber(target).map_err(|e| e.error)?;
        Ok(())
    }
}

impl Archive {
    pub(super) fn inspect(
        path: &Path,
        verify: bool,
        budget: &Budget<'_>,
        title: Option<&mut String>,
    ) -> io::Result<Self> {
        let file = open(path)?;
        let (len, checksum) = copy(&file, io::sink(), budget)?;
        let id = with_book(&file, budget, |book| identify(book, verify, budget, title))?;
        Ok(Self { id, len, checksum })
    }

    pub(super) fn stage(
        &self,
        path: &Path,
        dir: &Path,
        budget: &Budget<'_>,
        prepare_cover: bool,
    ) -> io::Result<Staged> {
        let source = open(path)?;
        let mut epub = temporary(dir)?;
        if copy(&source, &mut epub, budget)? != (self.len, self.checksum) {
            return Err(ErrorKind::InvalidData.into());
        }
        epub.as_file().sync_all()?;
        // Validate the staged file independently. No partially copied or
        // changed EPUB can be published as the reviewed title.
        let cover = with_book(epub.as_file(), budget, |book| {
            if identify(book.clone(), true, budget, None)? != self.id {
                return Err(ErrorKind::InvalidData.into());
            }
            if prepare_cover
                && let Some(name) = x4_cover::filename(&book)
                && let Some(png) = artwork::prepare_x4_cover(&book, || budget.check())?
            {
                let mut temp = temporary(dir)?;
                temp.write_all(&png)?;
                temp.as_file().sync_all()?;
                return Ok(Some((name, temp)));
            }
            Ok(None)
        })?;
        Ok(Staged { epub, cover })
    }
}
