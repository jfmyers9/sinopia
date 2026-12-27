//! One user-confirmed copy on a worker. Check direct children only, without
//! retaining a directory listing. Compare two 32 KiB blocks at a time. The
//! reader's text ID requires a single bounded UTF-8 buffer. EPUBs need only
//! one metadata decoder. No changes to the source, progress or reading view.
use sinopia_core::{BookId, Publication, ReadAt};
use sinopia_storage::{FileReader, library::Folder};
use std::{
    cell::Cell,
    fs::{self, File, Metadata},
    io::{self, ErrorKind, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

const MAX_BYTES: u64 = 64 << 20;
const MAX_READS: u64 = 2 << 30;
const BLOCK: usize = 32 * 1024;

/// Shared by one copy worker and the native menu. Only the worker touches
/// files. A late cancel after publication still reports the completed copy.
#[derive(Default)]
pub(crate) struct Progress {
    checked: AtomicUsize,
    cancelled: AtomicBool,
}

impl Progress {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    fn check(&self) -> io::Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(io::Error::other("Cancelled"));
        }
        Ok(())
    }

    pub fn label(&self) -> String {
        if self.cancelled.load(Ordering::Relaxed) {
            return "Cancelling library copy…".into();
        }
        match self.checked.load(Ordering::Relaxed) {
            0 | 1 => "Adding book to library…".into(),
            n => format!("Adding book · {n} entries checked"),
        }
    }

    pub fn run(
        &self,
        source: &Path,
        expected: BookId,
        root: &Path,
    ) -> Result<Option<PathBuf>, String> {
        match copy(source, expected, root, self) {
            Ok(path) => Ok(Some(path)),
            Err(_) if self.cancelled.load(Ordering::Relaxed) => Ok(None),
            Err(error) => Err(format!("Cannot add book. {error}")),
        }
    }
}

fn full() -> io::Error {
    io::Error::other(
        "The library can watch up to 16,384 EPUB and TXT files. Move some books out of the library before adding this one.",
    )
}

fn open(path: &Path) -> io::Result<File> {
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::other("Choose a regular EPUB or text file"));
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
        return Err(io::Error::other("Book changed. Reopen it and try again"));
    }
    Ok(file)
}

fn unchanged(path: &Path, previous: &Metadata) -> io::Result<()> {
    let current = path.symlink_metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (current.dev(), current.ino()) != (previous.dev(), previous.ino()) {
            return Err(io::Error::other("File or folder replaced. Try again"));
        }
    }
    if current.file_type() != previous.file_type()
        || (current.is_file()
            && (current.len() != previous.len() || current.modified()? != previous.modified()?))
    {
        return Err(io::Error::other("Book changed. Reopen it and try again"));
    }
    Ok(())
}

// A malformed neighbor may be skipped, but exhausting the comparison budget
// must stop the import even if reading optional navigation hid the I/O error.
struct Budget<'a> {
    bytes: Cell<Option<u64>>,
    progress: &'a Progress,
}

impl Budget<'_> {
    fn charge(&self, n: usize) -> io::Result<()> {
        self.progress.check()?;
        self.bytes
            .set(self.bytes.get().and_then(|v| v.checked_sub(n as u64)));
        self.bytes
            .get()
            .ok_or_else(|| io::Error::other(
                "Reached the 2 GiB read limit for duplicate checks. Move some books out of the main folder and retry.",
            ))?;
        Ok(())
    }

    fn epub(&self, file: &File) -> io::Result<Option<BookId>> {
        struct Source<'a>(FileReader, &'a Budget<'a>);
        impl ReadAt for Source<'_> {
            type Error = io::Error;
            fn size(&self) -> io::Result<u64> {
                self.0.size()
            }
            fn read_exact_at(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
                self.1.charge(buf.len())?;
                self.0.read_exact_at(at, buf)
            }
        }
        let id = Publication::open(Source(FileReader::from(file.try_clone()?), self))
            .ok()
            .map(|book| book.book_id());
        self.charge(0)?;
        Ok(id)
    }

    fn identical(&self, mut a: &File, mut b: &File, mut len: u64) -> io::Result<bool> {
        let mut left = [0; BLOCK];
        let mut right = [0; BLOCK];
        a.rewind()?;
        b.rewind()?;
        while len > 0 {
            let n = len.min(left.len() as u64) as usize;
            self.charge(n * 2)?;
            a.read_exact(&mut left[..n])?;
            b.read_exact(&mut right[..n])?;
            if left[..n] != right[..n] {
                return Ok(false);
            }
            len -= n as u64;
        }
        Ok(true)
    }
}

