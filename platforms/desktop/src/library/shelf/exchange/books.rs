//! Review is read-only. Apply publishes exactly the reviewed additions,
//! one synced EPUB at a time. Only direct children of the two designated
//! X4 book folders, the Kindle extension's books or the Desktop library
//! participate. Never search the card or derive paths from EPUB metadata.
//!
//! Each side has a 4,096 directory entry and 512 EPUB limit. A pass uses
//! at most 2 GiB of source reads. Hold at most one decoder, one mono frame,
//! 512 source names and 1,024 archive identities. Check cancellation before
//! each directory entry, source read, page and publication. An in-flight
//! filesystem call or layout of the current page may need to finish.
mod archive;
use archive::Archive;
use sinopia_core::BookId;
use std::{
    cell::Cell,
    fs::{self, File},
    hash::RandomState,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

const MAX_ENTRIES: usize = 4096;
const MAX_BOOKS: usize = 512;

struct Budget<'a> {
    cancel: &'a AtomicBool,
    seed: &'a RandomState,
    left: Cell<Option<u64>>,
}

impl<'a> Budget<'a> {
    fn new(cancel: &'a AtomicBool, seed: &'a RandomState) -> Self {
        Self {
            cancel,
            seed,
            left: Cell::new(Some(2 << 30)),
        }
    }
    fn check(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(ErrorKind::Interrupted.into());
        }
        self.left.get().ok_or(ErrorKind::FileTooLarge)?;
        Ok(())
    }
    fn charge(&self, bytes: usize) -> io::Result<()> {
        self.left
            .set(self.left.get().and_then(|n| n.checked_sub(bytes as u64)));
        self.check()
    }
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub(super) struct Counts {
    /// During preview, counts only the titles awaiting confirmation.
    pub added: usize,
    pub unchanged: usize,
    pub rejected: usize,
}

#[derive(PartialEq, Eq)]
struct Directory {
    path: PathBuf,
    #[cfg(unix)]
    key: (u64, u64),
}

impl Directory {
    fn open(path: &Path) -> io::Result<Self> {
        let meta = path.symlink_metadata()?;
        if !meta.is_dir() {
            return Err(ErrorKind::NotADirectory.into());
        }
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            path: path.canonicalize()?,
            #[cfg(unix)]
            key: (meta.dev(), meta.ino()),
        })
    }
    fn check(&self) -> io::Result<()> {
        if &Self::open(&self.path)? != self {
            return Err(ErrorKind::NotFound.into());
        }
        Ok(())
    }
    fn overlaps(&self, other: &Path) -> bool {
        other.starts_with(&self.path) || self.path.starts_with(other)
    }
}

fn epub(path: &Path) -> bool {
    !path
        .file_name()
        .is_some_and(|n| n.as_encoded_bytes().starts_with(b"."))
        && path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("epub"))
}

fn scan(dirs: &[Directory], budget: &Budget<'_>, mut visit: impl FnMut(PathBuf)) -> io::Result<()> {
    let mut entries = MAX_ENTRIES;
    let mut books = MAX_BOOKS;
    for dir in dirs {
        dir.check()?;
        for entry in fs::read_dir(&dir.path)? {
            budget.check()?;
            entries = entries.checked_sub(1).ok_or(ErrorKind::FileTooLarge)?;
            let path = entry?.path();
            if epub(&path) {
                books = books.checked_sub(1).ok_or(ErrorKind::FileTooLarge)?;
                visit(path);
                budget.check()?;
            }
        }
        dir.check()?;
    }
    Ok(())
}

fn inventory(dirs: &[Directory], budget: &Budget<'_>) -> io::Result<Vec<Archive>> {
    let mut seen = Vec::new();
    seen.try_reserve_exact(MAX_BOOKS * 2)
        .map_err(io::Error::other)?;
    scan(dirs, budget, |path| {
        if let Ok(archive) = Archive::inspect(&path, false, budget, None) {
            seen.push(archive);
        }
    })?;
    Ok(seen)
}

struct Addition {
    source: PathBuf,
    title: String,
    included: bool,
    archive: Archive,
}

impl Addition {
    // Stable, portable names also prevent collisions with unrelated files
    // bearing the same title. The shelf reads title and author from the EPUB.
    fn target(&self, dir: &Path) -> io::Result<PathBuf> {
        let target = dir.join(format!("{}.epub", self.archive.id));
        match target.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(target),
            Err(e) => Err(e),
            Ok(_) => Err(ErrorKind::AlreadyExists.into()),
        }
    }
}

pub(super) struct Plan {
    state: Directory,
    from: Vec<Directory>,
    to: Vec<Directory>,
    destination: PathBuf,
    alternate: Option<PathBuf>,
    prepare_cover: bool,
    additions: Vec<Addition>,
    counts: Counts,
    seed: RandomState,
}

