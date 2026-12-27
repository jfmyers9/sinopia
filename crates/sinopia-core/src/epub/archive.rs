use super::{
    EpubError, EpubLimits, Result,
    inflate::{BLOCK, EntryReader},
    limits::Budget,
    xml::{Event, Fragments, XmlBytes},
};
use crate::ReadAt;
use alloc::{
    string::{String, ToString},
    vec,
    vec::Vec,
};
use tinyzip::{Archive, Compression, Entry};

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

// tinyzip takes its source by value. Borrow it while collecting metadata,
// then retain the source itself for subsequent positioned payload reads.
pub(super) struct Borrowed<'a, R>(pub &'a R);
impl<R: ReadAt> ReadAt for Borrowed<'_, R> {
    type Error = R::Error;
    fn size(&self) -> core::result::Result<u64, R::Error> {
        self.0.size()
    }
    fn read_exact_at(&self, at: u64, buf: &mut [u8]) -> core::result::Result<(), R::Error> {
        self.0.read_exact_at(at, buf)
    }
}

/// The temporary, sorted index borrows the archive only during open.
pub(super) struct Files<'a, R> {
    source: &'a R,
    entries: Vec<(String, Entry<'a, Borrowed<'a, R>>)>,
    remaining: Budget,
    pub limits: EpubLimits,
}

impl<'a, R: ReadAt<Error: core::fmt::Display>> Files<'a, R> {
    pub fn new(
        source: &'a R,
        archive: &'a Archive<Borrowed<'a, R>>,
        limits: EpubLimits,
    ) -> Result<Self> {
        let count = usize::try_from(archive.entry_count()).map_err(|_| EpubError::Limit)?;
        if count > limits.archive_entries {
            return Err(EpubError::Limit);
        }
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(count)
            .map_err(|_| EpubError::Limit)?;
        let mut buffer = vec![0; 2048];
        let mut names = Budget(limits.archive_name_bytes);
        for entry in archive.entries() {
            let entry = entry?;
            let bytes = entry.read_path(&mut buffer).map_err(|e| match e {
                // The central directory range was already validated. A name
                // that cannot fit in the path buffer exceeds our path limit.
                tinyzip::Error::InvalidOffset => EpubError::Limit,
                other => other.into(),
            })?;
            let name = core::str::from_utf8(bytes).map_err(|_| EpubError::Path)?;
            entries.push((names.copy(name)?, entry));
        }
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        if entries.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err(EpubError::Archive);
        }
        Ok(Self {
            source,
            entries,
            remaining: Budget(limits.total_metadata_bytes),
            limits,
        })
    }

    fn find(&self, name: &str) -> Option<&Entry<'a, Borrowed<'a, R>>> {
        let i = self
            .entries
            .binary_search_by(|(key, _)| key.as_str().cmp(name))
            .ok()?;
        Some(&self.entries[i].1)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.find(name).is_some()
    }

    pub(super) fn resource(&self, name: &str) -> Result<Resource> {
        let entry = self
            .find(name)
            .ok_or_else(|| EpubError::Missing(name.into()))?;
        Ok(Resource {
            offset: entry.data_range()?.data_range.start,
            compressed: entry.compressed_size(),
            expanded: entry.uncompressed_size(),
            crc: entry.crc32(),
            compression: entry.compression()?,
        })
    }

    pub(super) fn blocks(
        &mut self,
        name: &str,
        limit: usize,
        mut consume: impl FnMut(&[u8], bool) -> Result<()>,
    ) -> Result<()> {
        let resource = self.resource(name)?;
        let (size, _) = resource.sizes(limit)?;
        self.remaining.charge(size)?;
        let mut input = EntryReader::new(&resource, limit)?;
        let mut block = vec![0; BLOCK.min(size.max(1))];
        let read = |at, buf: &mut [u8]| {
            self.source
                .read_exact_at(at, buf)
                .map_err(|e| EpubError::Storage(e.to_string()))
        };
        loop {
            let (n, done) = input.read(&read, &mut block)?;
            consume(&block[..n], done)?;
            if done {
                return Ok(());
            }
        }
    }

    pub fn walk(
        &mut self,
        name: &str,
        mut visit: impl FnMut(Event<'_, '_>) -> Result<()>,
    ) -> Result<()> {
        let mut xml = Fragments::default();
        self.blocks(name, self.limits.metadata_bytes, |bytes, done| {
            xml.feed(bytes, done, &mut visit)
        })
    }

    pub(super) fn remaining(&self) -> usize {
        self.remaining.0
    }

    // Optional CSS, the short mimetype and the eager API collect bytes.
    pub fn read(&mut self, name: &str, limit: usize) -> Result<String> {
        let mut output = Vec::new();
        let mut encoding = if name == "mimetype" {
            XmlBytes::Utf8
        } else {
            XmlBytes::default()
        };
        self.blocks(name, limit, |bytes, done| {
            encoding.append(bytes, done, &mut output)
        })?;
        String::from_utf8(output).map_err(|_| EpubError::Encoding)
    }
}

