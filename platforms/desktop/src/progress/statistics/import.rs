//! Review cumulative, undated histories without starting a session, touching
//! the reader or creating a Desktop folder. Only a confirmed import writes.
use super::{BookId, Device, File, FileStore, Path, PathBuf, Statistics, Totals, fs, io};
use sinopia_device::overview::OverviewScan;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_ENTRIES: usize = 16_384;
const MAX_WRITES: usize = 4_096;

fn checkpoint(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(())
}

fn validate_target(directory: &Path, source: &Path) -> io::Result<()> {
    // Check the nearest existing ancestor before creating any directories.
    // A configured Desktop path may resolve through a symlink to the card.
    let target = std::path::absolute(directory)?;
    for path in target.ancestors() {
        match path.canonicalize() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Ok(existing)
                if existing.starts_with(source)
                    || (path == target && source.starts_with(&existing)) =>
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "reader and desktop statistics overlap",
                ));
            }
            Ok(_) => break,
            Err(e) => return Err(e),
        }
    }
    match directory.symlink_metadata() {
        Ok(meta) if meta.is_dir() => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(io::ErrorKind::NotADirectory.into()),
        Err(e) => Err(e),
    }
}

fn lock_import(directory: &Path, source: &Path) -> io::Result<File> {
    validate_target(directory, source)?;
    fs::create_dir_all(directory)?;
    let path = directory.join("reader-import.lock");
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        _ => return Err(io::ErrorKind::InvalidData.into()),
    }
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    lock.try_lock()?;
    Ok(lock)
}

fn opposite(device: Device) -> Device {
    match device {
        Device::X4Pro => Device::Kindle,
        Device::Kindle => Device::X4Pro,
    }
}

// Old readers lack a hardware ID. Remember the canonical path in Desktop
// storage without persisting the volume name. A directory can be used for
// further imports into its original slot, never both (even after new turns).
fn marker(directory: &Path, source: &Path, device: Device) -> PathBuf {
    let key = source
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf29ce484222325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
        });
    let slot = match device {
        Device::X4Pro => "x4-pro",
        Device::Kindle => "kindle",
    };
    directory.join(format!("reader-{key:016x}.{slot}.source"))
}

fn claimed(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() && meta.len() == 0 => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Ok(_) => Err(io::ErrorKind::InvalidData.into()),
        Err(error) => Err(error),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Write {
    book: BookId,
    previous: Option<Totals>,
    incoming: Totals,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct HistoryPreview {
    pub(crate) added: usize,
    pub(crate) updated: usize,
    pub(crate) unchanged: usize,
    pub(crate) rejected: usize,
    source: PathBuf,
    directory: PathBuf,
    device: Device,
    #[cfg(unix)]
    identity: (u64, u64),
    writes: Vec<Write>,
}

impl HistoryPreview {
    fn visit(&mut self, store: &FileStore, book: BookId, incoming: &Totals) -> io::Result<()> {
        let previous = store.load_device(book, self.device)?;
        if previous.as_ref() == Some(incoming) {
            self.unchanged += 1;
            return Ok(());
        }
        // Totals are cumulative. A partial rollback, an older backup or a
        // copied checkpoint already credited to another reader is ambiguous.
        if previous.as_ref().is_some_and(|old| {
            incoming.sessions < old.sessions
                || incoming.turns < old.turns
                || incoming.active_ms < old.active_ms
        }) || store.load_device(book, opposite(self.device))?.as_ref() == Some(incoming)
        {
            self.rejected += 1;
            return Ok(());
        }
        if self.writes.len() >= MAX_WRITES {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.writes.try_reserve(1).map_err(io::Error::other)?;
        if previous.is_some() {
            self.updated += 1;
        } else {
            self.added += 1;
        }
        let mut totals = Totals::default();
        totals.include_undated(incoming);
        self.writes.push(Write {
            book,
            previous,
            incoming: totals,
        });
        Ok(())
    }
}

impl Statistics {
    /// One cursor, up to two 65-byte source and two 129-byte Desktop reads
    /// per entry. Keep only the changes for approval. Check cancellation
    /// between entries and before sorting at most MAX_WRITES changes.
    pub(crate) fn preview_device(
        &self,
        slot: &str,
        root: &Path,
        cancel: &AtomicBool,
    ) -> io::Result<HistoryPreview> {
        let device = match slot {
            "x4-pro" => Device::X4Pro,
            "kindle" => Device::Kindle,
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        self.inspect(device, root, cancel)
    }

    fn inspect(
        &self,
        device: Device,
        root: &Path,
        cancel: &AtomicBool,
    ) -> io::Result<HistoryPreview> {
        checkpoint(cancel)?;
        let directory = self.directory().ok_or(io::ErrorKind::Unsupported)?;
        let meta = root.symlink_metadata()?;
        if !meta.is_dir() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let source = root.canonicalize()?;
        validate_target(&directory, &source)?;
        if claimed(&marker(&directory, &source, opposite(device)))? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "folder used by other reader",
            ));
        }
        // Distinguish missing history from an empty reader.
        source.join("statistics").symlink_metadata()?;
        let mut scan = OverviewScan::open(&source)?;
        let store = FileStore::new(&directory);
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let mut preview = HistoryPreview {
            source,
            directory,
            device,
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino()),
            added: 0,
            updated: 0,
            unchanged: 0,
            rejected: 0,
            writes: Vec::new(),
        };
        for _ in 0..=MAX_ENTRIES {
            checkpoint(cancel)?;
            if scan.advance_with(1, |book, totals| {
                match preview.visit(&store, book, totals) {
                    Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                        preview.rejected += 1;
                        Ok(())
                    }
                    other => other,
                }
            })? {
                preview.rejected += usize::try_from(scan.skipped()).map_err(io::Error::other)?;
                checkpoint(cancel)?;
                preview.writes.sort_unstable_by_key(|entry| entry.book);
                return Ok(preview);
            }
        }
        Err(io::ErrorKind::FileTooLarge.into())
    }

    /// Repeat the bounded scan under the import lock. No writes to any
    /// book until every approved change still matches. An interruption
    /// between atomic per-book updates is safe to preview and retry.
    pub(crate) fn apply_device(
        &self,
        preview: &HistoryPreview,
        cancel: &AtomicBool,
    ) -> io::Result<()> {
        checkpoint(cancel)?;
        if self.directory.as_ref() != Some(&preview.directory) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if preview.writes.is_empty() {
            return Ok(());
        }
        let _lock = lock_import(&preview.directory, &preview.source)?;
        if self.inspect(preview.device, &preview.source, cancel)? != *preview {
            return Err(io::ErrorKind::InvalidData.into());
        }
        checkpoint(cancel)?;
        let key = marker(&preview.directory, &preview.source, preview.device);
        if !claimed(&key)? {
            File::create_new(&key)?.sync_all()?;
            #[cfg(unix)]
            File::open(&preview.directory)?.sync_all()?;
        }
        let store = FileStore::new(&preview.directory);
        for item in &preview.writes {
            checkpoint(cancel)?;
            if store.load_device(item.book, preview.device)? != item.previous
                || !store.save_device(item.book, preview.device, &item.incoming)?
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn import_device(
        &self,
        slot: &str,
        root: &Path,
        cancel: &AtomicBool,
    ) -> io::Result<usize> {
        let preview = self.preview_device(slot, root, cancel)?;
        self.apply_device(&preview, cancel)?;
        if preview.rejected > 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(preview.added + preview.updated + preview.unchanged)
    }
}
