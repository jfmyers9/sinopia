//! The manual review owns one open EPUB handle. All comparisons are
//! synchronous on the review worker. Cancellation is checked at each sector.
use super::{MAX_EPUB_BYTES, Snapshot, Source, Stamp, invalid, saved};
use sinopia::networking::Cancellation;
use sinopia_core::{
    BookId, EpubLimits, ProgressStore, Publication, ReadAt, ReadingPosition, location, xpointer,
};
use sinopia_kosync::{Document, Local};
use sinopia_storage::FileProgressStore;
use std::{
    cell::RefCell,
    fs::File,
    hash::{BuildHasher, Hasher, RandomState},
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

pub type Manual = Snapshot<BookFile>;

const SECTOR: usize = 512;

pub struct BookFile {
    file: RefCell<File>,
    len: u64,
    cancel: Cancellation,
    hasher: RandomState,
    revision: u64,
}

impl BookFile {
    fn open(path: &Path, cancel: Cancellation) -> io::Result<(Source, Self)> {
        if cancel.check().is_err() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let stamp = Stamp::read(path)?;
        if stamp.len > MAX_EPUB_BYTES as u64 {
            return Err(invalid("EPUB exceeds the manual review limit"));
        }
        let source = Source {
            path: path.to_owned(),
            stamp,
        };
        let mut book = Self {
            file: RefCell::new(File::open(path)?),
            len: source.stamp.len,
            cancel,
            hasher: RandomState::new(),
            revision: 0,
        };
        book.revision = book.scan(&source)?;
        Ok((source, book))
    }

    pub(super) fn cancelled(&self) -> bool {
        self.cancel.check().is_err()
    }

    fn check(&self) -> io::Result<()> {
        if self.cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Review cancelled",
            ));
        }
        Ok(())
    }

    fn check_identity(&self, source: &Source, file: &File) -> io::Result<()> {
        self.check()?;
        if Stamp::from_metadata(file.metadata()?)? != source.stamp
            || Stamp::read(&source.path)? != source.stamp
        {
            return Err(invalid("EPUB changed during review"));
        }
        Ok(())
    }

    // A KOReader document samples at most 12 KiB. Also cover unsampled
    // changes on volumes with coarse timestamps. This keyed checksum is
    // scoped to one review and never used as identity or authentication.
    fn scan(&self, source: &Source) -> io::Result<u64> {
        let mut file = self.file.borrow_mut();
        self.check_identity(source, &file)?;
        file.rewind()?;
        let mut digest = self.hasher.build_hasher();
        let mut sector = [0; SECTOR];
        let mut left = self.len as usize;
        while left > 0 {
            self.check()?;
            let n = left.min(SECTOR);
            file.read_exact(&mut sector[..n])?;
            digest.write(&sector[..n]);
            left -= n;
        }
        self.check_identity(source, &file)?;
        Ok(digest.finish())
    }

    pub(super) fn matches(&self, source: &Source) -> io::Result<bool> {
        Ok(self.scan(source)? == self.revision)
    }
}

impl ReadAt for BookFile {
    type Error = io::Error;

    fn size(&self) -> io::Result<u64> {
        self.check()?;
        Ok(self.len)
    }

    fn read_exact_at(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        self.check()?;
        if buf.len() > SECTOR
            || at
                .checked_add(buf.len() as u64)
                .is_none_or(|end| end > self.len)
        {
            return Err(invalid("Invalid EPUB read range"));
        }
        let mut file = self.file.borrow_mut();
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(buf)
    }
}

fn limits(fat: bool) -> EpubLimits {
    if fat {
        EpubLimits::embedded()
    } else {
        EpubLimits::default()
    }
}

impl Manual {
    pub fn open(
        path: &Path,
        state: &Path,
        fat: bool,
        modified: u64,
        cancel: Cancellation,
    ) -> io::Result<Self> {
        let (source, epub) = BookFile::open(path, cancel)?;
        let cancelled = || epub.cancelled();
        let publication =
            Publication::with_limits(xpointer::bounded(&epub, &cancelled), limits(fat))
                .map_err(|_| invalid("Invalid EPUB"))?;
        let book = publication.book_id();
        let (save, save_bytes, position) = saved(state, book, fat, path)?;
        let whole_book_fraction = location::fraction(&publication, position)
            .ok_or_else(|| invalid("Invalid EPUB or saved anchor"))?;
        drop(publication);
        let document = Document::fingerprint_at(&epub, cancelled)
            .map_err(|_| invalid("Cannot identify EPUB"))?;
        Ok(Self {
            epub,
            book,
            local: Local {
                document,
                position,
                whole_book_fraction,
                modified,
            },
            source,
            save,
            save_bytes,
            map: None,
            fat,
        })
    }

    pub fn limits(&self) -> EpubLimits {
        limits(self.fat)
    }

    pub fn progress(&self) -> impl ProgressStore<Error = io::Error> + '_ {
        // saved() always appends a canonical filename to the state directory.
        let state = self.save.path.parent().expect("canonical save path");
        let store = if self.fat {
            FileProgressStore::on_fat(state)
        } else {
            FileProgressStore::new(state)
        };
        CheckedStore {
            snapshot: self,
            store,
        }
    }
}

// Revalidation of a passage can itself take time after the second GET.
// Recheck the file, map and saved revision immediately before either write.
// The application must still serialize writers through the actual commit.
struct CheckedStore<'a> {
    snapshot: &'a Manual,
    store: FileProgressStore,
}

impl ProgressStore for CheckedStore<'_> {
    type Error = io::Error;

    fn load(&self, book: BookId) -> io::Result<Option<ReadingPosition>> {
        self.store.load(book)
    }

    fn save(&mut self, book: BookId, position: ReadingPosition) -> io::Result<()> {
        if self.snapshot.book != book
            || !self.snapshot.unchanged()
            || self.snapshot.epub.cancelled()
        {
            return Err(invalid("Review cancelled or input changed"));
        }
        self.store.save(book, position)
    }
}
