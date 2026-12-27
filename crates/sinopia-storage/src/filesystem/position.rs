//! Replacement-rename hosts publish one synced record beside the old one.
//! Only the canonical name is committed. A crash before rename leaves the
//! old record intact, and no later open promotes an orphaned staging file.
use super::{BookId, File, FileProgressStore, Path, PathBuf, ReadingPosition, fs, io, record};
use std::{
    io::{ErrorKind, Write},
    sync::atomic::{AtomicUsize, Ordering},
};

impl FileProgressStore {
    /// Strict desktop load. Missing records are empty, but a damaged,
    /// oversized or linked record must not authorize a first save.
    /// FAT has its own single-writer rotation and backup rules.
    pub fn load_checked(&self, book: BookId) -> io::Result<Option<ReadingPosition>> {
        if self.fat {
            return Err(ErrorKind::Unsupported.into());
        }
        let path = self.path(book);
        let meta = match path.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        if !meta.is_file() || meta.len() > 64 {
            return Err(ErrorKind::InvalidData.into());
        }
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
            return Err(ErrorKind::InvalidData.into());
        }
        super::read_record(&path, record::decode)?
            .map(Some)
            .ok_or_else(|| ErrorKind::InvalidData.into())
    }

    /// Retry against the last position read from this directory. A changed
    /// position (including creation or deletion) reports AlreadyExists.
    /// An already committed target is a success without changing its mtime.
    ///
    /// Checked writers serialize using a nonblocking advisory lock and
    /// recheck immediately before publication. External programs ignoring
    /// this lock must keep the path stable during the final check and rename.
    pub fn save_if_unchanged(
        &mut self,
        book: BookId,
        expected: Option<ReadingPosition>,
        position: ReadingPosition,
    ) -> io::Result<()> {
        let _lock = self.lock_progress()?;
        let current = self.load_checked(book)?;
        if current != Some(position) {
            if current != expected {
                return Err(ErrorKind::AlreadyExists.into());
            }
            publish(&self.path(book), position, || {
                if self.load_checked(book)? != expected {
                    return Err(ErrorKind::AlreadyExists.into());
                }
                Ok(())
            })?;
        }
        // Retry the barrier even if an earlier rename succeeded but its
        // directory flush failed. Never roll a newer position back.
        #[cfg(unix)]
        _lock.sync_all()?;
        Ok(())
    }
    /// Undo a first restore under the same lock as a page turn.
    pub fn remove_if_unchanged(
        &mut self,
        book: BookId,
        expected: ReadingPosition,
    ) -> io::Result<()> {
        let _lock = self.lock_progress()?;
        if let Some(at) = self.load_checked(book)? {
            if at != expected {
                return Err(ErrorKind::AlreadyExists.into());
            }
            fs::remove_file(self.path(book))?;
        }
        #[cfg(unix)]
        _lock.sync_all()?;
        Ok(())
    }

    fn lock_progress(&self) -> io::Result<File> {
        if self.fat {
            return Err(ErrorKind::Unsupported.into());
        }
        fs::create_dir_all(&self.directory).map_err(|e| match e.kind() {
            ErrorKind::AlreadyExists => io::Error::from(ErrorKind::NotADirectory),
            _ => e,
        })?;
        // On Unix lock the directory itself: the target inode changes
        // during rename. Keep no lock metadata in the book directory.
        #[cfg(unix)]
        let lock = File::open(&self.directory)?;
        #[cfg(not(unix))]
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.directory.join("progress.lock"))?;
        lock.try_lock()?;

        Ok(lock)
    }
}

fn stage(path: &Path) -> io::Result<(PathBuf, File)> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    for _ in 0..16 {
        let counter = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = path.with_extension(format!("{}.{}.tmp", std::process::id(), counter));
        match File::create_new(&temp) {
            Ok(file) => return Ok((temp, file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(ErrorKind::WouldBlock.into())
}

pub(super) fn publish(
    path: &Path,
    position: ReadingPosition,
    check: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let (temp, mut file) = stage(path)?;
    let result = file
        .write_all(record::encode(position).as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let result = result
        .and_then(|()| check())
        .and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests;
