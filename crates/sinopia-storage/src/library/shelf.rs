//! A directory-backed library for hosts that cannot retain a whole index.
use super::{Book, Library, Scan};
use crate::ReadSeekReader;
use sinopia_core::{BookId, EpubLimits, Input, Publication};
use std::{
    fs::{self, File, ReadDir},
    io,
    iter::Peekable,
    path::{Path, PathBuf},
    sync::Arc,
};

mod recent;
use recent::Recent;

/// Non-recursive, native directory order. Use the same filter at boot and in
/// the browser. Never construct a path from a saved filename or EPUB metadata.
pub struct EpubFiles(ReadDir);

impl EpubFiles {
    pub fn open(directory: &Path) -> io::Result<Self> {
        fs::read_dir(directory).map(Self)
    }
}

impl Iterator for EpubFiles {
    type Item = io::Result<PathBuf>;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.find_map(|entry| {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => return Some(Err(error)),
            };
            let name = entry.file_name();
            if name.as_encoded_bytes().starts_with(b".")
                || !Path::new(&name).extension()?.eq_ignore_ascii_case("epub")
                || !entry.file_type().ok()?.is_file()
            {
                return None;
            }
            Some(Ok(entry.path()))
        })
    }
}

fn publication(path: &Path) -> io::Result<Publication<'static>> {
    let file = File::open(path)?;
    Publication::with_limits(ReadSeekReader::new(file), EpubLimits::embedded())
        .map_err(io::Error::other)
}

#[derive(Clone)]
enum Source {
    Directories(Arc<[PathBuf]>),
    // Count from the caller's existing discovery pass. A file is one
    // selectable row, even when its BookId matches another visible file.
    FileRows(Arc<[PathBuf]>, usize),
    // Only shared path handles, in a caller-supplied order.
    Paths(Arc<Vec<Arc<Path>>>),
}

// Replaying the same prefix on rewind keeps file offsets and page counts
// consistent. Only the specific promoted paths are skipped, never all copies.
struct ShelfFiles {
    source: Source,
    next_directory: usize,
    files: Option<EpubFiles>,
    recent: Option<Arc<Recent>>,
    index: usize,
}

impl Iterator for ShelfFiles {
    type Item = io::Result<PathBuf>;

    fn next(&mut self) -> Option<Self::Item> {
        let directories = match &self.source {
            Source::Paths(paths) => {
                let path = paths.get(self.index)?;
                self.index += 1;
                return Some(Ok(path.to_path_buf()));
            }
            Source::Directories(dirs) | Source::FileRows(dirs, _) => dirs,
        };
        if let Some(recent) = &self.recent {
            while let Some(path) = recent.promoted.get(self.index) {
                self.index += 1;
                if path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                    return Some(Ok(path.clone()));
                }
            }
        }
        loop {
            if let Some(file) = self.files.as_mut()?.find(|file| {
                !matches!((&self.recent, file), (Some(recent), Ok(path)) if recent.promoted.contains(path))
            }) {
                return Some(file);
            }
            // Cross a directory boundary without holding two FAT cursors.
            self.files = None;
            let dir = directories.get(self.next_directory)?;
            self.next_directory += 1;
            match EpubFiles::open(dir) {
                Ok(files) => self.files = Some(files),
                Err(error) => return Some(Err(error)),
            }
        }
    }
}

/// One window of up to N files, including copies and unreadable entries.
/// Directory-backed shelves group copies in the same directory and
/// window without retaining a global index. In an explicit path snapshot
/// each copy stays selectable. All copies share the same progress key.
pub struct EpubShelf<const N: usize> {
    source: Source,
    cursor: Option<Peekable<ShelfFiles>>,
    recent: Option<Arc<Recent>>,
    library: Library<PathBuf>,
    more: bool,
    page: usize,
    focus: usize,
}

impl<const N: usize> EpubShelf<N> {
    /// Locate the current window by filename alone before inspecting metadata.
    pub fn open(directory: &Path, current: Option<&Path>) -> io::Result<Self> {
        Self::start(
            Source::Directories(Arc::from([directory.to_owned()])),
            current,
            None,
        )
    }

