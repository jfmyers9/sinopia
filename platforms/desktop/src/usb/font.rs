//! Reject invalid local input before opening a tty. The reader still
//! independently validates the received file and handles name collisions.
use nix::fcntl::OFlag;
use sinopia_core::{Frame, PixelFormat, TextReader, TextStyle};
use sinopia_storage::font_file::{MAX_FILE, checksum_valid, true_type, valid_filename};
use std::{fs, io::Read, os::unix::fs::OpenOptionsExt, path::Path};

const NAME: &str = "Choose a .ttf with a 1–60 character name starting with a letter or digit. Use ASCII letters, digits, hyphens and underscores only. Avoid reserved device names.";
const READ: &str = "Cannot read the font. Choose a regular file.";
const INVALID: &str = "Choose a complete, standalone TrueType font.";

pub(super) fn filename(path: &Path) -> Result<&str, &'static str> {
    let name = path.file_name().and_then(|s| s.to_str()).ok_or(NAME)?;
    if !valid_filename(name) {
        return Err(NAME);
    }
    Ok(name)
}

pub(super) fn read(path: &Path) -> Result<Vec<u8>, &'static str> {
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(READ);
    }
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags((OFlag::O_NONBLOCK | OFlag::O_NOFOLLOW | OFlag::O_NOCTTY).bits())
        .open(path)
        .map_err(|_| READ)?;
    let meta = file.metadata().map_err(|_| READ)?;
    if !meta.is_file() || !(12..=MAX_FILE as u64).contains(&meta.len()) {
        return Err("Font files must be between 12 and 1572864 bytes.");
    }
    let size = meta.len() as usize;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|_| "Insufficient memory to load the font.")?;
    bytes.resize(size, 0);
    file.read_exact(&mut bytes).map_err(|_| READ)?;
    if file.read(&mut [0]).map_err(|_| READ)? != 0 || !true_type(&bytes) || !checksum_valid(&bytes)
    {
        return Err(INVALID);
    }
    let frame = Frame::with_format(96, 64, PixelFormat::Mono1, 768).map_err(|_| INVALID)?;
    TextReader::new("Aa", &bytes, &frame, TextStyle::new(16)).map_err(|_| INVALID)?;
    Ok(bytes)
}
