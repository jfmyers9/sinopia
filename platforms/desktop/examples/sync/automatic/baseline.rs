//! One cooperative writer per local book, even across different accounts.
//! The lock spans reading. Manual reviews and other readers must stay closed.
use super::{Account, CHANGED, LOCAL, REVIEW};
use sinopia::networking::Url;
use sinopia_core::{BookId, ReadingPosition};
use sinopia_kosync::Document;
use sinopia_storage::record;
use std::{
    fs::{self, File},
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
};

pub(super) struct Baseline {
    lock: File,
    lock_path: PathBuf,
    path: PathBuf,
    scope: String,
    prior: Option<String>,
}

// Use the existing KO digest only on short, delimited identifiers. Its first
// two 1 KiB samples are contiguous. Never sample a prefix of a long account.
// This is a local namespace and change detector, not an authentication key.
fn key(value: &str) -> Result<String, String> {
    if value.len() > 2048 {
        return Err(REVIEW.into());
    }
    Document::fingerprint(Cursor::new(value))
        .map(|id| id.digest().to_owned())
        .map_err(|_| LOCAL.to_owned())
}

fn scope(account: &Account<'_>, book: BookId, document: &Document) -> Result<String, String> {
    let origin = Url::parse(account.origin).map_err(|_| REVIEW)?.origin();
    if account.user.len() > 256 || account.user.contains('\0') {
        return Err(REVIEW.into());
    }
    key(&format!(
        "bookorbit-v1\0{}\0{}\0{book}\0{}",
        origin.ascii_serialization(),
        account.user,
        document.digest()
    ))
}

fn regular(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Ok(meta) if meta.is_file() => {
            #[cfg(unix)]
            if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(true)
        }
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

fn read(path: &Path) -> io::Result<Option<String>> {
    if !regular(path)? {
        return Ok(None);
    }
    let mut value = String::new();
    File::open(path)?.take(33).read_to_string(&mut value)?;
    if value.len() != 32 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(value))
}

impl Baseline {
    pub(super) fn acquire(
        state: &Path,
        account: &Account<'_>,
        book: BookId,
        document: &Document,
    ) -> Result<Self, String> {
        let scope = scope(account, book, document)?;
        fs::create_dir_all(state).map_err(|_| LOCAL)?;
        if !state.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err(LOCAL.into());
        }
        let lock_path = state.join(format!("{book}.bookorbit.lock"));
        regular(&lock_path).map_err(|_| LOCAL)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|_| LOCAL)?;
        lock.try_lock()
            .map_err(|_| "Another reading session may be syncing this book.")?;
        let path = state.join(format!("{scope}.bookorbit"));
        let prior = read(&path).map_err(|_| LOCAL)?;
        Ok(Self {
            lock,
            lock_path,
            path,
            scope,
            prior,
        })
    }

    pub(super) fn unchanged(&self) -> bool {
        if !self
            .path
            .parent()
            .is_some_and(|p| p.symlink_metadata().is_ok_and(|m| m.is_dir()))
            || !regular(&self.lock_path).unwrap_or(false)
        {
            return false;
        }
        // Replacing the directory or unlinking the lock invalidates exclusivity.
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let (Ok(held), Ok(current)) = (self.lock.metadata(), self.lock_path.symlink_metadata())
            else {
                return false;
            };
            if (held.dev(), held.ino()) != (current.dev(), current.ino()) {
                return false;
            }
        }
        read(&self.path).is_ok_and(|now| now == self.prior)
    }

    pub(super) fn check_account(
        &self,
        account: &Account<'_>,
        book: BookId,
        document: &Document,
    ) -> Result<(), String> {
        if scope(account, book, document)? != self.scope || !self.unchanged() {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    fn mark(&self, position: ReadingPosition) -> Result<String, String> {
        key(&format!("{}:{}", self.scope, record::encode(position)))
    }

    pub(super) fn known(&self) -> bool {
        self.prior.is_some()
    }

    pub(super) fn matches(&self, position: ReadingPosition) -> bool {
        self.mark(position)
            .is_ok_and(|mark| self.prior.as_ref() == Some(&mark))
    }

    pub(super) fn remember(&mut self, position: ReadingPosition) -> Result<(), String> {
        let value = self.mark(position)?;
        if !self.unchanged() {
            return Err(CHANGED.into());
        }
        if self.prior.as_ref() == Some(&value) {
            return Ok(());
        }
        let mut file =
            tempfile::NamedTempFile::new_in(self.path.parent().ok_or(LOCAL)?).map_err(|_| LOCAL)?;
        file.write_all(value.as_bytes())
            .and_then(|()| file.as_file().sync_all())
            .map_err(|_| LOCAL)?;
        file.persist(&self.path).map_err(|_| LOCAL)?;
        self.prior = Some(value);
        Ok(())
    }
}