    /// Page across a nonempty, caller-bounded list of distinct directories
    /// in the supplied order. Keep one directory open and read metadata only
    /// for the selected window. Rewind and focus lookup replay names alone.
    pub fn open_folders(directories: Vec<PathBuf>, current: Option<&Path>) -> io::Result<Self> {
        Self::start(Source::Directories(directories.into()), current, None)
    }

    /// Stream one row per EPUB from the listed directories. The file count
    /// is a display hint only and never limits traversal or allocation.
    pub fn open_file_rows(
        directories: Vec<PathBuf>,
        file_count: usize,
        current: Option<&Path>,
    ) -> io::Result<Self> {
        Self::start(
            Source::FileRows(directories.into(), file_count),
            current,
            None,
        )
    }

    /// Page a caller-bounded snapshot of discovered EPUB paths. Callers
    /// supply trusted file locations (e.g. from EpubFiles), never saved
    /// paths. Each path has its own row even when copies sort together.
    /// Only the visible window reads EPUB metadata. Empty results are valid.
    pub fn open_paths(paths: Vec<Arc<Path>>, current: Option<&Path>) -> io::Result<Self> {
        if paths.iter().any(|path| path.file_name().is_none()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Self::start(Source::Paths(Arc::new(paths)), current, None)
    }

    /// Promote one file per recent BookId, newest first, then use native
    /// directory order. Missing or damaged state falls back to ordinary browsing.
    /// Resolving up to four IDs can synchronously inspect every EPUB's package
    /// once, one at a time. Reopen to rescan after changes to the directory.
    pub fn open_recent(directory: &Path, state: &Path) -> io::Result<Self> {
        let recent = Recent::resolve(directory, state)?;
        Self::start(
            Source::Directories(Arc::from([directory.to_owned()])),
            None,
            Some(Arc::new(recent)),
        )
    }

    /// Call after successful display. Only updates the next open's order.
    /// Single writer per state directory. Ordinary shelves have no state.
    pub fn remember(&self, id: BookId) -> io::Result<()> {
        self.recent
            .as_ref()
            .ok_or(io::ErrorKind::Unsupported)?
            .remember(id)
    }

    fn cursor(&self) -> io::Result<Peekable<ShelfFiles>> {
        let files = match &self.source {
            Source::Directories(dirs) | Source::FileRows(dirs, _) => Some(EpubFiles::open(
                dirs.first().ok_or(io::ErrorKind::InvalidInput)?,
            )?),
            Source::Paths(_) => None,
        };
        Ok(ShelfFiles {
            source: self.source.clone(),
            next_directory: 1,
            files,
            recent: self.recent.clone(),
            index: 0,
        }
        .peekable())
    }

    fn start(
        source: Source,
        current: Option<&Path>,
        recent: Option<Arc<Recent>>,
    ) -> io::Result<Self> {
        assert!(N > 0);
        let mut shelf = Self {
            source,
            cursor: None,
            recent,
            library: Library::default(),
            more: false,
            page: 0,
            focus: 0,
        };
        let mut files = shelf.cursor()?;
        let mut page = 0;
        let mut paths = files.by_ref().take(N).collect::<io::Result<Vec<_>>>()?;
        if let Some(path) = current {
            while !paths.iter().any(|p| p == path) {
                if files.peek().is_none() {
                    // The former selection disappeared. Reopen at the beginning.
                    drop(files);
                    files = shelf.cursor()?;
                    page = 0;
                    paths = files.by_ref().take(N).collect::<io::Result<Vec<_>>>()?;
                    break;
                }
                page += 1;
                paths.clear();
                for file in files.by_ref().take(N) {
                    paths.push(file?);
                }
            }
        }
        shelf.load(page, paths, files);
        if let Some(path) = current {
            shelf.focus = shelf
                .books()
                .iter()
                .position(|b| b.locations.iter().any(|p| p == path))
                .unwrap_or(0);
        }
        Ok(shelf)
    }

    pub fn books(&self) -> &[Book<PathBuf>] {
        self.library.page(0, N)
    }

    pub fn focus(&self) -> usize {
        self.focus
    }

    pub fn page_number(&self) -> usize {
        self.page + 1
    }

    /// Hide the total if this window contradicts the discovery snapshot,
    /// e.g. when files have been added or removed while browsing.
    pub fn page_count(&self) -> Option<usize> {
        let files = match &self.source {
            Source::FileRows(_, n) => *n,
            Source::Paths(paths) => paths.len(),
            Source::Directories(_) => return None,
        };
        let through = self.page.checked_mul(N)?.checked_add(self.books().len())?;
        if (self.more && files > through) || (!self.more && files == through) {
            Some(files.div_ceil(N))
        } else {
            None
        }
    }

    pub fn has_next_page(&self) -> bool {
        self.more
    }

    pub fn selected(&self) -> Option<&Book<PathBuf>> {
        self.books().get(self.focus)
    }

    /// Move within the current window without advancing the directory cursor.
    pub fn focus_row(&mut self, index: usize) -> bool {
        if index >= self.books().len() {
            return false;
        }
        self.focus = index;
        true
    }

    /// Inspect one adjacent window without changing this selection. At the
    /// end, wrap using the same resolved recent paths. Transfer the directory
    /// handle to the candidate to avoid holding two handles on the SD card.
    /// If cancelled, the next page turn may replay directory names as on rewind.
    pub fn next_window(&mut self) -> io::Result<Self> {
        if !self.more {
            self.cursor = None;
            return Self::start(self.source.clone(), None, self.recent.clone());
        }
        let mut next = Self {
            source: self.source.clone(),
            cursor: self.cursor.take(),
            recent: self.recent.clone(),
            library: Library::default(),
            more: true,
            page: self.page,
            focus: 0,
        };
        if !next.step(Input::Next)? {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(next)
    }

    /// Forward traversal keeps a directory cursor. Backward traversal skips
    /// filenames from the beginning without opening the preceding EPUBs.
    pub fn step(&mut self, input: Input) -> io::Result<bool> {
        let page = match input {
            Input::Next if self.focus + 1 < self.library.len() => {
                self.focus += 1;
                return Ok(true);
            }
            Input::Previous if self.focus > 0 => {
                self.focus -= 1;
                return Ok(true);
            }
            Input::Previous if self.page == 0 => return Ok(false),
            Input::Previous => self.page - 1,
            Input::Next if !self.more => return Ok(false),
            Input::Next => self.page + 1,
        };
        let mut files = match self.cursor.take() {
            Some(files) if input == Input::Next => files,
            old => {
                drop(old);
                let mut files = self.cursor()?;
                for file in files.by_ref().take(page * N) {
                    file?;
                }
                files
            }
        };
        let paths = files.by_ref().take(N).collect::<io::Result<Vec<_>>>()?;
        if paths.is_empty() {
            if input == Input::Next {
                self.cursor = Some(files);
            }
            return Ok(false);
        }
        self.load(page, paths, files);
        self.focus = if input == Input::Next {
            0
        } else {
            self.library.len() - 1
        };
        Ok(true)
    }

    fn load(&mut self, page: usize, paths: Vec<PathBuf>, mut files: Peekable<ShelfFiles>) {
        const LABEL_BYTES: usize = 192;
        // Release the previous rows before parsing the next batch. Each
        // temporary Publication and its file die at the end of one iteration.
        self.library = Library::default();
        let mut scan = Scan::default();
        for path in paths {
            // Preserve separate file choices across folders, even when the
            // same publication now straddles a boundary inside this window.
            if !matches!(self.source, Source::Directories(_))
                || scan
                    .preview
                    .books
                    .last()
                    .is_some_and(|book: &Book<PathBuf>| book.locations[0].parent() != path.parent())
            {
                scan.ids.clear();
            }
            let name = path.file_name().unwrap().to_string_lossy();
            let filename = name[..name.floor_char_boundary(LABEL_BYTES)].to_owned();
            match publication(&path) {
                Ok(book) => scan.publication_with_limit(path, &book, &filename, LABEL_BYTES),
                Err(_) => scan.unreadable(path, filename, "Cannot read EPUB".into()),
            }
        }
        // Keep discovery order, matching the cursor even on read-only media.
        self.library = scan.preview;
        self.page = page;
        self.more = files.peek().is_some();
        self.cursor = Some(files);
    }
}
