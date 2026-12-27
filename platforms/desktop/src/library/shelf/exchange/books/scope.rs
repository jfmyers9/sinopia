//! Desktop may traverse only the configured roots. Reader storage stays flat.
//! Snapshot the identity of each root and reviewed source parent so a remount
//! or replacement between preview and confirmation cannot redirect the copy.
use super::{Budget, Directory, ErrorKind, MAX_BOOKS, Path, PathBuf, epub, fs, io};
use crate::library::sources::Sources;
use std::{collections::HashSet, path::Component};

const MAX_DIRECTORIES: usize = 4096;
const MAX_PATH_BYTES: usize = 16 << 20;

pub(super) struct Scope {
    pub roots: Vec<Directory>,
    recursive: bool,
    entries: usize,
}

impl Scope {
    pub fn desktop(
        primary: &Path,
        sources: &Sources,
        import: bool,
        budget: &Budget<'_>,
    ) -> io::Result<(Self, usize)> {
        let mut roots = Vec::new();
        roots
            .try_reserve_exact(1 + sources.folders.len())
            .map_err(io::Error::other)?;
        roots.push(Directory::open(primary)?);
        let mut unavailable = 0;
        for path in &sources.folders {
            budget.check()?;
            match Directory::open(path) {
                Ok(root) => roots.push(root),
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::NotFound | ErrorKind::PermissionDenied | ErrorKind::NotConnected
                    ) =>
                {
                    // An incomplete destination inventory could create duplicates.
                    if import {
                        return Err(ErrorKind::NotConnected.into());
                    }
                    unavailable += 1;
                }
                Err(e) => return Err(e),
            }
        }
        Ok((
            Self {
                roots,
                recursive: sources.recursive,
                entries: 16_384,
            },
            unavailable,
        ))
    }

    pub fn reader(roots: Vec<Directory>) -> Self {
        Self {
            roots,
            recursive: false,
            entries: 4096,
        }
    }

    pub fn overlaps(&self, other: &Path) -> bool {
        self.roots.iter().any(|dir| dir.overlaps(other))
    }

    // Validate an explicit selection without walking the rest of the library.
    // Reject aliases below a configured root, even if the link points back in.
    pub fn selected(&self, path: &Path) -> io::Result<(Directory, PathBuf)> {
        let path = std::path::absolute(path)?;
        if !epub(&path) {
            return Err(ErrorKind::InvalidInput.into());
        }
        let parent = path.parent().ok_or(ErrorKind::InvalidInput)?;
        for root in &self.roots {
            let Ok(relative) = parent
                .strip_prefix(&root.original)
                .or_else(|_| parent.strip_prefix(&root.path))
            else {
                continue;
            };
            if !relative.as_os_str().is_empty() {
                let visible = |c| matches!(c, Component::Normal(name) if !name.as_encoded_bytes().starts_with(b"."));
                if !self.recursive || !relative.components().all(visible) {
                    continue;
                }
            }
            root.check()?;
            let dir = Directory::open(parent)?;
            if dir.path != root.path.join(relative) {
                return Err(ErrorKind::InvalidInput.into());
            }
            let file = dir
                .path
                .join(path.file_name().ok_or(ErrorKind::InvalidInput)?);
            return Ok((dir, file));
        }
        Err(ErrorKind::InvalidInput.into())
    }

    pub fn scan(
        &self,
        budget: &Budget<'_>,
        mut visit: impl FnMut(&Directory, PathBuf),
    ) -> io::Result<()> {
        let mut entries = self.entries;
        let mut books = MAX_BOOKS;
        let mut paths = MAX_PATH_BYTES;
        let mut seen = HashSet::new();
        let mut stack = Vec::new();
        stack
            .try_reserve_exact(self.roots.len())
            .map_err(io::Error::other)?;
        stack.extend(self.roots.iter().cloned());
        while let Some(dir) = stack.pop() {
            budget.check()?;
            dir.check()?;
            #[cfg(unix)]
            let key = dir.key;
            #[cfg(not(unix))]
            let key = dir.path.clone();
            seen.try_reserve(1).map_err(io::Error::other)?;
            if !seen.insert(key) {
                continue;
            }
            if seen.len() > MAX_DIRECTORIES {
                return Err(ErrorKind::FileTooLarge.into());
            }
            for entry in fs::read_dir(&dir.path)? {
                budget.check()?;
                entries = entries.checked_sub(1).ok_or(ErrorKind::FileTooLarge)?;
                let entry = entry?;
                if entry.file_name().as_encoded_bytes().starts_with(b".") {
                    continue;
                }
                let path = entry.path();
                let descend = self.recursive && entry.file_type()?.is_dir();
                if !descend && !epub(&path) {
                    continue;
                }
                paths = paths
                    .checked_sub(path.as_os_str().len())
                    .ok_or(ErrorKind::FileTooLarge)?;
                if descend {
                    if stack.len() >= MAX_DIRECTORIES {
                        return Err(ErrorKind::FileTooLarge.into());
                    }
                    let child = Directory::open(&path)?;
                    if child.path != path {
                        return Err(ErrorKind::InvalidInput.into());
                    }
                    stack.try_reserve(1).map_err(io::Error::other)?;
                    stack.push(child);
                } else {
                    books = books.checked_sub(1).ok_or(ErrorKind::FileTooLarge)?;
                    visit(&dir, path);
                    budget.check()?;
                }
            }
            dir.check()?;
        }
        Ok(())
    }
}
