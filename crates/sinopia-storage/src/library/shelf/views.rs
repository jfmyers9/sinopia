//! Explicit, bounded device views. A name snapshot is only needed for sorting
//! or filtering. Normal browsing still streams through the directory cursor.
use super::{EpubShelf, Recent, Source};
use crate::library::marks::{self, Marks};
use sinopia_core::{BookId, EpubError, EpubLimits, ProgressStore, Publication};
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Favourites,
    Finished,
    Continue,
}

impl Filter {
    pub const ALL: [Self; 3] = [Self::Favourites, Self::Finished, Self::Continue];
    pub fn title(self) -> &'static str {
        match self {
            Self::Favourites => "Favourites",
            Self::Finished => "Finished",
            Self::Continue => "Continue reading",
        }
    }
    pub fn empty(self) -> &'static str {
        match self {
            Self::Favourites => "No favourites",
            Self::Finished => "No finished books",
            Self::Continue => "No books in progress",
        }
    }
    /// The host supplies recent or saved evidence. Finishing a book does
    /// not erase its place, but does remove it from Continue reading.
    pub fn matches(self, marks: Marks, resumable: bool) -> bool {
        match self {
            Self::Favourites => marks.favourite,
            Self::Finished => marks.finished,
            Self::Continue => resumable && !marks.finished,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    Native,
    Ascending,
    Descending,
}

impl Order {
    pub const ALL: [Self; 3] = [Self::Native, Self::Ascending, Self::Descending];
    pub fn label(self, native: &'static str) -> &'static str {
        match self {
            Self::Native => native,
            Self::Ascending => "File A–Z",
            Self::Descending => "File Z–A",
        }
    }
    /// Native browsing streams directly unless a filter needs a snapshot.
    /// Changing the order of a collection reuses the completed scan.
    pub fn paths(
        self,
        collection: Option<&Collection>,
        names: impl FnOnce() -> io::Result<Paths>,
    ) -> io::Result<Option<Paths>> {
        let mut paths = match collection {
            Some(collection) => collection.paths()?,
            None if self == Self::Native => return Ok(None),
            None => names()?,
        };
        self.sort(&mut paths);
        Ok(Some(paths))
    }
    pub fn sort(self, paths: &mut [Arc<Path>]) {
        if self == Self::Native {
            return;
        }
        fn name(p: &Path) -> impl Iterator<Item = u8> + '_ {
            p.file_name()
                .unwrap_or_default()
                .as_encoded_bytes()
                .iter()
                .map(u8::to_ascii_lowercase)
        }
        paths.sort_unstable_by(|a, b| name(a).cmp(name(b)).then_with(|| a.cmp(b)));
        if self == Self::Descending {
            paths.reverse()
        }
    }
}

pub type Paths = Vec<Arc<Path>>;
#[derive(Clone, Copy)]
pub struct Limits {
    pub files: usize,
    pub path_bytes: usize,
}

impl Limits {
    fn gather(self, files: impl Iterator<Item = io::Result<PathBuf>>) -> io::Result<Paths> {
        let mut paths = Paths::new();
        paths
            .try_reserve_exact(self.files)
            .map_err(io::Error::other)?;
        let mut left = self.path_bytes;
        for file in files {
            let file = file?;
            left = left
                .checked_sub(file.as_os_str().len())
                .ok_or(io::ErrorKind::FileTooLarge)?;
            if paths.len() == self.files {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            paths.push(Arc::from(file));
        }
        Ok(paths)
    }

    /// Retain only names. Drop each directory cursor before opening the next.
    pub fn directories(self, dirs: Vec<PathBuf>) -> io::Result<Paths> {
        if dirs.is_empty() {
            return Ok(Vec::new());
        }
        self.gather(Source::Directories(dirs.into()).cursor(None)?)
    }
}

/// Retain the discovery order and recents writer across temporary views.
/// No open directory, thumbnails or additional EPUB rows are retained.
pub struct Origin<const N: usize> {
    source: Source,
    recent: Option<Arc<Recent>>,
    page_size: usize,
}

impl<const N: usize> EpubShelf<N> {
    /// Prefer the next visible publication after removing all copies of a book.
    pub fn neighbour(&self, removed: BookId) -> Option<&Path> {
        self.books()
            .iter()
            .skip(self.focus() + 1)
            .chain(self.books().iter().rev())
            .find(|book| book.id != Some(removed))
            .map(|book| book.locations[0].as_path())
    }

    pub fn origin(&self) -> Origin<N> {
        Origin {
            source: self.source.clone(),
            recent: self.recent.clone(),
            page_size: self.page_size,
        }
    }
}

impl<const N: usize> Origin<N> {
    pub fn names(&self, limits: Limits) -> io::Result<Paths> {
        limits.gather(self.source.cursor(self.recent.clone())?)
    }
    pub fn open(&self, paths: Option<Paths>, focus: Option<&Path>) -> io::Result<EpubShelf<N>> {
        let source = paths.map_or_else(|| self.source.clone(), |p| Source::Paths(Arc::new(p)));
        EpubShelf::window(source, focus, self.recent.clone(), self.page_size)
    }
}

pub struct Collection {
    pub filter: Filter,
    members: Vec<(Arc<Path>, BookId)>,
}
impl Collection {
    pub fn paths(&self) -> io::Result<Paths> {
        let mut paths = Paths::new();
        paths
            .try_reserve_exact(self.members.len())
            .map_err(io::Error::other)?;
        paths.extend(self.members.iter().map(|(p, _)| p.clone()));
        Ok(paths)
    }
    /// Remove every copy of the publication if a mark was changed.
    pub fn prune(&mut self, id: BookId, flags: Marks) -> bool {
        if self.filter.matches(flags, true) {
            return false;
        }
        let before = self.members.len();
        self.members.retain(|(_, member)| *member != id);
        before != self.members.len()
    }
}

pub struct Scan {
    result: Collection,
    files: std::vec::IntoIter<Arc<Path>>,
}

impl Scan {
    pub fn new(paths: Paths, filter: Filter) -> io::Result<Self> {
        let mut members = Vec::new();
        members
            .try_reserve_exact(paths.len())
            .map_err(io::Error::other)?;
        Ok(Self {
            result: Collection { filter, members },
            files: paths.into_iter(),
        })
    }
    pub fn filter(&self) -> Filter {
        self.result.filter
    }
    pub fn remaining(&self) -> usize {
        self.files.len()
    }
    /// At most batch metadata reads and flag lookups. Only Continue needs
    /// position evidence. Drop the scan between batches to cancel it.
    pub fn advance(
        &mut self,
        batch: usize,
        state: &Path,
        progress: &impl ProgressStore<Error = io::Error>,
        current: Option<BookId>,
    ) -> io::Result<bool> {
        for path in self.files.by_ref().take(batch) {
            #[cfg(not(target_os = "espidf"))]
            if !path.symlink_metadata()?.is_file() {
                return Err(io::ErrorKind::NotFound.into());
            }
            let file = File::open(&path)?;
            let id = match Publication::with_limits(
                crate::ReadSeekReader::new(file),
                EpubLimits::embedded(),
            ) {
                Ok(book) => book.book_id(),
                Err(EpubError::Storage(e)) => return Err(io::Error::other(e)),
                Err(_) => continue,
            };
            let flags = marks::load(state, id)?;
            let saved = self.result.filter == Filter::Continue
                && !flags.finished
                && (current == Some(id)
                    || progress.load(id)?.is_some_and(|pos| pos.chapter.is_some()));
            if self.result.filter.matches(flags, saved) {
                self.result.members.push((path, id))
            }
        }
        Ok(self.remaining() == 0)
    }
    pub fn finish(self) -> Option<Collection> {
        (self.remaining() == 0).then_some(self.result)
    }
}
