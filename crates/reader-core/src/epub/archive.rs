use super::{EpubError, Result};
use crate::ReadAt;
use alloc::{
    borrow::Cow,
    collections::BTreeMap,
    string::{String, ToString},
    vec,
};
use miniz_oxide::inflate::decompress_to_vec_with_limit;
use tinyzip::{Archive, Compression, Entry};

const MIB: usize = 1024 * 1024;

impl<E: core::fmt::Display> From<tinyzip::Error<E>> for EpubError {
    fn from(error: tinyzip::Error<E>) -> Self {
        match error {
            tinyzip::Error::Io(e) => Self::Storage(e.to_string()),
            tinyzip::Error::StrongEncryption | tinyzip::Error::MaskedLocalHeaders => {
                Self::Encrypted
            }
            tinyzip::Error::UnsupportedCompression(_) => Self::Compression,
            _ => Self::Archive,
        }
    }
}

/// Keep an index of the central directory. Read only package files and
/// linear spine documents, never extracting archive paths to the filesystem.
pub(super) struct Files<'a, R> {
    data: Option<&'a [u8]>,
    entries: BTreeMap<String, Entry<'a, R>>,
    remaining: usize,
}

impl<'a, R: ReadAt<Error: core::fmt::Display>> Files<'a, R> {
    pub fn new(data: Option<&'a [u8]>, archive: &'a Archive<R>) -> Result<Self> {
        if archive.entry_count() > 16384 {
            return Err(EpubError::Limit);
        }
        let mut entries = BTreeMap::new();
        let mut buffer = [0; 2048];
        let mut names = 0;
        for entry in archive.entries() {
            let entry = entry?;
            let name =
                core::str::from_utf8(entry.read_path(&mut buffer)?).map_err(|_| EpubError::Path)?;
            names += name.len();
            if names > 2 * MIB {
                return Err(EpubError::Limit);
            }
            if entries.insert(String::from(name), entry).is_some() {
                return Err(EpubError::Archive);
            }
        }
        Ok(Self {
            data,
            entries,
            remaining: 32 * MIB,
        })
    }

    pub fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    pub fn read(&mut self, name: &str) -> Result<Cow<'a, str>> {
        let entry = self
            .entries
            .get(name)
            .ok_or_else(|| EpubError::Missing(name.into()))?;
        let size = usize::try_from(entry.uncompressed_size()).map_err(|_| EpubError::Limit)?;
        if size > 8 * MIB || entry.compressed_size() > 9 * MIB as u64 {
            return Err(EpubError::Limit);
        }
        self.remaining = self.remaining.checked_sub(size).ok_or(EpubError::Limit)?;
        let compression = entry.compression()?;
        let raw = if let Some(data) = self.data {
            // Keep stored entries borrowed when the archive is already in RAM.
            let range = entry.data_range()?.data_range;
            Cow::Borrowed(
                data.get(range.start as usize..range.end as usize)
                    .ok_or(EpubError::Archive)?,
            )
        } else {
            let mut bytes = vec![0; entry.compressed_size() as usize];
            entry.read_to_slice(&mut bytes)?;
            Cow::Owned(bytes)
        };
        let bytes = match compression {
            Compression::Stored => raw,
            Compression::Deflated => Cow::Owned(
                decompress_to_vec_with_limit(&raw, size).map_err(|_| EpubError::Archive)?,
            ),
        };
        if bytes.len() != size || crc32fast::hash(&bytes) != entry.crc32() {
            return Err(EpubError::Archive);
        }
        match bytes {
            Cow::Borrowed(bytes) => core::str::from_utf8(bytes)
                .map(Cow::Borrowed)
                .map_err(|_| EpubError::Encoding),
            Cow::Owned(bytes) => String::from_utf8(bytes)
                .map(Cow::Owned)
                .map_err(|_| EpubError::Encoding),
        }
    }
}
