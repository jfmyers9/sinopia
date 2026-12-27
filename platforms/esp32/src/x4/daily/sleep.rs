//! Prepare the final panel image only after the reader has checkpointed.
//! Reuse its 48,000-byte surface and release the SD volume before presenting.
use super::{Frame, Host, Reader, cover, diagnostics::Kind, settings};
use crate::x4::preference_path;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};

pub(super) const BYTES: usize = 480 * 800 / 8;
const CUSTOM: &str = "sleep.bin";
const CACHE: &str = "jacket.bin";
const CUSTOM_TAG: [u8; 4] = *b"X4S1";
const COVER_TAG: [u8; 4] = *b"X4C1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Cover,
    Custom,
    Minimal,
}

impl Mode {
    pub(super) const ALL: [Self; 3] = [Self::Cover, Self::Custom, Self::Minimal];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Cover => "Book cover",
            Self::Custom => "Custom image",
            Self::Minimal => "Minimal",
        }
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Cover => "cover",
            Self::Custom => "custom",
            Self::Minimal => "minimal",
        }
    }

    pub(super) fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.key() == key)
    }
}

impl Reader<'_> {
    /// Consume the acknowledged reader before closing the card. A failed
    /// optional read must never show the last page or abort deep sleep.
    pub fn into_sleep_screen(mut self, host: &impl Host) -> Frame {
        self.overlay = None;
        let mut frame = self.app.frame;
        let ready = match self.options.sleep {
            Mode::Minimal => false,
            Mode::Custom => custom(self.root, &mut frame),
            Mode::Cover => {
                let session = &self.app.session;
                let art = if session.displayed().is_none() {
                    Err("absent")
                } else if !host.cover_memory_available() {
                    Err("memory")
                } else {
                    session
                        .reader()
                        .publication()
                        .ok_or("absent")
                        .and_then(|book| {
                            if session
                                .path()
                                .and_then(|path| cover::prepared(book, path))
                                .is_some_and(|bytes| jacket(self.root, &bytes, &mut frame).is_ok())
                            {
                                return Ok(());
                            }
                            jacket(self.root, &cover::encoded(book)?, &mut frame)
                        })
                };
                if let Err(code) = art {
                    self.diagnostics
                        .record(self.root, Kind::Cover, [2, cover::reason(code), 0, 0]);
                }
                art.is_ok()
            }
        };
        self.diagnostics.flush(self.root);
        if !ready {
            frame.clear();
            let _ = settings::sleeping(&mut frame);
        }
        frame
    }
}

// One replaceable cache for the current jacket, keyed by the compressed
// artwork itself. A replaced or missing EPUB cannot inherit stale artwork.
// Repeated sleeps skip the image decoder and all cache writes.
fn jacket(root: &Path, bytes: &[u8], frame: &mut Frame) -> Result<(), &'static str> {
    let key = crc32fast::hash(bytes);
    if let Ok(path) = preference_path(root, CACHE, false)
        && read(&path, COVER_TAG, key, Some(frame)).is_ok()
    {
        return Ok(());
    }
    cover::render(bytes, frame)?;
    if let Ok(path) = preference_path(root, CACHE, true) {
        // A torn cache is disposable. Never rotate it into a second copy.
        let _ = write(&path, COVER_TAG, key, frame.pixels());
    }
    Ok(())
}

fn custom(root: &Path, frame: &mut Frame) -> bool {
    let Ok(path) = preference_path(root, CUSTOM, false) else {
        return false;
    };
    read(&path, CUSTOM_TAG, 0, Some(frame)).is_ok()
        || read(&path.with_extension("bak"), CUSTOM_TAG, 0, Some(frame)).is_ok()
}

/// The only USB image payload accepted is a single already-packed X4 frame.
/// Preserve a validated prior image across either interrupted FAT rename.
pub(super) fn install(root: &Path, pixels: &[u8]) -> io::Result<()> {
    let path = preference_path(root, CUSTOM, true)?;
    let staged = path.with_extension("new");
    let backup = path.with_extension("bak");
    write(&staged, CUSTOM_TAG, 0, pixels)?;
    read(&staged, CUSTOM_TAG, 0, None)?;
    match read(&path, CUSTOM_TAG, 0, None) {
        Ok(()) => {
            if backup.try_exists()? {
                fs::remove_file(&backup)?;
            }
            fs::rename(&path, backup)?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) =>
        {
            fs::remove_file(&path)?
        }
        Err(e) => return Err(e),
    }
    fs::rename(staged, path)
}

fn write(path: &Path, tag: [u8; 4], key: u32, pixels: &[u8]) -> io::Result<()> {
    if pixels.len() != BYTES {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut file = File::create(path)?;
    file.write_all(&tag)?;
    file.write_all(&key.to_le_bytes())?;
    file.write_all(&crc32fast::hash(pixels).to_le_bytes())?;
    file.write_all(pixels)?;
    file.sync_all()
}

fn read(path: &Path, tag: [u8; 4], key: u32, frame: Option<&mut Frame>) -> io::Result<()> {
    let mut file = File::open(path)?;
    let mut header = [0; 12];
    file.read_exact(&mut header)?;
    if header[..4] != tag || header[4..8] != key.to_le_bytes() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut hash = crc32fast::Hasher::new();
    let mut rows = frame.map(|f| f.rows_mut());
    // Sixteen packed rows per read. No second framebuffer on cache hits.
    let mut block = [0; 960];
    for _ in 0..BYTES / block.len() {
        file.read_exact(&mut block)?;
        hash.update(&block);
        if let Some(rows) = &mut rows {
            for (src, dest) in block.as_chunks::<60>().0.iter().zip(rows.by_ref()) {
                dest.copy_from_slice(src);
            }
        }
    }
    if header[8..] != hash.finalize().to_le_bytes() || file.read(&mut block[..1])? != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}
