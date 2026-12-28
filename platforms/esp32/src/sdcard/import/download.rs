use super::{Acquisition, Pending, publish};
use crate::sdcard::download_dir;
use std::{
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
};

/// One framed acquisition on an exclusively mounted X4 card. The caller
/// verifies HTTP framing and calls finish only after a complete response.
/// Dropping a transfer or failing an append discards the unpublished file.
pub struct Download {
    root: PathBuf,
    books: PathBuf,
    pending: Option<Pending>,
    remaining: usize,
}

impl Download {
    pub const MAX_BYTES: usize = sinopia_reader::opds::catalog::DEVICE_EPUB_BYTES;

    /// The mount root is supplied by the board. No remote path is accepted.
    pub fn start(root: &Path) -> io::Result<Self> {
        let books = download_dir(root, true)?.ok_or(ErrorKind::NotADirectory)?;
        let pending = Pending::create(&books)?;
        Ok(Self {
            root: root.to_path_buf(),
            books,
            pending: Some(pending),
            remaining: Self::MAX_BYTES,
        })
    }

    /// No body buffering. A failed write poisons the whole transfer, even
    /// if the preceding chunks alone would already be a readable archive.
    pub fn append(&mut self, chunk: &[u8]) -> io::Result<()> {
        let mut pending = self.pending.take().ok_or(ErrorKind::InvalidData)?;
        self.remaining = self
            .remaining
            .checked_sub(chunk.len())
            .ok_or(ErrorKind::FileTooLarge)?;
        pending.file_mut().write_all(chunk)?;
        self.pending = Some(pending);
        Ok(())
    }

    /// Validate the staged bytes with the embedded reader. Check cancellation
    /// between archive reads, pages and shelf entries, then once more before
    /// publishing under the book's content ID. No progress or selection writes.
    pub fn finish(self, cancelled: impl Fn() -> bool) -> io::Result<PathBuf> {
        self.finish_catalog(None, cancelled)
    }

    /// Only a committed book or a verified existing copy can supply a hint.
    /// Index failure must not turn a successful publication into a retry.
    pub fn finish_catalog(
        self,
        key: Option<Acquisition>,
        cancelled: impl Fn() -> bool,
    ) -> io::Result<PathBuf> {
        let pending = self.pending.ok_or(ErrorKind::InvalidData)?;
        let check = || {
            if cancelled() {
                Err(ErrorKind::Interrupted.into())
            } else {
                Ok(())
            }
        };
        publish(
            &self.root,
            &self.books,
            pending,
            &check,
            || {
                if download_dir(&self.root, false)?.is_none() {
                    return Err(ErrorKind::NotADirectory.into());
                }
                Ok(())
            },
            |id, duplicate| {
                if let Some(key) = key
                    && !cancelled()
                {
                    let _ = key.record(&self.root, id, duplicate);
                }
            },
        )
    }
}
