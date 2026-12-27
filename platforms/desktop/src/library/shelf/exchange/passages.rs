//! Three-way exchange for the selected book. Each snapshot holds at most
//! 32 marks. Membership examines sorted ranges, never the host-specific
//! captions. Only shared coordinates are recorded in desktop state.
use sinopia_core::BookId;
use sinopia_device::annotations::{MAX_MARKS, Mark, Marks};
use std::{
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Import,
    Export,
    Merge,
    Keep,
    Delete,
    Custom,
}

/// One previously shared range missing on exactly one side. The surviving
/// caption is for display only. The baseline slot identifies the decision.
pub(super) struct Deletion<'a> {
    pub mark: &'a Mark,
    pub deleted_on_desktop: bool,
    pub restore: bool,
    slot: usize,
}

pub(super) struct Plan {
    paths: [PathBuf; 3],
    id: BookId,
    desktop: Marks,
    reader: Marks,
    shared: Marks,
    // Fixed-size, indexed by the original sorted agreement. A range absent
    // from both snapshots is never offered for restoration.
    restore: [bool; MAX_MARKS],
    pub to_desktop: usize,
    pub to_reader: usize,
    pub deleted_on_desktop: usize,
    pub deleted_on_reader: usize,
}

fn index(store: &Marks, mark: &Mark) -> Option<usize> {
    let key = |m: &Mark| (m.start.chapter, m.start.byte_offset, m.end);
    store.entries().binary_search_by_key(&key(mark), key).ok()
}

fn contains(store: &Marks, mark: &Mark) -> bool {
    index(store, mark).is_some()
}

// A missing one-sided mark is only a deletion when it was previously
// acknowledged on both sides. Otherwise it is an addition.
fn differences(from: &Marks, to: &Marks, shared: &Marks) -> (usize, usize) {
    let (mut added, mut removed) = (0, 0);
    for mark in from.entries().iter().filter(|m| !contains(to, m)) {
        if contains(shared, mark) {
            removed += 1;
        } else {
            added += 1;
        }
    }
    (added, removed)
}

// Project missing Desktop paths without creating them on preview. Resolve
// existing ancestors so an alias cannot place the baseline on the card.
fn projected(path: &Path) -> io::Result<PathBuf> {
    let path = std::path::absolute(path)?;
    if path
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    for ancestor in path.ancestors() {
        match ancestor.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Ok(m) if !m.is_dir() => return Err(ErrorKind::InvalidInput.into()),
            Err(e) => return Err(e),
            Ok(_) => {
                let mut resolved = ancestor.canonicalize()?;
                if let Ok(rest) = path.strip_prefix(ancestor) {
                    resolved.push(rest);
                }
                return Ok(resolved);
            }
        }
    }
    Err(ErrorKind::NotFound.into())
}

impl Plan {
    pub fn preview(
        local: &Path,
        reader_root: &Path,
        baseline: &Path,
        id: BookId,
    ) -> io::Result<Self> {
        if !reader_root.symlink_metadata()?.is_dir() {
            return Err(ErrorKind::NotADirectory.into());
        }
        let paths = [
            projected(local)?,
            projected(reader_root)?,
            projected(baseline)?,
        ];
        let [local, reader_root, baseline] = &paths;
        if local.starts_with(baseline)
            || [local, baseline]
                .iter()
                .any(|root| root.starts_with(reader_root) || reader_root.starts_with(root))
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        let desktop = Marks::load(local, id)?;
        let reader = Marks::load(reader_root, id)?;
        let shared = Marks::load(baseline, id)?;
        let (to_desktop, deleted_on_desktop) = differences(&reader, &desktop, &shared);
        let (to_reader, deleted_on_reader) = differences(&desktop, &reader, &shared);
        Ok(Self {
            paths,
            id,
            desktop,
            reader,
            shared,
            restore: [true; MAX_MARKS],
            to_desktop,
            to_reader,
            deleted_on_desktop,
            deleted_on_reader,
        })
    }

    pub fn changed(&self) -> bool {
        self.to_desktop + self.to_reader + self.deleted_on_desktop + self.deleted_on_reader != 0
            || self.desktop.entries().len() != self.shared.entries().len()
            || self
                .desktop
                .entries()
                .iter()
                .any(|m| !contains(&self.shared, m))
    }

