//! A private, single-writer host workspace. The simulator never adopts a
//! populated reader directory or repairs/removes files it didn't create.
use sinopia_core::{EpubLimits, Publication};
use sinopia_storage::FileReader;
use std::{
    fs::File,
    io::{self, Read, Seek, Write},
    path::Path,
};
use tempfile::NamedTempFile;

#[cfg(test)]
mod tests;
mod workspace;

const SAMPLE: &[u8] = include_bytes!("../../tests/fixtures/the-tide-clock.epub");
const SAMPLE_NAME: &str = "The Tide Clock.epub";
const MAX_BOOK: u64 = 64 << 20;
const CHUNK: usize = 16 << 10;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Only the first launch seeds a sample. Subsequent launches without
/// --book leave even an intentionally emptied shelf alone.
pub fn prepare(root: &Path, book: Option<&Path>) -> io::Result<()> {
    let fresh = workspace::inspect(root)?;
    let books = root.join("Books");
    let (target, staged) = if let Some(path) = book {
        let name = path
            .file_name()
            .ok_or_else(|| invalid("Expected a book filename"))?;
        if name.as_encoded_bytes().starts_with(b".")
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
        {
            return Err(invalid("Choose a non-hidden .epub file"));
        }
        let mut source = workspace::open_file(path)?;
        let before = source.metadata()?;
        let size = before.len();
        if !(1..=MAX_BOOK).contains(&size) {
            return Err(invalid("Choose a nonempty EPUB of at most 64 MiB"));
        }
        let target = books.join(name);
        if fresh {
            // Reject malformed input before claiming a fresh directory. From
            // this point an interrupted transfer leaves a recognizable card.
            validate(&source)?;
            source.rewind()?;
            workspace::initialize(root)?;
        } else if existing_matches(&target, &mut source, size)? {
            return Ok(());
        }
        let staged = stage(&books, &mut source, size)?;
        if source.metadata()?.modified().ok() != before.modified().ok() {
            return Err(invalid("EPUB changed during import"));
        }
        (target, staged)
    } else if fresh {
        workspace::initialize(root)?;
        (
            books.join(SAMPLE_NAME),
            stage(&books, SAMPLE, SAMPLE.len() as u64)?,
        )
    } else {
        return Ok(());
    };
    staged.persist_noclobber(target).map_err(|e| e.error)?;
    Ok(())
}

fn validate(file: &File) -> io::Result<()> {
    // Match the on-device shelf. This validates package metadata and spine
    // resources without collecting chapters or promising every page renders.
    Publication::with_limits(FileReader::from(file.try_clone()?), EpubLimits::embedded()).map_err(
        |e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Cannot open EPUB ({e})"),
            )
        },
    )?;
    Ok(())
}

fn stage(dir: &Path, mut source: impl Read, size: u64) -> io::Result<NamedTempFile> {
    // Unpublished files have no EPUB extension and are invisible to EpubFiles.
    let mut staged = tempfile::Builder::new()
        .prefix(".import-")
        .tempfile_in(dir)?;
    let mut buffer = [0; CHUNK];
    let mut remaining = size;
    while remaining > 0 {
        let chunk = &mut buffer[..remaining.min(CHUNK as u64) as usize];
        source.read_exact(chunk)?;
        staged.write_all(chunk)?;
        remaining -= chunk.len() as u64;
    }
    if source.read(&mut [0])? != 0 {
        return Err(invalid("EPUB grew during import"));
    }
    staged.as_file().sync_all()?;
    validate(staged.as_file())?;
    Ok(staged)
}

// Compare every byte, since a repack can share a BookId but differ on disk.
fn existing_matches(path: &Path, source: &mut File, size: u64) -> io::Result<bool> {
    let mut installed = match workspace::open_file(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let conflict = || {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "A different book already has this filename",
        )
    };
    if installed.metadata()?.len() != size {
        return Err(conflict());
    }
    let mut left = [0; CHUNK];
    let mut right = [0; CHUNK];
    let mut remaining = size;
    while remaining > 0 {
        let len = remaining.min(CHUNK as u64) as usize;
        source.read_exact(&mut left[..len])?;
        installed.read_exact(&mut right[..len])?;
        if left[..len] != right[..len] {
            return Err(conflict());
        }
        remaining -= len as u64;
    }
    if source.read(&mut [0])? != 0 || installed.read(&mut [0])? != 0 {
        return Err(conflict());
    }
    validate(&installed)?;
    Ok(true)
}
