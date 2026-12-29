//! Read a single definition. DictZip full-flush boundaries let us start
//! DEFLATE at the first intersecting chunk, even on a non-mapped SD file.
mod html;

use super::{LookupError, buffer};
use crate::ReadAt;
use LookupError::{Definition, Io, Limit, Unsupported};
use alloc::{boxed::Box, string::String, vec::Vec};
use miniz_oxide::inflate::{
    TINFLStatus,
    core::{DecompressorOxide, TINFL_LZ_DICT_SIZE, decompress, inflate_flags::*},
};

pub(super) const MAX_DEFINITION_BYTES: usize = 128 * 1024;
const MAX_CHUNKS: usize = 8192;

pub(super) struct Definitions<D> {
    pub(super) source: D,
    html: bool,
    len: u64,
    zip: Option<Chunks>,
}

struct Chunks {
    size: usize,
    offsets: Vec<u32>,
}

type Result<T> = core::result::Result<T, LookupError>;

fn read(data: &impl ReadAt, pos: u64, out: &mut [u8]) -> Result<()> {
    data.read_exact_at(pos, out).map_err(|_| Io)
}

impl<D: ReadAt> Definitions<D> {
    pub(super) fn open(source: D, html: bool) -> Result<Self> {
        let mut len = source.size().map_err(|_| Io)?;
        let mut magic = [0; 2];
        if len >= 2 {
            read(&source, 0, &mut magic)?;
        }
        let zip = if magic == [0x1f, 0x8b] {
            let (chunks, expanded) = Chunks::open(&source, len)?;
            len = expanded;
            Some(chunks)
        } else {
            None
        };
        Ok(Self {
            source,
            html,
            len,
            zip,
        })
    }

    pub(super) fn lookup(&self, offset: u32, size: u32) -> Result<String> {
        if size == 0 || u64::from(offset) + u64::from(size) > self.len {
            return Err(Definition);
        }
        if size as usize > MAX_DEFINITION_BYTES {
            return Err(Limit);
        }
        let mut bytes = buffer(size as usize)?;
        if let Some(chunks) = &self.zip {
            chunks.extract(&self.source, offset as usize, self.len as usize, &mut bytes)?;
        } else {
            read(&self.source, u64::from(offset), &mut bytes)?;
        }
        if bytes.contains(&0) {
            return Err(Definition);
        }
        if self.html {
            html::normalize(&mut bytes)?;
        }
        let text = String::from_utf8(bytes).map_err(|_| Definition)?;
        if text.trim().is_empty() {
            return Err(Definition);
        }
        Ok(text)
    }
}

fn short(bytes: &[u8]) -> usize {
    u16::from_le_bytes([bytes[0], bytes[1]]) as usize
}

impl Chunks {
    fn open(data: &impl ReadAt, len: u64) -> Result<(Self, u64)> {
        if !(30..=u32::MAX as u64).contains(&len) {
            return Err(Definition);
        }
        let mut h = [0; 22];
        read(data, 0, &mut h)?;
        // Gzip with a single version 1 RA extra field. Plain gzip cannot
        // service arbitrary offsets without replaying from the beginning.
        if h[2] != 8 || h[3] & 0xe4 != 4 || &h[12..14] != b"RA" || short(&h[16..]) != 1 {
            return Err(Unsupported);
        }
        let size = short(&h[18..]);
        let count = short(&h[20..]);
        if count > MAX_CHUNKS {
            return Err(Limit);
        }
        if size == 0
            || count == 0
            || short(&h[10..]) != 10 + 2 * count
            || short(&h[14..]) != 6 + 2 * count
        {
            return Err(Definition);
        }
        let mut trailer = [0; 4];
        read(data, len - 4, &mut trailer)?;
        let expanded = u32::from_le_bytes(trailer) as usize;
        if expanded.div_ceil(size) != count {
            return Err(Definition);
        }
        let mut table = buffer(2 * count)?;
        read(data, 22, &mut table)?;
        let mut pos = 22 + table.len();
        // FNAME and FCOMMENT are optional NUL-terminated byte sequences.
        for flag in [8, 16] {
            if h[3] & flag != 0 {
                let n = (len as usize).checked_sub(pos).ok_or(Definition)?.min(1024);
                let mut field = buffer(n)?;
                read(data, pos as u64, &mut field)?;
                pos += field.iter().position(|b| *b == 0).ok_or(Limit)? + 1;
            }
        }
        if h[3] & 2 != 0 {
            pos += 2;
        }
        let mut offsets = Vec::new();
        offsets.try_reserve_exact(count + 1).map_err(|_| Limit)?;
        offsets.push(pos as u32);
        for pair in table.chunks_exact(2) {
            let length = short(pair);
            if length == 0 {
                return Err(Definition);
            }
            pos += length;
            offsets.push(pos as u32);
        }
        // dictzip typically emits an empty final block after the table's
        // last chunk. Some encoders include it in that chunk instead.
        match (len as usize).checked_sub(pos) {
            Some(8) => (),
            Some(10) => {
                let mut tail = [0; 2];
                read(data, pos as u64, &mut tail)?;
                if tail != [3, 0] {
                    return Err(Definition);
                }
            }
            _ => return Err(Definition),
        }
        Ok((Self { size, offsets }, expanded as u64))
    }

    fn extract(&self, data: &impl ReadAt, start: usize, len: usize, out: &mut [u8]) -> Result<()> {
        let end = start + out.len();
        let first = start / self.size;
        let last = (end - 1) / self.size;
        if last - first >= 64 {
            return Err(Limit);
        }
        let mut input = buffer(4096)?;
        let mut history = buffer(TINFL_LZ_DICT_SIZE)?;
        let mut decoder: Box<DecompressorOxide> = Box::default();
        for i in first..=last {
            let mut pos = self.offsets[i] as usize;
            let stop = self.offsets[i + 1] as usize;
            let base = i * self.size;
            let expected = self.size.min(len - base);
            let mut expanded = 0;
            decoder.init();
            let mut from = 0;
            let mut to = 0;
            let mut synthetic_end = false;
            loop {
                if from == to {
                    if pos == stop {
                        if synthetic_end {
                            return Err(Definition);
                        }
                        // A full flush ends on a byte boundary without
                        // BFINAL. Supply an empty final DEFLATE block.
                        input[..2].copy_from_slice(&[3, 0]);
                        to = 2;
                        synthetic_end = true;
                    } else {
                        to = input.len().min(stop - pos);
                        read(data, pos as u64, &mut input[..to])?;
                        pos += to;
                    }
                    from = 0;
                }
                let cursor = expanded % history.len();
                let flags = if synthetic_end {
                    0
                } else {
                    TINFL_FLAG_HAS_MORE_INPUT
                };
                let (status, used, n) =
                    decompress(&mut decoder, &input[from..to], &mut history, cursor, flags);
                from += used;
                if expanded + n > expected {
                    return Err(Definition);
                }
                let at = base + expanded;
                let a = start.max(at);
                let b = end.min(at + n);
                if a < b {
                    out[a - start..b - start]
                        .copy_from_slice(&history[cursor + (a - at)..cursor + (b - at)]);
                }
                expanded += n;
                match status {
                    TINFLStatus::Done if expanded == expected && pos == stop && from == to => break,
                    TINFLStatus::HasMoreOutput | TINFLStatus::NeedsMoreInput if used + n > 0 => (),
                    _ => return Err(Definition),
                }
            }
        }
        Ok(())
    }
}
