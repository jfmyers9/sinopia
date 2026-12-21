//! A directory-backed library for hosts that cannot retain a whole index.
use super::{Book, Library, Scan};
use crate::ReadSeekReader;
use sinopia_core::{EpubLimits, Input, Publication};
use std::{
    fs::{self, File, ReadDir},
    io,
    iter::Peekable,
    path::{Path, PathBuf},
};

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

/// One window of up to N files, including copies and unreadable entries.
/// Identical publications within a window share a row. A copy in another
/// window still has the same progress key. No global set of paths or IDs.
pub struct EpubShelf<const N: usize> {
    directory: PathBuf,
    cursor: Option<Peekable<EpubFiles>>,
    library: Library<PathBuf>,
    more: bool,
    page: usize,
    focus: usize,
}

impl<const N: usize> EpubShelf<N> {
    /// Locate the current window by filename alone before inspecting metadata.
    pub fn open(directory: &Path, current: Option<&Path>) -> io::Result<Self> {
        assert!(N > 0);
        let mut shelf = Self {
            directory: directory.to_owned(),
            cursor: None,
            library: Library::default(),
            more: false,
            page: 0,
            focus: 0,
        };
        let mut files = EpubFiles::open(directory)?.peekable();
        let mut page = 0;
        let mut paths = files.by_ref().take(N).collect::<io::Result<Vec<_>>>()?;
        if let Some(path) = current {
            while !paths.iter().any(|p| p == path) {
                if files.peek().is_none() {
                    // The former selection disappeared. Reopen at the beginning.
                    drop(files);
                    files = EpubFiles::open(directory)?.peekable();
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

    pub fn has_next_page(&self) -> bool {
        self.more
    }

    pub fn selected(&self) -> Option<&Book<PathBuf>> {
        self.books().get(self.focus)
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
            _ => {
                let mut files = EpubFiles::open(&self.directory)?.peekable();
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

    fn load(&mut self, page: usize, paths: Vec<PathBuf>, mut files: Peekable<EpubFiles>) {
        const LABEL_BYTES: usize = 192;
        // Release the previous rows before parsing the next batch. Each
        // temporary Publication and its file die at the end of one iteration.
        self.library = Library::default();
        let mut scan = Scan::default();
        for path in paths {
            let name = path.file_name().unwrap().to_string_lossy();
            let filename = name[..name.floor_char_boundary(LABEL_BYTES)].to_owned();
            let book = File::open(&path).and_then(|file| {
                Publication::with_limits(ReadSeekReader::new(file), EpubLimits::embedded())
                    .map_err(io::Error::other)
            });
            match book {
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
