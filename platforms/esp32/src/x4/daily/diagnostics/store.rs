//! Two append-only segments on the single-writer card. Rotate only when
//! the current segment can supply the entire history by itself. Each write
//! commits a whole batch with its trailing CRC. A torn suffix is ignored
//! and truncated before the next write, never scanned for another header.
use super::{BATCH, CAPACITY, Kind, Record};
use crate::x4::profile::inspect;
use alloc::vec::Vec;
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

#[cfg(test)]
mod tests;

const FILES: [&str; 2] = ["x4log0.bin", "x4log1.bin"];
const CLEAR: &str = "x4log.del";
const MAGIC: &[u8; 4] = b"X4D1";
const HEADER: usize = 12; // magic, generation, CRC
const ENTRY: usize = 1 + 5 * 4; // kind, elapsed milliseconds, four numeric fields
const OVERHEAD: usize = 1 + 4; // count and CRC
// Up to 255 singletons followed by a full batch. No directory scan.
const MAX_FILE: usize = HEADER + CAPACITY * (ENTRY + OVERHEAD) + (BATCH - 1) * ENTRY;
const BLOCK: usize = 1024;
const _: () = assert!(BATCH * ENTRY + OVERHEAD <= BLOCK && BATCH <= u8::MAX as usize);

struct Paths {
    files: [PathBuf; 2],
    marker: PathBuf,
    clearing: bool,
    any: bool,
}

fn paths(root: &Path, writing: bool) -> io::Result<Paths> {
    #[cfg(not(target_os = "espidf"))]
    inspect(root, true, false)?;
    let dir = root.join("Sinopia");
    inspect(&dir, true, writing)?;
    let files = FILES.map(|name| dir.join(name));
    // Check both before changing either. Host cards may contain links
    // or special nodes which FAT does not support.
    let mut any = false;
    for path in &files {
        any |= inspect(path, false, writing)?;
    }
    let marker = dir.join(CLEAR);
    let clearing = inspect(&marker, false, writing)?;
    Ok(Paths {
        files,
        marker,
        clearing,
        any,
    })
}

impl Paths {
    // A synced, empty marker is the commit point for clearing. Until
    // both files are gone, readers must not resurrect either generation.
    fn clear(&self) -> io::Result<()> {
        if !self.clearing {
            if !self.any {
                return Ok(());
            }
            File::options()
                .write(true)
                .create_new(true)
                .open(&self.marker)?
                .sync_all()?;
        }
        for path in &self.files {
            match fs::remove_file(path) {
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                other => other?,
            }
        }
        fs::remove_file(&self.marker)
    }
}

#[derive(Clone, Copy)]
struct Segment<'a> {
    path: &'a Path,
    generation: u32,
    bytes: usize,
}

fn probe(path: &Path, slot: usize) -> io::Result<Option<Segment<'_>>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let bytes = file.metadata()?.len();
    if bytes > MAX_FILE as u64 {
        return Err(ErrorKind::InvalidData.into());
    }
    if bytes < HEADER as u64 {
        return Ok(None);
    }
    let mut header = [0; HEADER];
    file.read_exact(&mut header)?;
    let generation = u32::from_le_bytes(header[4..8].try_into().unwrap());
    if &header[..4] != MAGIC
        || generation as usize % 2 != slot
        || crc32fast::hash(&header[..8]).to_le_bytes() != header[8..]
    {
        return Ok(None);
    }
    Ok(Some(Segment {
        path,
        generation,
        bytes: bytes as usize,
    }))
}

