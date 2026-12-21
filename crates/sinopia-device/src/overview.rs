//! Read-only, incremental overview of local device history.
use crate::history::saved_totals;
use sinopia_core::BookId;
use sinopia_statistics::Overview;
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
    pub fn open(root: &Path) -> io::Result<Self> {
        let entries = match fs::read_dir(root.join("statistics")) {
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
    /// True when complete. Drop the scanner to cancel.
    pub fn advance(&mut self, budget: usize) -> io::Result<bool> {
        for _ in 0..budget {
            let Some(entry) = self.entries.as_mut().and_then(Iterator::next) else {
                return Ok(true);
            };
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let Some(book) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.strip_suffix(".txt"))
                .and_then(BookId::from_key)
            else {
                continue;
            };
            match saved_totals(&self.root, book) {
                Ok(Some(totals)) => self.overview.push(&totals, None),
                _ => self.skipped = self.skipped.saturating_add(1),
            }
        }
        Ok(false)
    }
    pub fn overview(&self) -> &Overview {
        &self.overview
    }
    pub fn skipped(&self) -> u64 {
        self.skipped
    }
}
