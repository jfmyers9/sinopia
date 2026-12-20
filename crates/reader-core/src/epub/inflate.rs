//! A positioned ZIP entry reader. Only the input block and the DEFLATE
//! dictionary survive between calls. Validate the directory's sizes and CRC
//! before releasing the final block.
use super::{
    EpubError, Result,
    archive::{PayloadRead, Resource},
};
use alloc::{boxed::Box, vec};
use miniz_oxide::{
    DataFormat, MZFlush, MZStatus,
    inflate::stream::{InflateState, inflate},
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
    state: Box<InflateState>,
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
                state: InflateState::new_boxed(DataFormat::Raw),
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
                let step = inflate(
                    &mut d.state,
                    &d.input[d.start..d.end],
                    &mut out[written..],
                    MZFlush::None,
                );
                d.start += step.bytes_consumed;
                written += step.bytes_written;
                match step.status {
                    Ok(MZStatus::StreamEnd) if d.start == d.end && self.left == 0 => break true,
                    Ok(MZStatus::Ok) if step.bytes_consumed + step.bytes_written > 0 => {
                        if written == out.len() {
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
