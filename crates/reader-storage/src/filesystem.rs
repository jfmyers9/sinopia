use super::{BookId, ProgressStore, ReadingPosition, record};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

/// One small record per book under a host-selected directory.
pub struct FileProgressStore {
    directory: PathBuf,
}

impl FileProgressStore {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    fn path(&self, book: BookId) -> PathBuf {
        self.directory.join(format!("{book}.position"))
    }
}

impl ProgressStore for FileProgressStore {
    type Error = io::Error;

    fn has_legacy_epub(&self) -> io::Result<bool> {
        let entries = match fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "position")
                && entry.file_type().is_ok_and(|t| t.is_file())
                && let Ok(mut file) = File::open(path)
            {
                let mut buf = [0; 64];
                if let Ok(n) = file.read(&mut buf)
                    && let Ok(value) = std::str::from_utf8(&buf[..n])
                    && record::legacy(value)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn load(&self, book: BookId) -> io::Result<Option<ReadingPosition>> {
        let file = match File::open(self.path(book)) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut bytes = Vec::new();
        file.take(64).read_to_end(&mut bytes)?;
        Ok(std::str::from_utf8(&bytes).ok().and_then(record::decode))
    }

    fn save(&mut self, book: BookId, position: ReadingPosition) -> io::Result<()> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        fs::create_dir_all(&self.directory)?;
        let path = self.path(book);
        // Write beside the destination so a failed update leaves the old record intact.
        let (temp, mut file) = loop {
            let counter = NEXT.fetch_add(1, Ordering::Relaxed);
            let temp = path.with_extension(format!("{}.{}.tmp", std::process::id(), counter));
            match File::create_new(&temp) {
                Ok(file) => break (temp, file),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        };
        let result = file.write_all(record::encode(position).as_bytes());
        drop(file);
        let result = result.and_then(|()| fs::rename(&temp, path));
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}