impl Plan {
    pub fn preview(
        desktop: &Path,
        state: &Path,
        kindle: bool,
        import: bool,
        selected: Option<(&Path, BookId)>,
        cancel: &AtomicBool,
    ) -> io::Result<Self> {
        let seed = RandomState::new();
        let budget = Budget::new(cancel, &seed);
        budget.check()?;
        let local = Directory::open(desktop)?;
        let state = Directory::open(state)?;
        let name = if kindle { "state" } else { "Sinopia" };
        if !state
            .path
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
            || local.overlaps(&state.path)
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        let parent = state.path.parent().ok_or(ErrorKind::InvalidInput)?;
        let mut reader = Vec::with_capacity(2);
        let mut alternate = None;
        if kindle {
            // The staged extension includes both siblings. Never create a
            // folder next to an arbitrary backup named "state".
            reader.push(Directory::open(&parent.join("books"))?);
        } else {
            for path in [parent.join("Books"), state.path.join("Books")] {
                match Directory::open(&path) {
                    Ok(dir) => reader.push(dir),
                    Err(e) if e.kind() == ErrorKind::NotFound => {
                        if !import {
                            alternate = Some(path);
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        if reader.iter().any(|dir| local.overlaps(&dir.path)) {
            return Err(ErrorKind::InvalidInput.into());
        }
        let (from, to) = if import {
            (reader, vec![local])
        } else {
            (vec![local], reader)
        };
        let destination = to
            .first()
            .map_or_else(|| state.path.join("Books"), |dir| dir.path.clone());
        if to.is_empty() {
            alternate = Some(parent.join("Books"));
        }
        let mut seen = inventory(&to, &budget)?;
        let mut additions = Vec::new();
        additions
            .try_reserve_exact(MAX_BOOKS)
            .map_err(io::Error::other)?;
        let mut counts = Counts::default();
        let mut review = |path: PathBuf| {
            let mut title = String::new();
            let Ok(archive) = Archive::inspect(&path, true, &budget, Some(&mut title)) else {
                counts.rejected += 1;
                return;
            };
            if selected.is_some_and(|(_, id)| id != archive.id) {
                counts.rejected += 1;
                return;
            }
            if let Some(other) = seen.iter().find(|book| book.id == archive.id) {
                // Different bytes can mean a different KOReader fingerprint.
                if *other == archive {
                    counts.unchanged += 1
                } else {
                    counts.rejected += 1
                }
                return;
            }
            if title.is_empty() {
                title.extend(
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .chars()
                        .take(80),
                );
            }
            let addition = Addition {
                title,
                included: true,
                source: path,
                archive,
            };
            if addition.target(&destination).is_err() {
                counts.rejected += 1;
                return;
            }
            seen.push(archive);
            additions.push(addition);
            counts.added += 1;
        };
        if let Some((path, _)) = selected {
            let path = std::path::absolute(path)?;
            if import
                || !epub(&path)
                || path
                    .parent()
                    .ok_or(ErrorKind::InvalidInput)?
                    .canonicalize()?
                    != from[0].path
            {
                return Err(ErrorKind::InvalidInput.into());
            }
            review(
                from[0]
                    .path
                    .join(path.file_name().ok_or(ErrorKind::InvalidInput)?),
            );
        } else {
            scan(&from, &budget, review)?;
        }
        additions
            .sort_unstable_by(|a, b| a.title.cmp(&b.title).then_with(|| a.source.cmp(&b.source)));
        state.check()?;
        budget.check()?;
        Ok(Self {
            state,
            from,
            to,
            destination,
            alternate,
            prepare_cover: !kindle && !import,
            additions,
            counts,
            seed,
        })
    }

    pub fn titles(&self) -> impl ExactSizeIterator<Item = (&str, bool)> {
        self.additions
            .iter()
            .map(|a| (a.title.as_str(), a.included))
    }
    pub fn toggle(&mut self, i: usize) {
        if let Some(a) = self.additions.get_mut(i) {
            a.included = !a.included;
            if a.included {
                self.counts.added += 1;
            } else {
                self.counts.added -= 1;
            }
        }
    }
    pub fn counts(&self) -> Counts {
        self.counts
    }
    pub fn destination(&self) -> &Path {
        &self.destination
    }

    pub fn apply(mut self, cancel: &AtomicBool) -> io::Result<Counts> {
        let budget = Budget::new(cancel, &self.seed);
        budget.check()?;
        if self.counts.added == 0 {
            return Ok(self.counts);
        }
        self.state.check()?;
        for dir in &self.from {
            dir.check()?;
        }
        if self.to.is_empty() {
            // X4's private download directory can be missing on a fresh card.
            fs::create_dir(&self.destination)?;
            self.to.push(Directory::open(&self.destination)?);
        }
        // The reader can have acquired a book into a previously absent
        // folder after preview. Check there too, but never redirect a write.
        if let Some(path) = self.alternate {
            match Directory::open(&path) {
                Ok(dir) if !self.from[0].overlaps(&dir.path) => self.to.push(dir),
                Ok(_) => return Err(ErrorKind::InvalidInput.into()),
                Err(e) if e.kind() == ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
        }
        let dir = &self.to[0];
        let existing = inventory(&self.to, &budget)?;
        self.counts.added = 0;
        for addition in self.additions.into_iter().filter(|a| a.included) {
            budget.check()?;
            self.state.check()?;
            dir.check()?;
            for source in &self.from {
                source.check()?;
            }
            if let Some(other) = existing.iter().find(|book| book.id == addition.archive.id) {
                if *other == addition.archive {
                    self.counts.unchanged += 1;
                } else {
                    self.counts.rejected += 1;
                }
                continue;
            }
            let publish = || -> io::Result<()> {
                let target = addition.target(&dir.path)?;
                let staged = addition.archive.stage(
                    &addition.source,
                    &dir.path,
                    &budget,
                    self.prepare_cover,
                )?;
                budget.check()?;
                self.state.check()?;
                dir.check()?;
                staged.publish(&target)
            };
            if publish().is_ok() {
                self.counts.added += 1;
            } else {
                self.counts.rejected += 1;
            }
            budget.check()?;
        }
        Ok(self.counts)
    }
}

#[cfg(test)]
mod tests;
