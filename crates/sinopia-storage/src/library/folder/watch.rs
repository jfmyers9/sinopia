use std::{
    fs::{self, FileType, Metadata},
    io,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

pub(super) const MAX_FILES: usize = 16_384;
const MAX_DIRECTORIES: usize = 4_096;
const MAX_PATH_BYTES: usize = 16 << 20;

#[derive(PartialEq, Eq)]
pub(super) struct Stamp {
    kind: FileType,
    size: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64),
    #[cfg(unix)]
    changed: (i64, i64),
}

impl From<&Metadata> for Stamp {
    fn from(meta: &Metadata) -> Self {
        Self {
            kind: meta.file_type(),
            size: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino()),
            #[cfg(unix)]
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

pub(super) struct Observation {
    pub path: PathBuf,
    // A disconnected folder still needs a probe on each pass.
    pub stamp: Option<Stamp>,
}

impl Observation {
    pub fn changed(&self) -> bool {
        let current = fs::symlink_metadata(&self.path).ok();
        self.stamp != current.as_ref().map(Stamp::from)
    }
}

#[derive(Default)]
pub(super) struct Watch {
    // Directories double as the breadth-first work queue during the scan.
    pub directories: Vec<Observation>,
    files: Vec<Observation>,
    bytes: usize,
    next_directory: usize,
    next_file: usize,
    files_first: bool,
}

impl Watch {
    pub fn directory(&mut self, path: &Path) -> io::Result<()> {
        self.push(path, None, true)
    }

    pub fn file(&mut self, path: &Path, metadata: Option<&Metadata>) -> io::Result<()> {
        self.push(path, metadata.map(Stamp::from), false)
    }

    fn push(&mut self, path: &Path, stamp: Option<Stamp>, directory: bool) -> io::Result<()> {
        let (list, limit) = if directory {
            (&mut self.directories, MAX_DIRECTORIES)
        } else {
            (&mut self.files, MAX_FILES)
        };
        let exceeded = if list.len() == limit {
            Some(if directory {
                "4,096 folders max · Narrow watched folders"
            } else {
                "16,384 books max · Narrow watched folders"
            })
        } else if path.as_os_str().len() > MAX_PATH_BYTES - self.bytes {
            Some("16 MiB path limit · Narrow watched folders")
        } else {
            None
        };
        if let Some(message) = exceeded {
            return Err(io::Error::new(io::ErrorKind::QuotaExceeded, message));
        }
        list.try_reserve(1).map_err(io::Error::other)?;
        let mut copy = PathBuf::new();
        copy.try_reserve_exact(path.as_os_str().len())
            .map_err(io::Error::other)?;
        copy.push(path);
        list.push(Observation { path: copy, stamp });
        self.bytes += path.as_os_str().len();
        Ok(())
    }

    // Check directories often enough that adding a book to a large shelf
    // need not wait for every book's metadata to be checked.
    pub fn poll(&mut self, budget: NonZeroUsize) -> bool {
        let budget = budget.get();
        let share = if self.files_first {
            budget / 2
        } else {
            budget.div_ceil(2)
        };
        self.files_first = !self.files_first;
        let directories = share
            .max(budget.saturating_sub(self.files.len()))
            .min(self.directories.len());
        let files = (budget - directories).min(self.files.len());
        probe(&self.directories, &mut self.next_directory, directories)
            || probe(&self.files, &mut self.next_file, files)
    }
}

fn probe(entries: &[Observation], next: &mut usize, count: usize) -> bool {
    for _ in 0..count {
        let entry = &entries[*next];
        *next = (*next + 1) % entries.len();
        if entry.changed() {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_watch_rejects_excess_before_retaining_another_path() {
        let mut watch = Watch::default();
        let path = Path::new("a.txt");
        for _ in 0..MAX_FILES {
            watch.file(path, None).unwrap();
        }
        let error = watch.file(path, None).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::QuotaExceeded);
        assert!(error.to_string().contains("16,384"));
        assert_eq!(watch.files.len(), MAX_FILES);
        assert_eq!(watch.bytes, MAX_FILES * 5);
        // Count retained vector and path capacities only. Excludes the
        // allocator's bookkeeping, OS buffers, book index and EPUB parser.
        let payload = watch.files.capacity() * size_of::<Observation>()
            + watch.files.iter().map(|f| f.path.capacity()).sum::<usize>();
        assert!(payload < 2 << 20, "watch payload {payload}");
        for _ in 0..MAX_DIRECTORIES {
            watch.directory(Path::new("sub")).unwrap();
        }
        let error = watch.directory(Path::new("extra")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::QuotaExceeded);
        assert!(error.to_string().contains("4,096"));
        let mut watch = Watch {
            bytes: MAX_PATH_BYTES,
            ..Watch::default()
        };
        let error = watch.directory(Path::new("extra")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::QuotaExceeded);
        assert!(error.to_string().contains("16 MiB"));
        assert!(watch.directories.is_empty());
    }
}
