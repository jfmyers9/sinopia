use super::{Library, Scan};
use crate::FileReader;
use sinopia_core::Publication;
use std::{
    fs::{self, DirEntry, File, Metadata, ReadDir},
    io,
    num::NonZeroUsize,
    path::{Path, PathBuf},
};

/// One non-recursive desktop folder. Call advance once per batch, displaying
/// preview() during discovery or keeping the last completed library visible.
pub struct Folder {
    root: PathBuf,
    library: Library<PathBuf>,
    pending: Option<Pending>,
}

struct Pending {
    directory: Metadata,
    entries: ReadDir,
    scan: Scan<PathBuf>,
}

impl Folder {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            library: Library::default(),
            pending: None,
        }
    }

    pub fn library(&self) -> &Library<PathBuf> {
        &self.library
    }

    pub fn library_mut(&mut self) -> &mut Library<PathBuf> {
        &mut self.library
    }

    pub fn preview(&self) -> Option<&Library<PathBuf>> {
        self.pending.as_ref().map(|p| p.scan.preview())
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }

    /// Start or continue scanning. The budget counts directory entries,
    /// including skipped files. Returns true when the new index is committed.
    /// On a directory error the preview is discarded. Call again to retry.
    pub fn advance(&mut self, budget: NonZeroUsize) -> io::Result<bool> {
        let mut pending = match self.pending.take() {
            Some(pending) => pending,
            None => Pending {
                directory: fs::metadata(&self.root)?,
                entries: fs::read_dir(&self.root)?,
                scan: Scan::default(),
            },
        };
        for _ in 0..budget.get() {
            let Some(entry) = pending.entries.next() else {
                pending.check_directory(&self.root)?;
                pending.scan.finish(&mut self.library);
                return Ok(true);
            };
            pending.inspect(entry?);
        }
        pending.check_directory(&self.root)?;
        self.pending = Some(pending);
        Ok(false)
    }
}

impl Pending {
    // ReadDir may continue yielding cached names after the directory
    // disappears. Check at every batch boundary, particularly EOF.
    fn check_directory(&self, root: &Path) -> io::Result<()> {
        let current = fs::metadata(root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (current.dev(), current.ino()) != (self.directory.dev(), self.directory.ino()) {
                return Err(io::Error::other("library folder replaced during scan"));
            }
        }
        if !current.is_dir() || current.modified().ok() != self.directory.modified().ok() {
            return Err(io::Error::other("library folder changed during scan"));
        }
        Ok(())
    }

    fn inspect(&mut self, entry: DirEntry) {
        let path = entry.path();
        let Some(ext) = path.extension() else { return };
        let epub = ext.eq_ignore_ascii_case("epub");
        if !epub && !ext.eq_ignore_ascii_case("txt") {
            return;
        }
        let filename = entry.file_name().to_string_lossy().into_owned();
        match entry.file_type() {
            Ok(kind) if !kind.is_file() => return,
            Err(error) => return self.scan.unreadable(path, filename, error.to_string()),
            _ => {}
        }
        if !epub {
            self.scan.text(path, filename);
            return;
        }
        let book = File::open(&path)
            .and_then(|file| Publication::open(FileReader::from(file)).map_err(io::Error::other));
        match book {
            Ok(book) => self.scan.publication(path, &book, filename),
            Err(error) => self.scan.unreadable(path, filename, error.to_string()),
        }
    }
}
