//! Best-effort, local EPUB cache. Cache records are disposable. Nothing in
//! the progress format or the archive depends on their continued existence.
use crate::BookId;
use alloc::vec::Vec;

/// Upper bound including the cache key and checksum. Adapters should reject
/// larger records before allocating storage for them.
pub const MAX_CACHE_RECORD: usize = 6142;

/// A storage adapter may evict any record, including by mapping keys to
/// fixed slots. Return None on read errors and ignore failed writes. The
/// core checks the full key and CRC before interpreting a returned record.
pub trait ReaderCache {
    fn load(&self, key: CacheKey) -> Option<Vec<u8>>;
    fn store(&self, key: CacheKey, record: &[u8]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CacheKey {
    scope: u64,
    block: Option<u32>,
}

impl CacheKey {
    /// Reserve separate slots for page indexes. Consecutive blocks occupy
    /// consecutive slots. Both slot counts must be positive and their sum
    /// must fit in u32.
    pub fn slot(self, text_slots: u32, index_slots: u32) -> u32 {
        let hash = (self.scope ^ (self.scope >> 32)) as u32;
        match self.block {
            Some(n) => ((u64::from(hash) + u64::from(n)) % u64::from(text_slots)) as u32,
            None => text_slots + hash % index_slots,
        }
    }

    fn scope(mut book: BookId, chapter: usize) -> BookId {
        // Bump when normalization, block boundaries or record format change.
        // Keep cache slot IDs stable across the app rename.
        book.feed(b"rustle-cache-v2");
        book.feed(&(chapter as u32).to_le_bytes());
        book
    }

    pub(crate) fn text(book: BookId, chapter: usize, block: usize) -> Self {
        Self {
            scope: Self::scope(book, chapter).0,
            block: Some(block as u32),
        }
    }

    pub(crate) fn layout(book: BookId, chapter: usize, layout: u64) -> Self {
        let mut id = Self::scope(book, chapter);
        id.feed(&layout.to_le_bytes());
        Self {
            scope: id.0,
            block: None,
        }
    }

    fn header(self) -> [u8; 12] {
        let mut header = [0; 12];
        header[..8].copy_from_slice(&self.scope.to_le_bytes());
        header[8..].copy_from_slice(&self.block.unwrap_or(u32::MAX).to_le_bytes());
        header
    }

    pub(crate) fn write(self, cache: &dyn ReaderCache, mut data: Vec<u8>) {
        if data.len() > MAX_CACHE_RECORD - 16 {
            return;
        }
        data.extend_from_slice(&self.header());
        data.extend_from_slice(&crc32fast::hash(&data).to_le_bytes());
        cache.store(self, &data);
    }

    pub(crate) fn read(self, cache: &dyn ReaderCache) -> Option<Vec<u8>> {
        let mut data = cache.load(self)?;
        let n = data.len().checked_sub(16)?;
        if data.len() > MAX_CACHE_RECORD
            || data[n..n + 12] != self.header()
            || data[n + 12..] != crc32fast::hash(&data[..n + 12]).to_le_bytes()
        {
            return None;
        }
        data.truncate(n);
        Some(data)
    }
}
