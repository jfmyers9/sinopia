//! Read one offline reader's cumulative counters. The desktop writer lock is
//! independent of the active book. No device files are created or repaired.
use super::{File, FileStore, Path, Statistics, fs, io};
use sinopia_device::overview::OverviewScan;
use sinopia_statistics::Device;
use std::sync::atomic::{AtomicBool, Ordering};

fn lock_import(directory: &Path, source: &Path) -> io::Result<File> {
    // Validate the nearest existing ancestor *before* creating any directories.
    // This also handles a configured Desktop path through a symlink to the card.
    let target = std::path::absolute(directory)?;
    let source = source.canonicalize()?;
    for path in target.ancestors() {
        match path.canonicalize() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Ok(existing)
                if existing.starts_with(&source)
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
    fs::create_dir_all(directory)?;
    if !directory.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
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

impl Statistics {
    /// Call on a worker. One cursor, one book, at most two 65-byte source
    /// records and one 129-byte destination read per entry. Cancellation is
    /// checked per entry, excluding in-flight filesystem calls. Publication
    /// is atomic per book. Retrying after cancellation or failure is safe.
    /// Return the number of readable titles, including unchanged snapshots.
    pub(crate) fn import_device(
        &self,
        slot: &str,
        root: &Path,
        cancel: &AtomicBool,
    ) -> io::Result<usize> {
        let device = match slot {
            "x4-pro" => Device::X4Pro,
            "kindle" => Device::Kindle,
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        let directory = self.directory.as_deref().ok_or_else(|| {
            io::Error::new(io::ErrorKind::Unsupported, "desktop statistics disabled")
        })?;
        if cancel.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let mut scan = OverviewScan::open(root)?;
        // Distinguish a missing state directory from a valid, empty reader.
        root.join("statistics").symlink_metadata()?;
        let mut lock = None;
        let store = FileStore::new(directory);
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if scan.advance_with(1, |book, totals| {
                if lock.is_none() {
                    lock = Some(lock_import(directory, root)?);
                }
                store.save_device(book, device, totals)?;
                Ok(())
            })? {
                break;
            }
        }
        if scan.skipped() > 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} unreadable reader histories", scan.skipped()),
            ));
        }
        usize::try_from(scan.overview().books).map_err(io::Error::other)
    }
}
