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
pub mod views;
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
    page_size: usize,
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
        Self::open_directory_window(directories, Some(file_count), current, N)
    }

    /// As in open_file_rows, with a layout-specific page size up to N.
    /// With no file count, preserve open_folders' copy grouping.
    pub fn open_directory_window(
        directories: Vec<PathBuf>,
        file_count: Option<usize>,
        current: Option<&Path>,
        page_size: usize,
    ) -> io::Result<Self> {
        let source = match file_count {
            Some(count) => Source::FileRows(directories.into(), count),
            None => Source::Directories(directories.into()),
        };
        Self::window(source, current, None, page_size)
    }

    /// Page a caller-bounded snapshot of discovered EPUB paths. Callers
    /// supply trusted file locations (e.g. from EpubFiles), never saved
    /// paths. Each path has its own row even when copies sort together.
    /// Only the visible window reads EPUB metadata. Empty results are valid.
    pub fn open_paths(paths: Vec<Arc<Path>>, current: Option<&Path>) -> io::Result<Self> {
        Self::open_paths_window(paths, current, N)
    }

    /// As in open_paths, but limit the current window to 1..=N items.
    pub fn open_paths_window(
        paths: Vec<Arc<Path>>,
        current: Option<&Path>,
        page_size: usize,
    ) -> io::Result<Self> {
        Self::window(Source::Paths(Arc::new(paths)), current, None, page_size)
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
        self.source.cursor(self.recent.clone())
    }

    /// Repeated title/author pairs are indistinguishable in a list. Prefer a
    /// filename, or the containing folder when the names also match. Avoid
    /// displaying the generated identity used by catalog downloads.
    pub fn copy_label(&self, index: usize) -> Option<&str> {
        let book = self.books().get(index)?;
        let path = &book.locations[0];
        let mut duplicate = false;
        let mut same_name = false;
        for (i, other) in self.books().iter().enumerate() {
            if i != index && other.title == book.title && other.author == book.author {
                duplicate = true;
                same_name |= other.locations[0].file_name() == path.file_name();
            }
        }
        if !duplicate {
            return None;
        }
        let stem = path.file_stem()?.to_str()?;
        if !same_name && BookId::from_key(stem).is_none() {
            return Some(stem);
        }
        path.parent()?.file_name()?.to_str()
    }

    /// Turn one complete window, retaining the old focus if discovery fails.
    pub fn turn_page(&mut self, direction: Input) -> io::Result<bool> {
        let target = match direction {
            Input::Previous if self.page > 0 => self.page - 1,
            Input::Next if self.more => self.page + 1,
            _ => return Ok(false),
        };
        self.seek(target, direction == Input::Next)
    }

    fn start(
        source: Source,
        current: Option<&Path>,
        recent: Option<Arc<Recent>>,
    ) -> io::Result<Self> {
        Self::window(source, current, recent, N)
    }

    // Read no more than the selected layout needs, including on wrap and
    // rewind. N remains the caller's absolute bound.
    fn window(
        source: Source,
        current: Option<&Path>,
        recent: Option<Arc<Recent>>,
        page_size: usize,
    ) -> io::Result<Self> {
        if matches!(&source,Source::Paths(paths) if paths.iter().any(|p|p.file_name().is_none()))
            || !(1..=N).contains(&page_size)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut shelf = Self {
            source,
            cursor: None,
            recent,
            library: Library::default(),
            more: false,
            page: 0,
            page_size,
            focus: 0,
        };
        let mut files = shelf.cursor()?;
        let mut page = 0;
        let mut paths = files
            .by_ref()
            .take(page_size)
            .collect::<io::Result<Vec<_>>>()?;
        if let Some(path) = current {
            while !paths.iter().any(|p| p == path) {
                if files.peek().is_none() {
                    // The former selection disappeared. Reopen at the beginning.
                    drop(files);
                    files = shelf.cursor()?;
                    page = 0;
                    paths = files
                        .by_ref()
                        .take(page_size)
                        .collect::<io::Result<Vec<_>>>()?;
                    break;
                }
                page += 1;
                paths.clear();
                for file in files.by_ref().take(page_size) {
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
        self.library.page(0, self.page_size)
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
        let through = self
            .page
            .checked_mul(self.page_size)?
            .checked_add(self.books().len())?;
        if (self.more && files > through) || (!self.more && files == through) {
            Some(files.div_ceil(self.page_size))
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
            return Self::window(
                self.source.clone(),
                None,
                self.recent.clone(),
                self.page_size,
            );
        }
        let mut next = self.candidate();
        if !next.step(Input::Next)? {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(next)
    }

    fn candidate(&mut self) -> Self {
        Self {
            source: self.source.clone(),
            cursor: self.cursor.take(),
            recent: self.recent.clone(),
            library: Library::default(),
            more: true,
            page: self.page,
            page_size: self.page_size,
            focus: 0,
        }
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
        self.seek(page, input == Input::Next)
    }

    /// Revisit a known one-based page without parsing the intervening EPUBs.
    /// Replays the directory prefix once, just as a single backward step does.
    pub fn revisit(&mut self, number: usize, row: usize) -> io::Result<bool> {
        let Some(page) = number.checked_sub(1) else {
            return Ok(false);
        };
        if row >= self.page_size || page.checked_mul(self.page_size).is_none() {
            return Ok(false);
        }
        if self.page == page {
            return Ok(self.focus_row(row));
        }
        // Directory sources can collapse duplicate files into one title.
        // Commit only once the requested row exists in the loaded window.
        let mut next = self.candidate();
        if !next.seek(page, false)? || !next.focus_row(row) {
            return Ok(false);
        }
        *self = next;
        Ok(true)
    }

    fn seek(&mut self, page: usize, forward: bool) -> io::Result<bool> {
        let mut files = match self.cursor.take() {
            Some(files) if forward => files,
            old => {
                drop(old);
                let mut files = self.cursor()?;
                for file in files.by_ref().take(page * self.page_size) {
                    file?;
                }
                files
            }
        };
        let paths = files
            .by_ref()
            .take(self.page_size)
            .collect::<io::Result<Vec<_>>>()?;
        if paths.is_empty() {
            if forward {
                self.cursor = Some(files);
            }
            return Ok(false);
        }
        self.load(page, paths, files);
        self.focus = if forward { 0 } else { self.library.len() - 1 };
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

impl Source {
    fn cursor(&self, recent: Option<Arc<Recent>>) -> io::Result<Peekable<ShelfFiles>> {
        let files = match self {
            Source::Directories(dirs) | Source::FileRows(dirs, _) => Some(EpubFiles::open(
                dirs.first().ok_or(io::ErrorKind::InvalidInput)?,
            )?),
            Source::Paths(_) => None,
        };
        Ok(ShelfFiles {
            source: self.clone(),
            next_directory: 1,
            files,
            recent,
            index: 0,
        }
        .peekable())
    }
}
