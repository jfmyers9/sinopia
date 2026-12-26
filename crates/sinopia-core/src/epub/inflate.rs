//! A positioned ZIP entry reader. Only the input block and the DEFLATE
//! dictionary survive between calls. Validate the directory's sizes and CRC
//! before releasing the final block.
use super::{
    EpubError, Result,
    archive::{PayloadRead, Resource},
};
use alloc::{boxed::Box, vec};
use miniz_oxide::inflate::{
    TINFLStatus,
    core::{DecompressorOxide, TINFL_LZ_DICT_SIZE, decompress_with_limit, inflate_flags},
};
use tinyzip::Compression;

pub(super) const BLOCK: usize = 4096;

pub(super) struct EntryReader {
    at: u64,
    left: usize,
    remaining: usize,
    crc: crc32fast::Hasher,
    expected: u32,
    deflate: Option<Deflate>,
}

struct Deflate {
    state: Box<DecompressorOxide>,
    dictionary: Box<[u8]>,
    output_at: usize,
    input: Box<[u8]>,
    start: usize,
    end: usize,
}

impl EntryReader {
    pub fn new(entry: &Resource, limit: usize) -> Result<Self> {
        let (expanded, compressed) = entry.sizes(limit)?;
        let deflate = match entry.compression {
            Compression::Stored if expanded != compressed => return Err(EpubError::Archive),
            Compression::Stored => None,
            Compression::Deflated => Some(Deflate {
                // Allocate the history separately. InflateState::new_boxed
                // can put the whole dictionary on a small reader stack first.
                state: Box::default(),
                dictionary: vec![0; TINFL_LZ_DICT_SIZE].into_boxed_slice(),
                output_at: 0,
                input: vec![0; BLOCK].into_boxed_slice(),
                start: 0,
                end: 0,
            }),
        };
        Ok(Self {
            at: entry.offset,
            left: compressed,
            remaining: expanded,
            crc: crc32fast::Hasher::new(),
            expected: entry.crc,
            deflate,
        })
    }

    pub fn read(&mut self, read: &PayloadRead<'_>, out: &mut [u8]) -> Result<(usize, bool)> {
        self.read_blocks(read, out, false)
    }

    // One inflate step can yield without any output, e.g. empty DEFLATE
    // blocks. Let interactive scans return control before fetching more.
    pub fn read_blocks(
        &mut self,
        read: &PayloadRead<'_>,
        out: &mut [u8],
        single: bool,
    ) -> Result<(usize, bool)> {
        let mut written = 0;
        let done = if let Some(d) = &mut self.deflate {
            loop {
                if d.start == d.end && self.left > 0 {
                    d.end = self.left.min(d.input.len());
                    read(self.at, &mut d.input[..d.end])?;
                    self.left -= d.end;
                    self.at += d.end as u64;
                    d.start = 0;
                }
                let flags = if self.left > 0 {
                    inflate_flags::TINFL_FLAG_HAS_MORE_INPUT
                } else {
                    0
                };
                let (status, consumed, produced) = decompress_with_limit(
                    &mut d.state,
                    &d.input[d.start..d.end],
                    &mut d.dictionary,
                    d.output_at,
                    out.len() - written,
                    flags,
                );
                let end = d.output_at + produced;
                out[written..written + produced].copy_from_slice(&d.dictionary[d.output_at..end]);
                d.output_at = end % TINFL_LZ_DICT_SIZE;
                d.start += consumed;
                written += produced;
                match status {
                    TINFLStatus::Done if d.start == d.end && self.left == 0 => break true,
                    TINFLStatus::HasMoreOutput | TINFLStatus::NeedsMoreInput
                        if consumed > 0 || produced > 0 =>
                    {
                        if single || written == out.len() {
                            break false;
                        }
                    }
                    _ => return Err(EpubError::Archive),
                }
            }
        } else {
            written = self.left.min(out.len());
            read(self.at, &mut out[..written])?;
            self.at += written as u64;
            self.left -= written;
            self.left == 0
        };
        self.remaining = self
            .remaining
            .checked_sub(written)
            .ok_or(EpubError::Archive)?;
        self.crc.update(&out[..written]);
        if done && (self.remaining != 0 || self.crc.clone().finalize() != self.expected) {
            return Err(EpubError::Archive);
        }
        Ok((written, done))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn empty_deflate_blocks_still_yield_before_fetching_another_input_block() {
        // Stored DEFLATE blocks with no payload, followed by a final block
        // with enough output to satisfy the ZIP expansion ratio.
        let mut compressed = [0, 0, 0, 255, 255].repeat(1000);
        let payload = [b'x'; 48_000];
        compressed.push(1);
        let len = payload.len() as u16;
        compressed.extend(len.to_le_bytes());
        compressed.extend((!len).to_le_bytes());
        compressed.extend(payload);
        let entry = Resource {
            offset: 0,
            compressed: compressed.len() as u64,
            expanded: payload.len() as u64,
            compression: Compression::Deflated,
            crc: crc32fast::hash(&payload),
        };
        let calls = core::cell::Cell::new(0);
        let read = |pos: u64, bytes: &mut [u8]| {
            calls.set(calls.get() + 1);
            bytes.copy_from_slice(&compressed[pos as usize..][..bytes.len()]);
            Ok(())
        };
        let mut stream = EntryReader::new(&entry, 64 << 10).unwrap();
        let mut block = [0; BLOCK];
        assert_eq!(
            stream.read_blocks(&read, &mut block, true).unwrap(),
            (0, false)
        );
        assert_eq!(calls.get(), 1);
        let mut total = 0;
        loop {
            calls.set(0);
            let (n, done) = stream.read_blocks(&read, &mut block, true).unwrap();
            assert!(calls.get() <= 1);
            total += n;
            if done {
                break;
            }
        }
        assert_eq!(total, payload.len());
    }

    #[test]
    fn deflated_entry_wraps_history_and_rejects_inexact_streams() {
        let mut seed = 1u32;
        let history: Vec<_> = (0..20_000)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            })
            .collect();
        let expected = history.repeat(4);
        let compressed = miniz_oxide::deflate::compress_to_vec(&expected, 6);
        assert!(compressed.len() > BLOCK && compressed.len() < expected.len());

        let mut entry = Resource {
            offset: 0,
            compressed: compressed.len() as u64,
            expanded: expected.len() as u64,
            crc: crc32fast::hash(&expected),
            compression: Compression::Deflated,
        };
        let mut data = compressed;
        data.push(0);
        let read = |at: u64, out: &mut [u8]| {
            let start = at as usize;
            out.copy_from_slice(&data[start..start + out.len()]);
            Ok(())
        };
        let decode = |entry: &Resource| -> Result<Vec<u8>> {
            let mut input = EntryReader::new(entry, expected.len())?;
            let mut output = Vec::new();
            let mut block = [0; 997];
            loop {
                let (n, done) = input.read(&read, &mut block)?;
                output.extend_from_slice(&block[..n]);
                if done {
                    return Ok(output);
                }
            }
        };
        assert_eq!(decode(&entry).unwrap(), expected);
        entry.compressed += 1;
        assert!(matches!(decode(&entry), Err(EpubError::Archive)));
        entry.compressed -= 2;
        assert!(matches!(decode(&entry), Err(EpubError::Archive)));
    }
}
