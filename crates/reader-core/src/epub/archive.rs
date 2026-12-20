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
    pub(super) max_entry: usize,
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
            max_entry: 8 * MIB,
        })
    }

    pub fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    pub(super) fn resource(&self, name: &str) -> Result<Resource> {
        let entry = self
            .entries
            .get(name)
            .ok_or_else(|| EpubError::Missing(name.into()))?;
        Ok(Resource {
            offset: entry.data_range()?.data_range.start,
            compressed: entry.compressed_size(),
            expanded: entry.uncompressed_size(),
            crc: entry.crc32(),
            compression: entry.compression()?,
        })
    }

    pub fn read(&mut self, name: &str) -> Result<Cow<'a, str>> {
        let entry = self
            .entries
            .get(name)
            .ok_or_else(|| EpubError::Missing(name.into()))?;
        let resource = self.resource(name)?;
        let (size, compressed) = resource.sizes(self.max_entry)?;
        self.remaining = self.remaining.checked_sub(size).ok_or(EpubError::Limit)?;
        let raw = if let Some(data) = self.data {
            let at = usize::try_from(resource.offset).map_err(|_| EpubError::Archive)?;
            Cow::Borrowed(
                data.get(at..)
                    .and_then(|s| s.get(..compressed))
                    .ok_or(EpubError::Archive)?,
            )
        } else {
            let mut bytes = vec![0; compressed];
            entry.read_to_slice(&mut bytes)?;
            Cow::Owned(bytes)
        };
        resource.decode(raw, size)
    }
}

pub(super) type PayloadRead<'a> = dyn Fn(u64, &mut [u8]) -> Result<()> + 'a;

/// An owned ZIP descriptor keeps the payload accessible after the temporary
/// central-directory index and its borrowed tinyzip entries are dropped.
pub(super) struct Resource {
    offset: u64,
    compressed: u64,
    pub expanded: u64,
    pub crc: u32,
    compression: Compression,
}

impl Resource {
    fn sizes(&self, max_entry: usize) -> Result<(usize, usize)> {
        let size = usize::try_from(self.expanded).map_err(|_| EpubError::Limit)?;
        let compressed = usize::try_from(self.compressed).map_err(|_| EpubError::Limit)?;
        if size > max_entry || compressed > max_entry.saturating_add(max_entry / 8) {
            return Err(EpubError::Limit);
        }
        Ok((size, compressed))
    }

    // The decoder only sees the current entry's input range. Keep reads
    // bounded independently of the size of the chapter. Phase 1 still
    // collects the input before decoding it.
    pub fn read(&self, read_at: &PayloadRead<'_>, limit: usize) -> Result<String> {
        let (size, compressed) = self.sizes(limit)?;
        let mut raw = vec![0; compressed];
        let mut at = self.offset;
        for block in raw.chunks_mut(8192) {
            read_at(at, block)?;
            at += block.len() as u64;
        }
        Ok(self.decode(Cow::Owned(raw), size)?.into_owned())
    }

    fn decode<'a>(&self, raw: Cow<'a, [u8]>, size: usize) -> Result<Cow<'a, str>> {
        let bytes = match self.compression {
            Compression::Stored => raw,
            Compression::Deflated => Cow::Owned(
                decompress_to_vec_with_limit(&raw, size).map_err(|_| EpubError::Archive)?,
            ),
        };
        if bytes.len() != size || crc32fast::hash(&bytes) != self.crc {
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
