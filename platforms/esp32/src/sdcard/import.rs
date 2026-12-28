//! SD acquisition on a single-writer card. No URL, server filename,
//! credentials or reader state enter this path. Production downloads
//! stay under Sinopia. Only the marked host fixture can stage in /Books.
#[cfg(feature = "catalog")]
mod download;
#[cfg(feature = "catalog")]
mod index;
#[cfg(feature = "catalog")]
mod local;
#[cfg(feature = "catalog")]
pub use index::Acquisition;
#[cfg(all(test, not(target_os = "espidf")))]
mod tests;
#[cfg(feature = "catalog")]
pub use download::Download;
use sinopia_device::validate;

use alloc::format;
use std::{
    fs::{self, File},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

#[cfg(not(target_os = "espidf"))]
use std::io::{Read, Write};
#[cfg(not(target_os = "espidf"))]
pub const MAX_BYTES: usize = 64 << 20;
#[cfg(not(target_os = "espidf"))]
const CHUNK: usize = 4096;
#[cfg(not(target_os = "espidf"))]
const MARKER: &[u8] = b"sinopia-x4-test\n";

/// Stream a complete, already framed acquisition into an existing /Books.
/// Require the exact disposable SINOPIA.TST marker. Return the published
/// path for a normal shelf rescan. An existing BookId filename is a conflict,
/// never a reason to overwrite a different edition or pick a new filename.
///
/// The caller bounds individual blocking reads. Check cancellation before
/// and after each read, during validation, and before publication. Return
/// Interrupted on cancellation, FileTooLarge on a byte limit, InvalidData
/// for a length mismatch or unreadable book, AlreadyExists on a collision.
#[cfg(not(target_os = "espidf"))]
pub fn stage(
    root: &Path,
    mut body: impl Read,
    declared: Option<u64>,
    limit: usize,
    cancelled: impl Fn() -> bool,
) -> io::Result<PathBuf> {
    let limit = limit.min(MAX_BYTES);
    if declared.is_some_and(|len| len > limit as u64) {
        return Err(ErrorKind::FileTooLarge.into());
    }
    let check = || {
        if cancelled() {
            Err(io::Error::from(ErrorKind::Interrupted))
        } else {
            Ok(())
        }
    };
    check()?;
    let books = root.join("Books");
    fixture(root, &books)?;
    let mut pending = Pending::create(&books)?;
    let expected = declared.map(|len| len as usize);
    let mut left = expected.unwrap_or(limit);
    let mut buf = [0; CHUNK];
    loop {
        check()?;
        let allowance = (left + 1).min(CHUNK);
        let result = body.read(&mut buf[..allowance]);
        check()?;
        let n = result?;
        if n > allowance || expected.is_some() && (n > left || n == 0 && left != 0) {
            return Err(ErrorKind::InvalidData.into());
        }
        if n == 0 {
            break;
        }
        left = left.checked_sub(n).ok_or(ErrorKind::FileTooLarge)?;
        pending.file_mut().write_all(&buf[..n])?;
    }
    publish(
        root,
        &books,
        pending,
        &check,
        || fixture(root, &books),
        |_, _| {},
    )
}

fn publish(
    root: &Path,
    books: &Path,
    mut pending: Pending,
    check: &dyn Fn() -> io::Result<()>,
    verify_directory: impl FnOnce() -> io::Result<()>,
    completed: impl FnOnce(sinopia_core::BookId, bool),
) -> io::Result<PathBuf> {
    check()?;
    pending.file_mut().sync_all()?;
    check()?;
    let id = validate::book(pending.file_mut(), check)?;
    check()?;
    let filename = format!("{id}.epub");
    // Include the staging entry in the shelf's existing 4096-entry / 64
    // directory budget. It occupies exactly the future book's one slot.
    let mut card = super::Card::new(root);
    card.mounted_shelf = true;
    super::scan_dirs(&card, check)?;
    check()?;
    // Reject FAT case aliases even on a case-sensitive host.
    let mut duplicate = false;
    for (i, entry) in fs::read_dir(books)?.enumerate() {
        check()?;
        if i >= 4096 {
            return Err(ErrorKind::InvalidData.into());
        }
        if entry?.file_name().eq_ignore_ascii_case(&filename) {
            duplicate = true;
            break;
        }
    }
    check()?;
    if duplicate {
        drop(pending);
        completed(id, true);
        return Err(ErrorKind::AlreadyExists.into());
    }
    verify_directory()?;
    let destination = books.join(filename);
    pending.publish(&destination)?;
    // Close the staging handle and remove the temporary host hard link.
    drop(pending);
    completed(id, false);
    Ok(destination)
}

#[cfg(not(target_os = "espidf"))]
fn fixture(root: &Path, books: &Path) -> io::Result<()> {
    let marker = root.join("SINOPIA.TST");
    if root.symlink_metadata()?.is_dir()
        && books.symlink_metadata()?.is_dir()
        && marker.symlink_metadata()?.is_file()
    {
        let mut buf = [0; MARKER.len()];
        let mut file = File::open(marker)?;
        file.read_exact(&mut buf)?;
        if buf == MARKER && file.read(&mut [0])? == 0 {
            return Ok(());
        }
    }
    Err(ErrorKind::PermissionDenied.into())
}

struct Pending {
    path: PathBuf,
    file: Option<File>,
}

impl Pending {
    fn create(books: &Path) -> io::Result<Self> {
        // FAT 8.3, never an EPUB. Skip leftovers after a process crash
        // without assuming ownership or scanning unbounded slot names.
        for slot in 0..8 {
            let path = books.join(format!("SINO{slot:04}.TMP"));
            match File::create_new(&path) {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file: Some(file),
                    });
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(ErrorKind::AlreadyExists.into())
    }

    fn file_mut(&mut self) -> &mut File {
        self.file.as_mut().expect("staging file open")
    }

    #[cfg(not(target_os = "espidf"))]
    fn owned(&self) -> io::Result<bool> {
        let now = self.path.symlink_metadata()?;
        if !now.is_file() {
            return Ok(false);
        }
        let original = self.file.as_ref().expect("staging file open").metadata()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Ok(now.dev() == original.dev() && now.ino() == original.ino())
        }
        #[cfg(not(unix))]
        {
            Ok(now.len() == original.len() && now.created().ok() == original.created().ok())
        }
    }

    #[cfg(not(target_os = "espidf"))]
    fn publish(&mut self, destination: &Path) -> io::Result<()> {
        if !self.owned()? {
            return Err(ErrorKind::InvalidData.into());
        }
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&self.file_mut().metadata()?) != 1 {
            return Err(ErrorKind::InvalidData.into());
        }
        // Native hosts can publish atomically without replacement. FAT
        // lacks hard links, so use a same-directory rename there under
        // the exclusive card ownership contract. No callbacks in between.
        match fs::hard_link(&self.path, destination) {
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::Unsupported | ErrorKind::PermissionDenied
                ) =>
            {
                self.rename_on_fat(destination)
            }
            result => result,
        }
    }

    #[cfg(target_os = "espidf")]
    fn publish(&mut self, destination: &Path) -> io::Result<()> {
        // VFS link copies bytes and would expose an incomplete book. FAT
        // f_rename refuses replacement and requires closed file handles.
        drop(self.file.take());
        // Disarm Drop after a successful move. On error we still own the
        // closed temporary file, so remove it before returning.
        self.rename_on_fat(destination).inspect_err(|_| {
            let _ = fs::remove_file(&self.path);
        })
    }

    fn rename_on_fat(&self, destination: &Path) -> io::Result<()> {
        #[cfg(target_os = "espidf")]
        let metadata = destination.metadata();
        #[cfg(not(target_os = "espidf"))]
        let metadata = destination.symlink_metadata();
        match metadata {
            Ok(_) => Err(ErrorKind::AlreadyExists.into()),
            Err(e) if e.kind() == ErrorKind::NotFound => fs::rename(&self.path, destination),
            Err(e) => Err(e),
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        #[cfg(not(target_os = "espidf"))]
        if !self.owned().unwrap_or(false) {
            return;
        }
        if let Some(file) = self.file.take() {
            drop(file);
            let _ = fs::remove_file(&self.path);
        }
    }
}
