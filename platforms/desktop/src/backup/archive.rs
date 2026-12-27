//! V1 is little endian: magic, file count, excluded count, unsafe count,
//! then sorted records (u16 UTF-8 name length, name, u64 data length,
//! data). The final u32 CRC covers every preceding byte, including names.
//! No links, external paths, permissions or executable bits are encoded.
use super::*;
use crc32fast::Hasher;
use std::io::{Read, Write};

const MAGIC: &[u8] = b"Sinopia profile\0\x01";
const CHUNK: usize = 32 << 10;

pub fn create(roots: &Roots, destination: &Path, cancel: &AtomicBool) -> io::Result<Summary> {
    check(cancel)?;
    if destination.try_exists()? {
        return Err(AlreadyExists.into());
    }
    let inventory = roots.inventory(cancel)?;
    let folder = destination.parent().ok_or(InvalidInput)?;
    directories(folder, false)?;
    let mut tmp = tempfile::NamedTempFile::new_in(folder)?;
    let mut crc = Hasher::new();
    let mut write = |data: &[u8]| -> io::Result<()> {
        crc.update(data);
        tmp.write_all(data)
    };
    write(MAGIC)?;
    let summary = inventory.summary;
    for n in [summary.files, summary.excluded, summary.unsafe_paths] {
        write(&(n as u32).to_le_bytes())?;
    }
    let mut buffer = [0; CHUNK];
    for record in &inventory.files {
        check(cancel)?;
        let path = roots.path(&record.name)?;
        let (mut file, stamp) = open(&path)?;
        if stamp != record.stamp {
            return Err(InvalidData.into());
        }
        write(&(record.name.len() as u16).to_le_bytes())?;
        write(record.name.as_bytes())?;
        write(&stamp.size.to_le_bytes())?;
        let mut remaining = stamp.size;
        while remaining > 0 {
            check(cancel)?;
            let block = &mut buffer[..remaining.min(CHUNK as u64) as usize];
            file.read_exact(block)?;
            write(block)?;
            remaining -= block.len() as u64;
        }
    }
    tmp.write_all(&crc.finalize().to_le_bytes())?;
    tmp.as_file().sync_all()?;
    // A notebook may publish two or three records while copying. If a
    // record appeared, vanished or changed, never publish a mixed view.
    if roots.inventory(cancel)?.files != inventory.files {
        return Err(InvalidData.into());
    }
    check(cancel)?;
    directories(folder, false)?;
    tmp.persist_noclobber(destination).map_err(|e| e.error)?;
    Ok(summary)
}

pub(super) struct Reader {
    file: File,
    crc: Hasher,
    expected: usize,
}

impl Reader {
    pub(super) fn new(file: File) -> io::Result<(Self, Summary)> {
        let mut reader = Self {
            file,
            crc: Hasher::new(),
            expected: 0,
        };
        if &reader.next::<{ MAGIC.len() }>()?[..] != MAGIC {
            return Err(InvalidData.into());
        }
        let files = u32::from_le_bytes(reader.next()?) as usize;
        let excluded = u32::from_le_bytes(reader.next()?) as usize;
        let unsafe_paths = u32::from_le_bytes(reader.next()?) as usize;
        if files > MAX_FILES
            || excluded > MAX_ENTRIES
            || unsafe_paths > MAX_ENTRIES
            || files + excluded + unsafe_paths > MAX_ENTRIES
        {
            return Err(InvalidData.into());
        }
        Ok((
            reader,
            Summary {
                files,
                excluded,
                unsafe_paths,
                skipped: excluded + unsafe_paths,
                ..Default::default()
            },
        ))
    }

    fn read(&mut self, bytes: &mut [u8]) -> io::Result<()> {
        self.file.read_exact(bytes)?;
        self.crc.update(bytes);
        Ok(())
    }

    fn next<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let mut b = [0; N];
        self.read(&mut b)?;
        Ok(b)
    }

    pub(super) fn header(&mut self) -> io::Result<String> {
        let mut bytes = [0; MAX_PATH];
        let n = u16::from_le_bytes(self.next()?) as usize;
        let bytes = bytes.get_mut(..n).ok_or(InvalidData)?;
        self.read(bytes)?;
        let name = std::str::from_utf8(bytes).map_err(|_| InvalidData)?;
        validate(name)?;
        self.expected =
            usize::try_from(u64::from_le_bytes(self.next()?)).map_err(|_| InvalidData)?;
        if self.expected as u64 > MAX_FILE {
            return Err(InvalidData.into());
        }
        Ok(name.into())
    }

    pub(super) fn transfer(
        &mut self,
        total: &mut u64,
        mut existing: Option<File>,
        output: &mut dyn Write,
        cancel: &AtomicBool,
    ) -> io::Result<bool> {
        *total += self.expected as u64;
        if *total > MAX_TOTAL {
            return Err(InvalidData.into());
        }
        let mut same = match &existing {
            Some(file) => file.metadata()?.len() == self.expected as u64,
            None => false,
        };
        let mut data = [0; CHUNK];
        let mut compare = [0; CHUNK];
        while self.expected > 0 {
            check(cancel)?;
            let size = self.expected.min(CHUNK);
            self.read(&mut data[..size])?;
            output.write_all(&data[..size])?;
            if same && let Some(file) = &mut existing {
                file.read_exact(&mut compare[..size])?;
                same = compare[..size] == data[..size];
            }
            self.expected -= size;
        }
        Ok(same)
    }

    pub(super) fn finish(mut self) -> io::Result<u32> {
        let mut bytes = [0; 4];
        self.file.read_exact(&mut bytes)?;
        let checksum = self.crc.finalize();
        if u32::from_le_bytes(bytes) != checksum || self.file.read(&mut [0])? != 0 {
            return Err(InvalidData.into());
        }
        Ok(checksum)
    }
}
