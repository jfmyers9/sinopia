use super::{BookId, History, Record};
use std::{
    format,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    string::ToString,
    sync::atomic::{AtomicUsize, Ordering},
};

#[cfg(feature = "filesystem")]
mod device;
#[cfg(feature = "filesystem")]
pub use device::Device;

fn read(path: &Path, book: BookId, id: u64) -> io::Result<Option<Record>> {
    let mut data = std::vec::Vec::new();
    File::open(path)?
        .take(Record::MAX_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    Ok(Record::decode(book, id, &data))
}

/// Host-selected statistics root, independent of progress and disposable caches.
/// Serialize updates for the same book, including id allocation.
pub struct FileStore {
    root: PathBuf,
}

impl FileStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Returns the history and number of damaged or unsupported records skipped.
    /// Their ids stay reserved. I/O errors propagate instead of resetting history.
    pub fn load(&self, book: BookId) -> io::Result<(History, usize)> {
        let mut history = History::new(book);
        let mut skipped = 0;
        let entries = match fs::read_dir(self.root.join(book.to_string())) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((history, 0)),
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let Some(id) = name
                .to_str()
                .and_then(|s| s.strip_suffix(".session")?.parse::<u64>().ok())
            else {
                continue;
            };
            if name != format!("{id}.session").as_str() || !entry.file_type()?.is_file() {
                continue;
            }
            history.high_water = history.high_water.max(id);
            match read(&entry.path(), book, id)? {
                Some(record) => {
                    history.records.insert(id, record);
                }
                None => skipped += 1,
            }
        }
        Ok((history, skipped))
    }

    /// Replace a checkpoint atomically. Returns false on a repeated or stale save.
    pub fn save(&self, record: &Record) -> io::Result<bool> {
        let dir = self.root.join(record.book.to_string());
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}.session", record.id));
        match read(&path, record.book, record.id) {
            Ok(Some(old)) if !record.supersedes(&old) => return Ok(false),
            Ok(None) => return Err(io::ErrorKind::InvalidData.into()),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let data = record.encode().ok_or(io::ErrorKind::InvalidInput)?;
        publish(&path, &data)?;
        Ok(true)
    }
}

fn publish(path: &Path, data: &str) -> io::Result<()> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let (temp, mut file) = loop {
        let counter = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = path.with_extension(format!("{}.{}.tmp", std::process::id(), counter));
        match File::create_new(&temp) {
            Ok(file) => break (temp, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let written = file
        .write_all(data.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written.and_then(|()| fs::rename(&temp, path)) {
        let _ = fs::remove_file(temp);
        return Err(e);
    }
    #[cfg(unix)]
    File::open(path.parent().expect("checkpoint directory"))?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests;
