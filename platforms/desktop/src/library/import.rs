//! One user-confirmed copy on a worker. Check direct children only, without
//! retaining a directory listing. Compare two 32 KiB blocks at a time. The
//! reader's text ID requires a single bounded UTF-8 buffer. EPUBs need only
//! one metadata decoder. No changes to the source, progress or reading view.
use sinopia_core::{BookId, Publication, ReadAt};
use sinopia_storage::{FileReader, library::Folder};
use std::{
    cell::Cell,
    fs::{self, File, Metadata},
    io::{self, ErrorKind, Read, Seek},
    path::{Path, PathBuf},
};

const MAX_BYTES: u64 = 64 << 20;
const MAX_READS: u64 = 2 << 30;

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
struct Budget(Cell<Option<u64>>);

impl Budget {
    fn charge(&self, n: usize) -> io::Result<()> {
        self.0
            .set(self.0.get().and_then(|v| v.checked_sub(n as u64)));
        self.0
            .get()
            .ok_or_else(|| io::Error::other(
                "Reached the 2 GiB read limit for duplicate checks. Move some books out of the main folder and retry.",
            ))?;
        Ok(())
    }

    fn epub(&self, file: &File) -> io::Result<Option<BookId>> {
        struct Source<'a>(FileReader, &'a Budget);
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
        let mut left = [0; 32 * 1024];
        let mut right = [0; 32 * 1024];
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

fn text_id(mut file: &File, len: usize) -> io::Result<BookId> {
    let mut buf = Vec::new();
    buf.try_reserve_exact(len).map_err(io::Error::other)?;
    buf.resize(len, 0);
    file.read_exact(&mut buf)?;
    let text = std::str::from_utf8(&buf).map_err(|_| io::Error::other("Expected UTF-8 text"))?;
    Ok(BookId::for_text(text))
}

pub(crate) fn copy_book(source: &Path, expected: BookId, root: &Path) -> Result<PathBuf, String> {
    copy(source, expected, root).map_err(|e| format!("Cannot add book. {e}"))
}

fn copy(source: &Path, expected: BookId, root: &Path) -> io::Result<PathBuf> {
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
    let budget = Budget(Cell::new(Some(MAX_READS)));
    let id = if epub {
        budget.epub(&original)?
    } else {
        Some(text_id(&original, len as usize)?)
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
    for entry in fs::read_dir(root)? {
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
    if io::copy(&mut (&original).take(len), &mut stage)? != len {
        return Err(io::Error::other("Book changed. Reopen it and try again"));
    }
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
    stage.persist_noclobber(&target).map_err(|e| e.error)?;
    Ok(target)
}

#[cfg(test)]
mod tests;
