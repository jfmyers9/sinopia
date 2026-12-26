//! Read-only, incremental overview of local device history.
//!
//! Keep one directory cursor, the state root and fixed-size totals. The
//! single-writer host must keep this directory stable during the scan.
//! A primary owns the book even when recovery needs its backup. Only an
//! orphan backup owns a separate visit, so directory order is immaterial.
use crate::history::saved_totals;
use sinopia_core::BookId;
use sinopia_statistics::{Overview, Totals};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub struct OverviewScan {
    root: PathBuf,
    entries: Option<fs::ReadDir>,
    overview: Overview,
    skipped: u64,
}

impl OverviewScan {
    /// Open the host's state root. Missing history is an empty overview.
    pub fn open(root: &Path) -> io::Result<Self> {
        let entries = match directory(root).and_then(fs::read_dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            result => Some(result?),
        };
        Ok(Self {
            root: root.into(),
            entries,
            overview: Overview::new(None),
            skipped: 0,
        })
    }

    /// Consume at most `budget` directory entries, including unrelated
    /// names. Each candidate can read at most two 65-byte records. No
    /// lookahead at the budget boundary. Drop between calls to cancel.
    pub fn advance(&mut self, budget: usize) -> io::Result<bool> {
        self.advance_with(budget, |_, _| Ok(()))
    }

    /// Visit each recovered book once, using the same validation, recovery
    /// and budget as [Self::advance]. On a visitor error, discard this scan.
    /// Check [Self::skipped] after completion for unreadable records.
    pub fn advance_with(
        &mut self,
        budget: usize,
        mut visitor: impl FnMut(BookId, &Totals) -> io::Result<()>,
    ) -> io::Result<bool> {
        if self.entries.is_none() {
            return Ok(true);
        }
        if budget == 0 {
            return Ok(false);
        }
        // The cursor may still refer to a directory moved between calls,
        // while saved_totals opens by name under the original state root.
        #[cfg(not(target_os = "espidf"))]
        directory(&self.root)?;
        for _ in 0..budget {
            let Some(entry) = self.entries.as_mut().and_then(Iterator::next) else {
                self.entries = None;
                return Ok(true);
            };
            match self.visit(entry?) {
                Ok(Some((book, totals))) => {
                    visitor(book, &totals)?;
                    self.overview.push(&totals, None);
                }
                Ok(None) => {}
                Err(_) => self.skipped = self.skipped.saturating_add(1),
            }
        }
        Ok(false)
    }

    fn visit(&self, entry: fs::DirEntry) -> io::Result<Option<(BookId, Totals)>> {
        let mut path = entry.path();
        let backup = match path.extension().and_then(|s| s.to_str()) {
            Some("txt") => false,
            Some("bak") => true,
            _ => return Ok(None),
        };
        let Some(book) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(BookId::from_key)
        else {
            return Ok(None);
        };

        // Check both names before the FAT reader can follow either one.
        // Even a dangling link occupies the primary name.
        path.set_extension("txt");
        let primary = metadata(&path)?;
        if backup && primary.is_some() {
            return Ok(None);
        }
        path.set_extension("bak");
        if primary.is_some_and(|m| !m.is_file()) || metadata(&path)?.is_some_and(|m| !m.is_file()) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let totals = saved_totals(&self.root, book)?.ok_or(io::ErrorKind::NotFound)?;
        Ok(Some((book, totals)))
    }

    pub fn overview(&self) -> &Overview {
        &self.overview
    }

    /// Unreadable or unsafe book records. Recovered books, staging files
    /// and names outside the canonical record format do not count.
    pub fn skipped(&self) -> u64 {
        self.skipped
    }
}

fn directory(root: &Path) -> io::Result<PathBuf> {
    let dir = root.join("statistics");
    #[cfg(not(target_os = "espidf"))]
    for path in [root, &dir] {
        if !path.symlink_metadata()?.is_dir() {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    Ok(dir)
}

// ESP-IDF's FAT filesystem has no links and need not implement lstat.
fn metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
    #[cfg(target_os = "espidf")]
    let result = path.metadata();
    #[cfg(not(target_os = "espidf"))]
    let result = path.symlink_metadata();
    match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result.map(Some),
    }
}

#[cfg(test)]
mod tests;
