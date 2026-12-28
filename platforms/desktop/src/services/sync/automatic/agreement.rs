//! The marker contains no server address, login, device name or passage text.
//! The cooperative lock is shared with the BookOrbit desktop CLI.
use super::{Account, Failure, Remote};
use sinopia::networking::Url;
use sinopia_core::{BookId, ReadingPosition};
use sinopia_kosync::{Document, Service};
use sinopia_reader::sync::Agreement;
use sinopia_storage::record;
use std::{
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
};

use Failure::{Conflict, Unavailable};

/// A local namespace, not authentication. Keep all input inside KOReader's
/// two contiguous 1 KiB samples, never a sparse prefix of a long identifier.
pub(super) fn key(value: &str) -> Result<String, Failure> {
    if value.len() > 2048 {
        return Err(Unavailable);
    }
    Document::fingerprint(Cursor::new(value))
        .map(|id| id.digest().to_owned())
        .map_err(|_| Unavailable)
}

pub(super) fn scope(
    origin: &str,
    service: Service,
    user: &str,
    book: BookId,
    document: &Document,
) -> Result<String, Failure> {
    let origin = Url::parse(origin)
        .map_err(|_| Unavailable)?
        .origin()
        .ascii_serialization();
    if user.len() > 256 || user.contains('\0') {
        return Err(Unavailable);
    }
    key(&format!(
        "sync-v1\0{service:?}\0{origin}\0{user}\0{book}\0{}",
        document.digest()
    ))
}

impl Account {
    pub(super) fn scope(&self, book: BookId, document: &Document) -> Result<String, Failure> {
        scope(&self.origin, self.service, &self.user, book, document)
    }
}

// Include every field, including timestamp-only changes. A future std hash
// format change can only disable a retry pending user review. Current-session
// GETs are always compared field by field, never by this restart fingerprint.
fn revision(remote: Option<&Remote>) -> String {
    let Some(r) = remote else {
        return "-".to_owned();
    };
    let mut hash = DefaultHasher::new();
    (
        &r.document,
        r.percentage.to_bits(),
        &r.progress,
        &r.device,
        &r.device_id,
        r.timestamp,
    )
        .hash(&mut hash);
    format!("{:016x}", hash.finish())
}

pub(super) fn regular(path: &Path) -> Result<bool, Failure> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => {
            #[cfg(unix)]
            if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
                return Err(Unavailable);
            }
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        _ => Err(Unavailable),
    }
}

pub(in crate::services::sync) struct Baseline {
    lock: File,
    lock_path: PathBuf,
    path: PathBuf,
    scope: String,
    prior: Option<String>,
    pub(super) retry: Option<(super::Ledger, super::Edit)>,
}

fn read(path: &Path, scope: &str) -> Result<Option<String>, Failure> {
    if !regular(path)? {
        return Ok(None);
    }
    let mut value = String::new();
    File::open(path)
        .map_err(|_| Unavailable)?
        .take(129)
        .read_to_string(&mut value)
        .map_err(|_| Unavailable)?;
    let (content, stamp) = value.rsplit_once(' ').ok_or(Conflict)?;
    if value.len() > 128 || stamp != key(&format!("{scope}:{content}"))? || !content.contains(' ') {
        return Err(Conflict);
    }
    Ok(Some(content.to_owned()))
}

/// Read a verified prior agreement without acquiring a session lock,
/// creating files, or contacting the service. An empty server has no passage.
pub(crate) fn confirmed(
    root: &Path,
    path: &Path,
    book: BookId,
    origin: &str,
    service: Service,
    user: &str,
) -> Result<Option<ReadingPosition>, Failure> {
    let file = File::open(path).map_err(|_| Unavailable)?;
    let document = Document::fingerprint(file).map_err(|_| Unavailable)?;
    let scope = scope(origin, service, user, book, &document)?;
    let Some(value) = read(&root.join(format!("{scope}.kosync")), &scope)? else {
        return Ok(None);
    };
    let (position, revision) = value.split_once(' ').ok_or(Conflict)?;
    if revision == "-" {
        return Ok(None);
    }
    let saved = record::decode(position)
        .filter(|p| p.chapter.is_some() && record::encode(*p) == position)
        .ok_or(Conflict)?;
    Ok(Some(saved))
}

fn local(saved: Option<ReadingPosition>) -> String {
    saved.map(record::encode).unwrap_or_else(|| "-".to_owned())
}

pub(super) fn book_lock(root: &Path, book: BookId) -> Result<(File, PathBuf), Failure> {
    fs::create_dir_all(root).map_err(|_| Unavailable)?;
    if !root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(Unavailable);
    }
    let lock_path = root.join(format!("{book}.bookorbit.lock"));
    regular(&lock_path)?;
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|_| Unavailable)?;
    lock.try_lock().map_err(|_| Conflict)?;
    Ok((lock, lock_path))
}

impl Baseline {
    pub(super) fn acquire(root: &Path, book: BookId, scope: String) -> Result<Self, Failure> {
        let (lock, lock_path) = book_lock(root, book)?;
        let path = root.join(format!("{scope}.kosync"));
        let prior = read(&path, &scope)?;
        Ok(Self {
            lock,
            lock_path,
            path,
            scope,
            prior,
            retry: None,
        })
    }
    pub(in crate::services::sync) fn check(&self) -> Result<(), Failure> {
        if let Some((ledger, edit)) = &self.retry
            && !ledger.read()?.contains(edit)
        {
            return Err(Conflict);
        }
        if !self
            .path
            .parent()
            .is_some_and(|root| root.symlink_metadata().is_ok_and(|m| m.is_dir()))
            || !regular(&self.lock_path)?
            || read(&self.path, &self.scope)? != self.prior
        {
            return Err(Conflict);
        }
        let held = self.lock.metadata().map_err(|_| Conflict)?;
        if !held.is_file() {
            return Err(Conflict);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let current = self.lock_path.symlink_metadata().map_err(|_| Conflict)?;
            if (current.dev(), current.ino()) != (held.dev(), held.ino()) {
                return Err(Conflict);
            }
        }
        Ok(())
    }
    pub(super) fn matches(&self, scope: &str) -> bool {
        self.scope == scope
    }
    pub(super) fn compare(
        &self,
        saved: Option<ReadingPosition>,
        remote: Option<&Remote>,
    ) -> Option<Agreement> {
        let (previous, rev) = self.prior.as_deref()?.split_once(' ')?;
        Some(Agreement {
            local_unchanged: previous == local(saved),
            remote_unchanged: rev == revision(remote),
            remote_was_empty: rev == "-",
        })
    }
    pub(super) fn remember(
        &mut self,
        saved: Option<ReadingPosition>,
        remote: Option<&Remote>,
    ) -> Result<(), Failure> {
        self.check()?;
        let value = format!("{} {}", local(saved), revision(remote));
        if self.prior.as_ref() == Some(&value) {
            return Ok(());
        }
        let stamp = key(&format!("{}:{value}", self.scope))?;
        let mut output = tempfile::NamedTempFile::new_in(self.path.parent().ok_or(Unavailable)?)
            .map_err(|_| Unavailable)?;
        write!(output, "{value} {stamp}")
            .and_then(|()| output.as_file().sync_all())
            .map_err(|_| Unavailable)?;
        self.check()?;
        output.persist(&self.path).map_err(|_| Unavailable)?;
        self.prior = Some(value);
        Ok(())
    }
}
