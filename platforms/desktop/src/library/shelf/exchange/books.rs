//! Review is read-only. Publish one verified EPUB at a time to the primary
//! Desktop folder or a designated reader folder. Match Desktop's watched
//! roots and subfolder preference, never recurse into reader storage.
//!
//! A pass checks at most 16,384 Desktop entries (4,096 directories and 16
//! MiB of discovered paths), 4,096 reader entries, 512 EPUBs per side and
//! 2 GiB of reads. Hold one decoder, one mono frame, up to 512 source paths
//! with parent identities and 1,024 archive identities. Check cancellation
//! at directory entries, reads, pages and publication. A filesystem call or
//! layout of the current page may need to finish.
mod archive;
mod scope;
use crate::library::sources::Sources;
use archive::Archive;
use scope::Scope;
use sinopia_core::BookId;
use std::{
    cell::Cell,
    fs::{self, File},
    hash::RandomState,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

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

#[derive(Clone, PartialEq, Eq)]
struct Directory {
    original: PathBuf,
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
            original: std::path::absolute(path)?,
            path: path.canonicalize()?,
            #[cfg(unix)]
            key: (meta.dev(), meta.ino()),
        })
    }
    fn check(&self) -> io::Result<()> {
        if &Self::open(&self.original)? != self {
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

fn inventory(dirs: &Scope, budget: &Budget<'_>) -> io::Result<Vec<Archive>> {
    let mut seen = Vec::new();
    seen.try_reserve_exact(MAX_BOOKS * 2)
        .map_err(io::Error::other)?;
    dirs.scan(budget, |_, path| {
        if let Ok(archive) = Archive::inspect(&path, false, budget, None) {
            seen.push(archive);
        }
    })?;
    Ok(seen)
}

struct Addition {
    parent: Directory,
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
    from: Scope,
    to: Scope,
    unavailable_sources: usize,
    destination: PathBuf,
    alternate: Option<PathBuf>,
    prepare_cover: bool,
    additions: Vec<Addition>,
    counts: Counts,
    seed: RandomState,
}

impl Plan {
    #[cfg(test)]
    pub fn preview(
        desktop: &Path,
        state: &Path,
        kindle: bool,
        import: bool,
        selected: Option<(&Path, BookId)>,
        cancel: &AtomicBool,
    ) -> io::Result<Self> {
        Self::preview_sources(
            desktop,
            &Sources::default(),
            state,
            kindle,
            import,
            selected,
            cancel,
        )
    }

    pub fn preview_sources(
        desktop: &Path,
        sources: &Sources,
        state: &Path,
        kindle: bool,
        import: bool,
        selected: Option<(&Path, BookId)>,
        cancel: &AtomicBool,
    ) -> io::Result<Self> {
        let seed = RandomState::new();
        let budget = Budget::new(cancel, &seed);
        budget.check()?;
        let (local, unavailable_sources) = Scope::desktop(desktop, sources, import, &budget)?;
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
        let reader = Scope::reader(reader);
        let (from, to) = if import {
            (reader, local)
        } else {
            (local, reader)
        };
        let destination = to
            .roots
            .first()
            .map_or_else(|| state.path.join("Books"), |dir| dir.path.clone());
        if to.roots.is_empty() {
            alternate = Some(parent.join("Books"));
        }
        let mut seen = inventory(&to, &budget)?;
        let mut additions = Vec::new();
        additions
            .try_reserve_exact(MAX_BOOKS)
            .map_err(io::Error::other)?;
        let mut counts = Counts::default();
        let mut review = |parent: &Directory, path: PathBuf| {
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
                parent: parent.clone(),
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
            if import {
                return Err(ErrorKind::InvalidInput.into());
            }
            let (parent, file) = from.selected(path)?;
            review(&parent, file);
        } else {
            from.scan(&budget, review)?;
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
            unavailable_sources,
            counts,
            seed,
        })
    }

    pub fn unavailable_sources(&self) -> usize {
        self.unavailable_sources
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
        for dir in &self.from.roots {
            dir.check()?;
        }
        if self.to.roots.is_empty() {
            // A fresh card may lack this folder. Another confirmed transfer
            // can create it during review. Reopen only this exact directory
            // and rescan it before writing, never accept an alias.
            if let Err(e) = fs::create_dir(&self.destination)
                && e.kind() != ErrorKind::AlreadyExists
            {
                return Err(e);
            }
            let dir = Directory::open(&self.destination)?;
            if dir.path != self.destination {
                return Err(ErrorKind::InvalidInput.into());
            }
            self.to.roots.push(dir);
        }
        // The reader can have acquired a book into a previously absent
        // folder after preview. Check there too, but never redirect a write.
        if let Some(path) = self.alternate {
            match Directory::open(&path) {
                Ok(dir) if !self.from.overlaps(&dir.path) => self.to.roots.push(dir),
                Ok(_) => return Err(ErrorKind::InvalidInput.into()),
                Err(e) if e.kind() == ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
        }
        let dir = &self.to.roots[0];
        let existing = inventory(&self.to, &budget)?;
        self.counts.added = 0;
        for addition in self.additions.into_iter().filter(|a| a.included) {
            budget.check()?;
            self.state.check()?;
            dir.check()?;
            addition.parent.check()?;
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
                addition.parent.check()?;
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
