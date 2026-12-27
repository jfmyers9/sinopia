//! Bounded restart hints for opted-in sends. No path, URL, credentials,
//! quotation or network endpoint is restored from this file. A retry must
//! originate from a fresh opening with the same edition and canonical save.
use super::{Account, Conflict, Failure, ReadingPosition, Service, Unavailable, agreement, record};
use crate::services::sync::Stamp;
use sinopia_core::BookId;
use std::{
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

const CAPACITY: usize = 256;
const MAX_BYTES: u64 = 20 << 10;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Edit {
    pub book: BookId,
    pub at: ReadingPosition,
    pub edition: Edition,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Edition(u64);

impl Edition {
    pub(crate) fn read(path: &Path) -> Result<Self, Failure> {
        Ok(Self::from_stamp(
            &Stamp::read(path).map_err(|_| Unavailable)?,
        ))
    }
    pub(super) fn from_stamp(stamp: &Stamp) -> Self {
        let mut h = DefaultHasher::new();
        (stamp.len, stamp.modified).hash(&mut h);
        #[cfg(unix)]
        stamp.identity.hash(&mut h);
        #[cfg(not(unix))]
        stamp.created.hash(&mut h);
        Self(h.finish())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Ledger(PathBuf);

impl Ledger {
    pub(crate) fn for_account(root: &Path, account: &Account) -> Result<Self, Failure> {
        Self::new(root, &account.origin, account.service, &account.user)
    }
    pub(super) fn new(
        root: &Path,
        origin: &str,
        service: Service,
        user: &str,
    ) -> Result<Self, Failure> {
        let key = agreement::key(&format!("pending-v1\0{service:?}\0{origin}\0{user}"))?;
        Ok(Self(root.join(format!("{key}.pending-sync-v1"))))
    }
    fn root(&self) -> Result<&Path, Failure> {
        let dir = self.0.parent().ok_or(Unavailable)?;
        match dir.symlink_metadata() {
            Ok(m) if m.is_dir() => Ok(dir),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(dir),
            _ => Err(Unavailable),
        }
    }

    // A checksum protects against accidentally interpreting corrupted
    // bytes as a first local turn. Never use this as authorization.
    fn checksum(&self, payload: &str) -> u64 {
        let mut h = DefaultHasher::new();
        (self.0.file_name(), payload).hash(&mut h);
        h.finish()
    }

    pub(crate) fn read(&self) -> Result<Vec<Edit>, Failure> {
        self.root()?;
        if !agreement::regular(&self.0)? {
            return Ok(Vec::new());
        }
        let mut text = String::new();
        text.try_reserve_exact(MAX_BYTES as usize + 1)
            .map_err(|_| Unavailable)?;
        File::open(&self.0)
            .map_err(|_| Unavailable)?
            .take(MAX_BYTES + 1)
            .read_to_string(&mut text)
            .map_err(|_| Unavailable)?;
        let (sum, data) = text.split_once('\n').ok_or(Conflict)?;
        if text.len() > MAX_BYTES as usize || sum != format!("{:016x}", self.checksum(data)) {
            return Err(Conflict);
        }
        let mut entries = Vec::<Edit>::new();
        entries
            .try_reserve_exact(CAPACITY)
            .map_err(|_| Unavailable)?;
        for line in data.lines() {
            let (id, rest) = line.split_once(' ').ok_or(Conflict)?;
            let (position, stamp) = rest.split_once(' ').ok_or(Conflict)?;
            let book = BookId::from_key(id).ok_or(Conflict)?;
            let at = record::decode(position)
                .filter(|p| p.chapter.is_some() && record::encode(*p) == position)
                .ok_or(Conflict)?;
            let edition = Edition(u64::from_str_radix(stamp, 16).map_err(|_| Conflict)?);
            if entries.len() >= CAPACITY || entries.iter().any(|e| e.book == book) {
                return Err(Conflict);
            }
            entries.push(Edit { book, at, edition });
        }
        Ok(entries)
    }

    pub(crate) fn remember(&self, edit: Edit) -> Result<(), Failure> {
        self.update(edit, true)
    }

    pub(crate) fn confirm(&self, edit: Edit) -> Result<(), Failure> {
        if !agreement::regular(&self.0)? {
            return Ok(());
        }
        self.update(edit, false)
    }

    fn update(&self, edit: Edit, add: bool) -> Result<(), Failure> {
        let dir = self.root()?;
        fs::create_dir_all(dir).map_err(|_| Unavailable)?;
        let lock = self.0.with_extension("pending-sync-lock");
        agreement::regular(&lock)?;
        let guard = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock)
            .map_err(|_| Unavailable)?;
        guard.try_lock().map_err(|_| Unavailable)?;
        let mut entries = self.read()?;
        if add {
            if entries.contains(&edit) {
                return Ok(());
            }
            entries.retain(|e| e.book != edit.book);
            if entries.len() >= CAPACITY {
                return Err(Unavailable);
            }
            entries.try_reserve(1).map_err(|_| Unavailable)?;
            entries.push(edit);
        } else {
            if !entries.contains(&edit) {
                return Ok(());
            }
            entries.retain(|e| e != &edit);
        }
        if entries.is_empty() {
            return fs::remove_file(&self.0).map_err(|_| Unavailable);
        }
        let mut data = String::new();
        data.try_reserve_exact(MAX_BYTES as usize)
            .map_err(|_| Unavailable)?;
        for e in entries {
            use std::fmt::Write;
            writeln!(
                data,
                "{} {} {:016x}",
                e.book,
                record::encode(e.at),
                e.edition.0
            )
            .map_err(|_| Unavailable)?;
        }
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|_| Unavailable)?;
        writeln!(file, "{:016x}", self.checksum(&data))
            .and_then(|_| file.write_all(data.as_bytes()))
            .and_then(|_| file.as_file().sync_all())
            .map_err(|_| Unavailable)?;
        file.persist(&self.0).map_err(|_| Unavailable)?;
        Ok(())
    }
}
