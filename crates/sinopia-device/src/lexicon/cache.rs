//! One disposable checkpoint record per slot. A single FAT writer may
//! leave an incomplete record on interruption. Invalid records never
//! prevent a new validation. No definition text or lookup history.
use super::{Files, OPEN_HEAP, metadata};
use std::{
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 8] = b"SINOIDX1";

pub(super) struct Cache {
    pub key: u64,
    pub bytes: Vec<u8>,
}

pub(super) fn path(root: &Path, slot: u8) -> PathBuf {
    root.join(format!("word-index-{}.bin", slot + 1))
}

// Include the resolved path, file stamps and a bounded index sample to
// catch quick replacements on FAT, where timestamps have low resolution.
// This is a freshness hint, not an authenticity check. The card must stay
// stable during a visit. The core checks the serialized offsets separately.
pub(super) fn key(path: &Path, files: &Files) -> io::Result<u64> {
    let mut hash = DefaultHasher::new();
    path.hash(&mut hash);
    files.hash(&mut hash);
    for (ext, len) in [
        ("idx", files.index.len),
        ("syn", files.syn.map_or(0, |s| s.len)),
    ] {
        if len == 0 {
            continue;
        }
        let mut sample = [0; 128];
        let mut f = File::open(path.with_extension(ext))?;
        let n = len.min(sample.len() as u64) as usize;
        f.read_exact(&mut sample[..n])?;
        hash.write(&sample[..n]);
        if len > n as u64 {
            f.seek(SeekFrom::End(-(n as i64)))?;
            f.read_exact(&mut sample[..n])?;
            hash.write(&sample[..n]);
        }
    }
    Ok(hash.finish())
}

impl Cache {
    pub fn read(path: &Path) -> Option<Self> {
        let info = metadata(path).ok()?;
        if !info.is_file() || !(17..=OPEN_HEAP as u64 + 16).contains(&info.len()) {
            return None;
        }
        let mut file = File::open(path).ok()?;
        let mut header = [0; 16];
        file.read_exact(&mut header).ok()?;
        if &header[..8] != MAGIC {
            return None;
        }
        let key = u64::from_le_bytes(header[8..].try_into().ok()?);
        let len = info.len() as usize - 16;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).ok()?;
        bytes.resize(len, 0);
        file.read_exact(&mut bytes).ok()?;
        Some(Self { key, bytes })
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if self.bytes.len() > OPEN_HEAP {
            return Ok(());
        }
        // Never truncate a link or an unrelated file at the cache path.
        match metadata(path) {
            Ok(info) if info.is_file() => {
                let mut tag = [0; 8];
                File::open(path)?.read_exact(&mut tag)?;
                if &tag != MAGIC {
                    return Ok(());
                }
                fs::remove_file(path)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => return Ok(()),
        }
        let mut file = File::create_new(path)?;
        file.write_all(MAGIC)?;
        file.write_all(&self.key.to_le_bytes())?;
        file.write_all(&self.bytes)?;
        file.sync_all()
    }
}