fn segments(files: &[PathBuf; 2]) -> io::Result<[Option<Segment<'_>>; 2]> {
    let mut pair = [probe(&files[0], 0)?, probe(&files[1], 1)?];
    pair.sort_unstable_by_key(|item| item.map(|s| s.generation));
    if let [Some(older), Some(latest)] = pair
        && latest.generation - older.generation != 1
    {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(pair)
}

fn checksum(generation: u32, offset: usize, body: &[u8]) -> [u8; 4] {
    let mut hash = crc32fast::Hasher::new();
    hash.update(&generation.to_le_bytes());
    hash.update(&(offset as u32).to_le_bytes());
    hash.update(body);
    hash.finalize().to_le_bytes()
}

fn buffer(capacity: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(capacity)
        .map_err(|_| ErrorKind::OutOfMemory)?;
    Ok(bytes)
}

struct Prefix {
    end: usize,
    count: usize,
}

impl Segment<'_> {
    // Read at most one 1 KiB block at a time. Keep incomplete frames
    // across block boundaries. No per-event seeks, allocations or writes.
    fn scan(&self, mut emit: impl FnMut(Record)) -> io::Result<Prefix> {
        let mut file = File::open(self.path)?;
        file.seek(SeekFrom::Start(HEADER as u64))?;
        let mut block = buffer(BLOCK)?;
        block.resize(BLOCK, 0);
        let mut prefix = Prefix {
            end: HEADER,
            count: 0,
        };
        let mut kept = 0;
        while prefix.end + kept < self.bytes && prefix.count < CAPACITY {
            let available = (self.bytes - prefix.end).min(BLOCK);
            file.read_exact(&mut block[kept..available])?;
            let mut used = 0;
            while used < available && prefix.count < CAPACITY {
                let n = block[used] as usize;
                if !(1..=BATCH).contains(&n) {
                    return Ok(prefix);
                }
                let len = n * ENTRY + OVERHEAD;
                if used + len > available {
                    break;
                }
                let frame = &block[used..used + len];
                let (body, crc) = frame.split_at(len - 4);
                let (events, _) = body[1..].as_chunks::<ENTRY>();
                if checksum(self.generation, prefix.end, body) != crc
                    || events.iter().any(|e| Kind::from_code(e[0]).is_none())
                {
                    return Ok(prefix);
                }
                for event in events {
                    let word = |i: usize| u32::from_le_bytes(event[i..i + 4].try_into().unwrap());
                    emit(Record {
                        kind: Kind::from_code(event[0]).unwrap(),
                        ms: word(1),
                        values: core::array::from_fn(|i| word(5 + 4 * i)),
                    });
                }
                used += len;
                prefix.end += len;
                prefix.count += n;
            }
            kept = available - used;
            block.copy_within(used..available, 0);
        }
        Ok(prefix)
    }
}

pub(super) fn load(root: &Path) -> io::Result<Vec<Record>> {
    let paths = paths(root, false)?;
    let mut history = Vec::new();
    if paths.clearing || !paths.any {
        return Ok(history);
    }
    let files = paths.files;
    let mut next = 0;
    for segment in segments(&files)?.into_iter().flatten() {
        if history.is_empty() {
            history
                .try_reserve_exact(CAPACITY)
                .map_err(|_| ErrorKind::OutOfMemory)?;
        }
        segment.scan(|event| {
            if history.len() == CAPACITY {
                history[next] = event;
                next = (next + 1) % CAPACITY;
            } else {
                history.push(event);
            }
        })?;
    }
    history.rotate_left(next);
    Ok(history)
}

pub(super) fn append(root: &Path, records: &[Record]) -> io::Result<()> {
    if !(1..=BATCH).contains(&records.len()) {
        return Err(ErrorKind::InvalidInput.into());
    }
    let paths = paths(root, true)?;
    if paths.clearing {
        paths.clear()?;
    }
    let files = paths.files;
    let mut generation = 0;
    let mut existing = None;
    if let Some(latest) = segments(&files)?[1] {
        let prefix = latest.scan(|_| {})?;
        generation = latest.generation;
        if prefix.count >= CAPACITY {
            generation = generation.checked_add(1).ok_or(ErrorKind::InvalidData)?;
        } else {
            existing = Some((latest, prefix.end));
        }
    }
    let mut data = buffer(HEADER + OVERHEAD + records.len() * ENTRY)?;
    let offset = if let Some((_, end)) = existing {
        end
    } else {
        data.extend_from_slice(MAGIC);
        data.extend_from_slice(&generation.to_le_bytes());
        data.extend_from_slice(&crc32fast::hash(&data).to_le_bytes());
        HEADER
    };
    let start = data.len();
    data.push(records.len() as u8);
    for record in records {
        data.push(record.kind as u8);
        data.extend_from_slice(&record.ms.to_le_bytes());
        for value in record.values {
            data.extend_from_slice(&value.to_le_bytes());
        }
    }
    data.extend_from_slice(&checksum(generation, offset, &data[start..]));
    let mut file = if let Some((current, end)) = existing {
        let mut file = File::options().write(true).open(current.path)?;
        if end != current.bytes {
            file.set_len(end as u64)?;
            file.sync_all()?;
        }
        file.seek(SeekFrom::Start(end as u64))?;
        file
    } else {
        let dir = root.join("Sinopia");
        if !inspect(&dir, true, true)? {
            fs::create_dir(&dir)?;
        }
        File::create(&files[generation as usize % 2])?
    };
    file.write_all(&data)?;
    file.sync_all()
}

pub(super) fn clear(root: &Path) -> io::Result<()> {
    paths(root, true)?.clear()
}
