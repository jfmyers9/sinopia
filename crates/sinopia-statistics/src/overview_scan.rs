//! Incremental reader over saved desktop history.
use crate::{BookId, Day, FileStore, Overview};
use std::{fs, io, path::Path};

pub struct OverviewScan {
    entries: Option<fs::ReadDir>,
    store: FileStore,
    today: Option<Day>,
    overview: Overview,
    skipped: u64,
}
impl OverviewScan {
    pub fn open(root: &Path, today: Option<Day>) -> io::Result<Self> {
        let entries = match fs::read_dir(root) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            result => Some(result?),
        };
        Ok(Self {
            entries,
            store: FileStore::new(root),
            today,
            overview: Overview::new(today),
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
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let Some(book) = entry.file_name().to_str().and_then(BookId::from_key) else {
                continue;
            };
            let (history, skipped) = self.store.load(book)?;
            self.skipped = self.skipped.saturating_add(skipped as u64);
            let fold = history.aggregate(self.today);
            self.overview.push(&fold.totals(), fold.last_seven_days());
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
