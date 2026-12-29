//! Host-stamped acceleration data. The host must verify the source file
//! identities before restoring. The CRC detects damage, not substitutions.
//! Treat every cached offset as untrusted even after checksum validation.
use super::*;

const MAGIC: &[u8; 4] = b"SDC1";

impl<I: ReadAt, D: ReadAt> StarDict<I, D> {
    /// Serialize sparse offsets and optional prefixes for the host to
    /// store alongside its source stamps. Less than 64 KiB, including CRC.
    pub fn checkpoints(&self) -> Result<Vec<u8>, LookupError> {
        let mut bytes = Vec::new();
        let indexes = core::iter::once(&self.index).chain(self.synonyms.as_ref());
        let size = indexes
            .clone()
            .map(|i| 8 + i.offsets.len() * 4 + i.keys.len() * 4)
            .sum::<usize>();
        bytes
            .try_reserve_exact(12 + size)
            .map_err(|_| LookupError::Limit)?;
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&self.metadata.crc.to_le_bytes());
        for index in indexes {
            bytes.extend_from_slice(&index.len.to_le_bytes());
            bytes.extend_from_slice(&(index.keys.len() as u32).to_le_bytes());
            for offset in &index.offsets {
                bytes.extend_from_slice(&offset.to_le_bytes());
            }
            for key in &index.keys {
                bytes.extend_from_slice(key);
            }
        }
        bytes.extend_from_slice(&crc32fast::hash(&bytes).to_le_bytes());
        Ok(bytes)
    }
}

fn take(bytes: &mut &[u8]) -> Result<[u8; 4], LookupError> {
    let (value, tail) = bytes.split_first_chunk().ok_or(LookupError::Index)?;
    *bytes = tail;
    Ok(*value)
}

impl<I: ReadAt, D: ReadAt> StarDictOpen<I, D> {
    /// Reopen a validated dictionary without scanning its indexes. Attach
    /// the same .syn first and verify source identity in the host. On a
    /// stale or damaged cache start a fresh validation job instead.
    pub fn restore(mut self, cache: &[u8]) -> Result<StarDict<I, D>, LookupError> {
        if self.validated != 0 || self.error.is_some() || cache.len() > 65536 {
            return Err(LookupError::Index);
        }
        let (mut bytes, crc) = cache.split_last_chunk().ok_or(LookupError::Index)?;
        if crc32fast::hash(bytes) != u32::from_le_bytes(*crc)
            || take(&mut bytes)? != *MAGIC
            || u32::from_le_bytes(take(&mut bytes)?) != self.metadata.crc
        {
            return Err(LookupError::Index);
        }
        self.accelerate();
        for (i, index) in core::iter::once(&mut self.index)
            .chain(self.synonyms.as_mut())
            .enumerate()
        {
            if u32::from_le_bytes(take(&mut bytes)?) != index.len {
                return Err(LookupError::Index);
            }
            let keys = u32::from_le_bytes(take(&mut bytes)?) as usize;
            let count = index.words.div_ceil(STRIDE);
            if keys != 0 && keys != count {
                return Err(LookupError::Index);
            }
            // Adjacent offsets must hold precisely one block's worth of
            // records, allowing for a shorter final block.
            let fields = if i == 0 { 8 } else { 4 };
            let mut start = 0;
            for block in 0..=count {
                let end = if block == count {
                    index.len
                } else {
                    let offset = u32::from_le_bytes(take(&mut bytes)?);
                    index.offsets.push(offset);
                    offset
                };
                let n = if block == 0 {
                    0
                } else {
                    STRIDE.min(index.words - (block - 1) * STRIDE)
                };
                let span = end.checked_sub(start).ok_or(LookupError::Index)? as usize;
                if !(n * (2 + fields)..=n * (MAX_WORD_BYTES + 1 + fields)).contains(&span) {
                    return Err(LookupError::Index);
                }
                start = end;
            }
            let mut previous = [0; 4];
            for _ in 0..keys {
                let key = take(&mut bytes)?;
                if key[0] == 0 || key < previous {
                    return Err(LookupError::Index);
                }
                if index.keys.capacity() != 0 {
                    index.keys.push(key);
                }
                previous = key;
            }
        }
        if !bytes.is_empty() {
            return Err(LookupError::Index);
        }
        self.publish()
    }
}