    /// At most 32 baseline slots and two bounded binary searches per slot.
    /// No allocation, file access or private notebook data during redraw.
    pub fn deletions(&self) -> impl Iterator<Item = Deletion<'_>> {
        self.shared
            .entries()
            .iter()
            .enumerate()
            .filter_map(|(slot, mark)| {
                let (mark, deleted_on_desktop) =
                    match (index(&self.desktop, mark), index(&self.reader, mark)) {
                        (Some(i), None) => (&self.desktop.entries()[i], false),
                        (None, Some(i)) => (&self.reader.entries()[i], true),
                        _ => return None,
                    };
                Some(Deletion {
                    mark,
                    deleted_on_desktop,
                    restore: self.restore[slot],
                    slot,
                })
            })
    }

    pub fn toggle_deletion(&mut self, row: usize) -> bool {
        let Some(slot) = self.deletions().nth(row).map(|d| d.slot) else {
            return false;
        };
        self.restore[slot] = !self.restore[slot];
        true
    }

    pub fn can_apply(&self, choice: Choice) -> bool {
        let conflicts = self.deleted_on_reader + self.deleted_on_desktop;
        let union = self.desktop.entries().len() + self.to_desktop + self.deleted_on_desktop;
        match choice {
            Choice::Import => conflicts == 0 && self.to_desktop != 0 && union <= MAX_MARKS,
            Choice::Export => conflicts == 0 && self.to_reader != 0 && union <= MAX_MARKS,
            Choice::Merge => conflicts == 0 && self.changed() && union <= MAX_MARKS,
            Choice::Keep => conflicts != 0 && union <= MAX_MARKS,
            Choice::Delete => conflicts != 0 && union - conflicts <= MAX_MARKS,
            Choice::Custom => {
                let removed = self.restore.iter().filter(|&&restore| !restore).count();
                conflicts != 0 && union - removed <= MAX_MARKS
            }
        }
    }

    // Copy the local caption for every retained range. Never merge by
    // excerpt: two passages can have the same opening words.
    fn merged<'a>(
        &'a self,
        here: &'a Marks,
        other: &'a Marks,
        choice: Choice,
    ) -> impl Iterator<Item = &'a Mark> {
        let keep_single = move |m: &Mark| match index(&self.shared, m) {
            None => true, // A new addition, never a deletion.
            Some(slot) => match choice {
                Choice::Custom => self.restore[slot],
                Choice::Delete => false,
                _ => true,
            },
        };
        let existing = here
            .entries()
            .iter()
            .filter(move |m| contains(other, m) || keep_single(m));
        let missing = other
            .entries()
            .iter()
            .filter(move |m| !contains(here, m) && keep_single(m));
        existing.chain(missing)
    }

    /// The UI checks the mounted folder identity before applying. Recheck
    /// both stores and the agreement before the first write. Each store
    /// rechecks its own revision during publication. The agreement advances
    /// last, so an interrupted copy can be reviewed and retried.
    pub fn apply(&self, choice: Choice) -> io::Result<()> {
        if !self.can_apply(choice) {
            return Err(ErrorKind::InvalidInput.into());
        }
        let [local, reader, baseline] = &self.paths;
        let _notebook = crate::notebook::lock_for_exchange(local, self.id)?;
        let mut current = Self::preview(local, reader, baseline, self.id)?;
        if self.paths != current.paths
            || current.desktop.entries() != self.desktop.entries()
            || current.reader.entries() != self.reader.entries()
            || current.shared.entries() != self.shared.entries()
        {
            return Err(ErrorKind::InvalidData.into());
        }
        let mut common = Vec::new();
        common
            .try_reserve_exact(MAX_MARKS)
            .map_err(|_| ErrorKind::OutOfMemory)?;
        if choice != Choice::Import {
            current
                .reader
                .replace_with(self.merged(&self.reader, &self.desktop, choice))?;
        }
        if choice != Choice::Export {
            current
                .desktop
                .replace_with(self.merged(&self.desktop, &self.reader, choice))?;
        }
        for m in current
            .desktop
            .entries()
            .iter()
            .filter(|m| contains(&current.reader, m))
        {
            common.push(Mark {
                start: m.start,
                end: m.end,
                excerpt: String::new(),
            });
        }
        current.shared.replace_with(&common)
    }
}

#[cfg(test)]
mod tests;