fn text_id(mut file: &File, len: usize, progress: &Progress) -> io::Result<BookId> {
    let mut buf = Vec::new();
    buf.try_reserve_exact(len).map_err(io::Error::other)?;
    buf.resize(len, 0);
    for block in buf.chunks_mut(BLOCK) {
        progress.check()?;
        file.read_exact(block)?;
    }
    progress.check()?;
    let text = std::str::from_utf8(&buf).map_err(|_| io::Error::other("Expected UTF-8 text"))?;
    Ok(BookId::for_text(text))
}

#[cfg(test)]
pub(crate) fn copy_book(source: &Path, expected: BookId, root: &Path) -> Result<PathBuf, String> {
    Progress::default()
        .run(source, expected, root)
        .map(Option::unwrap)
}

fn copy(source: &Path, expected: BookId, root: &Path, progress: &Progress) -> io::Result<PathBuf> {
    progress.check()?;
    let ext = source.extension().unwrap_or_default();
    let epub = ext.eq_ignore_ascii_case("epub");
    if !epub && !ext.eq_ignore_ascii_case("txt") {
        return Err(io::Error::other("Choose an EPUB or TXT file"));
    }
    let directory = root.symlink_metadata()?;
    if !directory.is_dir() {
        return Err(io::Error::other("Choose a library folder"));
    }
    let mut original = open(source)?;
    let info = original.metadata()?;
    let len = info.len();
    if len > MAX_BYTES {
        return Err(io::Error::other("Books must be 64 MiB or smaller"));
    }
    let budget = Budget {
        bytes: Cell::new(Some(MAX_READS)),
        progress,
    };
    let id = if epub {
        budget.epub(&original)?
    } else {
        Some(text_id(&original, len as usize, progress)?)
    };
    if id != Some(expected) {
        return Err(io::Error::other("Book changed. Reopen it and try again"));
    }
    let name = source.file_name().ok_or(ErrorKind::InvalidInput)?;
    let hidden = name.as_encoded_bytes().starts_with(b".");
    if !hidden && source.parent() == Some(root) {
        unchanged(source, &info)?;
        unchanged(root, &directory)?;
        return Ok(source.to_owned());
    }
    let mut conflict = false;
    // Match the folder watcher's unit, including hidden books and both
    // formats. Never spend a slot on an unrelated file, link or directory.
    // Additional watched roots and recursive folders are checked on rescan.
    let mut available = Folder::MAX_FILES;
    for (index, entry) in fs::read_dir(root)?.enumerate() {
        progress.check()?;
        progress.checked.store(index + 1, Ordering::Relaxed);
        let entry = entry?;
        let path = entry.path();
        let Some(kind) = path.extension() else {
            continue;
        };
        if !(kind.eq_ignore_ascii_case("epub") || kind.eq_ignore_ascii_case("txt"))
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        available = available.checked_sub(1).ok_or_else(full)?;
        if !kind.eq_ignore_ascii_case(ext) || entry.file_name().as_encoded_bytes().starts_with(b".")
        {
            continue;
        }
        let file = open(&path)?;
        let candidate = file.metadata()?;
        if epub && budget.epub(&file)? != Some(expected) {
            continue;
        }
        if candidate.len() == len && budget.identical(&original, &file, len)? {
            unchanged(&path, &candidate)?;
            unchanged(source, &info)?;
            unchanged(root, &directory)?;
            return Ok(path);
        }
        // Two EPUBs can share the reading key but have different archive
        // bytes. Never substitute a different copy for KOReader sync.
        conflict |= epub;
    }
    if conflict {
        return Err(io::Error::other(
            "This edition has a different copy in the library",
        ));
    }

    // At capacity an existing byte-identical copy is still reusable.
    if available == 0 {
        return Err(full());
    }
    unchanged(root, &directory)?;
    let mut stage = tempfile::Builder::new()
        .prefix(".sinopia-")
        .suffix(".part")
        .tempfile_in(root)?;
    original.rewind()?;
    let mut block = [0; BLOCK];
    let mut remaining = len as usize;
    while remaining != 0 {
        progress.check()?;
        let n = remaining.min(BLOCK);
        original.read_exact(&mut block[..n])?;
        stage.write_all(&block[..n])?;
        remaining -= n;
    }
    progress.check()?;
    stage.as_file().sync_all()?;
    if !budget.identical(&original, stage.as_file(), len)? {
        return Err(io::Error::other("Copy failed verification"));
    }
    let mut target = root.join(name);
    let occupied = match target.symlink_metadata() {
        Ok(_) => true,
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    if occupied || hidden {
        let suffix = if epub { "epub" } else { "txt" };
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        let stem = stem
            .trim_start_matches('.')
            .chars()
            .take(48)
            .collect::<String>();
        target = root.join(format!("{stem} ({expected}).{suffix}"));
    }
    unchanged(source, &info)?;
    unchanged(root, &directory)?;
    stage.reopen()?;
    progress.check()?;
    stage.persist_noclobber(&target).map_err(|e| e.error)?;
    Ok(target)
}

#[cfg(test)]
mod tests;
