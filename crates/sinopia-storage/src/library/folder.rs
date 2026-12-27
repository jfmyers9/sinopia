use super::{Library, Scan};
use crate::FileReader;
use sinopia_core::Publication;
use std::{
    collections::HashSet,
    fs::{self, DirEntry, File, ReadDir},
    io,
    num::NonZeroUsize,
    path::PathBuf,
};

mod watch;
use watch::{MAX_FILES, Stamp, Watch};

const LABEL_BYTES: usize = 1024;

/// A primary Desktop library with optional watched folders. By default only
/// direct children of the primary folder are indexed.
pub struct Folder {
    root: PathBuf,
    extra: Vec<PathBuf>,
    recursive: bool,
    changed_scope: bool,
    library: Library<PathBuf>,
    pending: Option<Pending>,
    watch: Watch,
    retry: bool,
}

#[cfg(unix)]
type DirectoryId = (u64, u64);
#[cfg(not(unix))]
type DirectoryId = PathBuf;

#[derive(Default)]
struct Pending {
    watch: Watch,
    next: usize,
    seen: HashSet<DirectoryId>,
    entries: Option<ReadDir>,
    scan: Scan<PathBuf>,
}

impl Folder {
    /// Maximum number of EPUB and text file locations across all watched roots.
    pub const MAX_FILES: usize = watch::MAX_FILES;

    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            extra: Vec::new(),
            recursive: false,
            changed_scope: false,
            library: Library::default(),
            pending: None,
            watch: Watch::default(),
            retry: false,
        }
    }

    /// Cancel any partial scan. The next successful scan publishes the
    /// new scope without keeping removed folders as missing books.
    pub fn configure(&mut self, extra: Vec<PathBuf>, recursive: bool) {
        self.cancel();
        self.changed_scope |= self.extra != extra || self.recursive != recursive;
        self.extra = extra;
        self.recursive = recursive;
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

    /// While idle, check at most `budget` paths. True requests a rescan.
    /// No directory enumeration, archive parsing or writes happen here.
    pub fn poll_changes(&mut self, budget: NonZeroUsize) -> bool {
        self.pending.is_none() && (self.retry || self.watch.poll(budget))
    }

    /// Each step reads one entry (including skipped files) or reaches a
    /// directory boundary. At most one directory stream is open. An error
    /// discards the preview and keeps the last successfully published shelf.
    pub fn advance(&mut self, budget: NonZeroUsize) -> io::Result<bool> {
        let mut pending = self.pending.take().unwrap_or_default();
        self.retry = false;
        if pending.watch.directories.is_empty() {
            pending.watch.directory(&self.root)?;
            for path in &self.extra {
                pending.watch.directory(path)?;
            }
        }
        match pending.advance(budget, self.recursive) {
            Ok(false) => {
                self.pending = Some(pending);
                Ok(false)
            }
            Ok(true) => {
                if self.changed_scope {
                    self.library = Library::default();
                    self.changed_scope = false;
                }
                pending.scan.finish_bounded(&mut self.library, MAX_FILES);
                self.watch = pending.watch;
                Ok(true)
            }
            Err(error) => {
                // Retry an interrupted scan on the next tick, but wait for
                // a change before retrying a persistent error (e.g. offline).
                self.retry = error.kind() == io::ErrorKind::Interrupted;
                pending.watch.directories.truncate(pending.next + 1);
                self.watch = pending.watch;
                Err(error)
            }
        }
    }
}

impl Pending {
    fn advance(&mut self, budget: NonZeroUsize, recursive: bool) -> io::Result<bool> {
        for _ in 0..budget.get() {
            if self.entries.is_none() {
                self.entries = self.open_directory()?;
            }
            if let Some(entries) = &mut self.entries {
                if let Some(entry) = entries.next() {
                    self.inspect(entry?, recursive)?;
                    continue;
                }
                self.check_directory(self.next)?;
                self.entries = None;
            }
            self.next += 1;
            if self.next == self.watch.directories.len() {
                break;
            }
        }
        if self.entries.is_some() && self.next != 0 {
            self.check_directory(self.next)?;
        }
        self.check_directory(0)?;
        Ok(self.next == self.watch.directories.len())
    }

    fn open_directory(&mut self) -> io::Result<Option<ReadDir>> {
        let dir = &mut self.watch.directories[self.next];
        let metadata = fs::symlink_metadata(&dir.path);
        dir.stamp = metadata.as_ref().ok().map(Stamp::from);
        self.seen.try_reserve(1).map_err(io::Error::other)?;
        let open = || {
            let meta = metadata?;
            if !meta.is_dir() {
                return Err(io::Error::other("expected a library directory"));
            }
            #[cfg(unix)]
            let id = {
                use std::os::unix::fs::MetadataExt;
                (meta.dev(), meta.ino())
            };
            #[cfg(not(unix))]
            let id = dir.path.canonicalize()?;
            if self.seen.contains(&id) {
                return Ok(None);
            }
            let entries = fs::read_dir(&dir.path)?;
            self.seen.insert(id);
            Ok(Some(entries))
        };
        match open() {
            // A disconnected extra volume must not block the main library.
            Err(_) if self.next != 0 => Ok(None),
            result => result,
        }
    }

    // ReadDir can yield cached names after a folder is moved or replaced.
    fn check_directory(&self, index: usize) -> io::Result<()> {
        if self.watch.directories[index].changed() {
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "library folder changed during scan",
            ))
        } else {
            Ok(())
        }
    }

    fn inspect(&mut self, entry: DirEntry, recursive: bool) -> io::Result<()> {
        let path = entry.path();
        if recursive && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            if !entry.file_name().as_encoded_bytes().starts_with(b".") {
                self.watch.directory(&path)?;
            }
            return Ok(());
        }
        let Some(ext) = path.extension() else {
            return Ok(());
        };
        let epub = ext.eq_ignore_ascii_case("epub");
        if !epub && !ext.eq_ignore_ascii_case("txt") {
            return Ok(());
        }
        let metadata = entry.metadata();
        if metadata.as_ref().is_ok_and(|meta| !meta.is_file()) {
            return Ok(());
        }
        self.watch.file(&path, metadata.as_ref().ok())?;
        let filename = entry.file_name().to_string_lossy().into_owned();
        if let Err(error) = metadata {
            self.scan.unreadable(path, filename, error.to_string());
        } else if !epub {
            self.scan.text(path, filename);
        } else {
            let book = File::open(&path).and_then(|file| {
                Publication::open(FileReader::from(file)).map_err(io::Error::other)
            });
            match book {
                Ok(book) => self
                    .scan
                    .publication_with_limit(path, &book, &filename, LABEL_BYTES),
                Err(error) => self.scan.unreadable(path, filename, error.to_string()),
            }
        }
        Ok(())
    }
}