pub(super) type PayloadRead<'a> = dyn Fn(u64, &mut [u8]) -> Result<()> + 'a;

/// An owned ZIP descriptor keeps the payload accessible after the temporary
/// central-directory index and its borrowed tinyzip entries are dropped.
pub(super) struct Resource {
    pub(super) offset: u64,
    pub(super) compressed: u64,
    pub expanded: u64,
    pub crc: u32,
    pub(super) compression: Compression,
}

impl Resource {
    pub(super) fn sizes(&self, max_entry: usize) -> Result<(usize, usize)> {
        let size = usize::try_from(self.expanded).map_err(|_| EpubError::Limit)?;
        let compressed = usize::try_from(self.compressed).map_err(|_| EpubError::Limit)?;
        if size > max_entry || compressed > max_entry.saturating_add(max_entry / 8) {
            return Err(EpubError::Limit);
        }
        Ok((size, compressed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;

    const SAMPLE: &[u8] = include_bytes!("../../tests/fixtures/the-tide-clock.epub");

    struct SmallReads<'a>(&'a [u8], &'a Cell<usize>);

    impl ReadAt for SmallReads<'_> {
        type Error = &'static str;

        fn size(&self) -> core::result::Result<u64, Self::Error> {
            Ok(self.0.len() as u64)
        }

        fn read_exact_at(&self, at: u64, out: &mut [u8]) -> core::result::Result<(), Self::Error> {
            assert!(out.len() <= 1024);
            self.1.set(self.1.get() + out.len());
            self.0.read_exact_at(at, out).map_err(|_| "short read")
        }
    }

    #[test]
    fn footer_scan_covers_split_headers_and_the_maximum_comment() {
        for comment in [0u16, 1002, 1003, 1012, 1023, 1024, u16::MAX] {
            let mut bytes = SAMPLE.to_vec();
            bytes[SAMPLE.len() - 2..].copy_from_slice(&comment.to_le_bytes());
            bytes.resize(SAMPLE.len() + usize::from(comment), 0);
            if comment != 0 {
                // An apparent header with a truncated comment must be skipped.
                let tail = &mut bytes[SAMPLE.len() + 100..];
                tail[..4].copy_from_slice(b"PK\x05\x06");
                tail[20..22].copy_from_slice(&u16::MAX.to_le_bytes());
            }
            let read = Cell::new(0);
            let archive = Archive::open(SmallReads(&bytes, &read)).unwrap();
            assert_eq!(archive.entry_count(), 7);
            assert!(read.get() < usize::from(comment) + 3072);
        }
        let mut invalid = SAMPLE.to_vec();
        invalid.resize(SAMPLE.len() + 65536, 0);
        assert!(Archive::open(&invalid[..]).is_err());
        assert!(Archive::open(&SAMPLE[..21]).is_err());
    }

    #[test]
    fn zip64_fallback_finds_a_split_signature() {
        let (body, footer) = SAMPLE.split_at(SAMPLE.len() - 22);
        let mut bytes = body.to_vec();
        // Force fallback with a stale locator offset. The ZIP64 record
        // signature sits two bytes before the first search window.
        let mut record = vec![0; 1026];
        record[..4].copy_from_slice(b"PK\x06\x06");
        record[4..12].copy_from_slice(&1014u64.to_le_bytes());
        record[32..34].copy_from_slice(&footer[10..12]);
        record[40..44].copy_from_slice(&footer[12..16]);
        record[48..52].copy_from_slice(&footer[16..20]);
        bytes.extend(record);
        bytes.extend_from_slice(b"PK\x06\x07");
        bytes.extend_from_slice(&[0; 12]);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        let mut footer = footer.to_vec();
        footer[10..12].copy_from_slice(&u16::MAX.to_le_bytes());
        bytes.extend(footer);
        let read = Cell::new(0);
        let archive = Archive::open(SmallReads(&bytes, &read)).unwrap();
        assert!(archive.find_file("OPS/package/book.opf").is_ok());
    }
}
