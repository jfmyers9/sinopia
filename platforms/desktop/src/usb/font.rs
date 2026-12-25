//! Reject invalid local input before opening a tty. The reader still
//! independently validates the received file and handles name collisions.
use nix::fcntl::OFlag;
use sinopia_core::{Frame, PixelFormat, TextReader, TextStyle};
use std::{fs, io::Read, os::unix::fs::OpenOptionsExt, path::Path};

const MAX: usize = 1_572_864;
const NAME: &str = "Choose a .ttf with a 1–60 character name starting with a letter or digit. Use ASCII letters, digits, hyphens and underscores only. Avoid reserved device names.";
const READ: &str = "Cannot read the font. Choose a regular file.";
const INVALID: &str = "Choose a complete, standalone TrueType font.";

pub(super) fn filename(path: &Path) -> Result<&str, &'static str> {
    let name = path.file_name().and_then(|s| s.to_str()).ok_or(NAME)?;
    let (stem, ext) = name.split_once('.').ok_or(NAME)?;
    if !ext.eq_ignore_ascii_case("ttf")
        || !(1..=60).contains(&stem.len())
        || !stem.as_bytes()[0].is_ascii_alphanumeric()
        || !stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        || matches!(
            stem.to_ascii_uppercase().as_bytes(),
            b"CON"
                | b"PRN"
                | b"AUX"
                | b"NUL"
                | [b'C', b'O', b'M', b'1'..=b'9']
                | [b'L', b'P', b'T', b'1'..=b'9']
        )
    {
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
    if !meta.is_file() || !(12..=MAX as u64).contains(&meta.len()) {
        return Err("Font files must be between 12 and 1572864 bytes.");
    }
    let size = meta.len() as usize;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|_| "Insufficient memory to load the font.")?;
    bytes.resize(size, 0);
    file.read_exact(&mut bytes).map_err(|_| READ)?;
    if file.read(&mut [0]).map_err(|_| READ)? != 0 || !standalone(&bytes) {
        return Err(INVALID);
    }
    let frame = Frame::with_format(96, 64, PixelFormat::Mono1, 768).map_err(|_| INVALID)?;
    TextReader::new("Aa", &bytes, &frame, TextStyle::new(16)).map_err(|_| INVALID)?;
    Ok(bytes)
}

// Metrics alone can be valid even if glyph outlines have been truncated.
// Bound the two table counts that the reader's parser allocates from.
fn standalone(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || !matches!(&bytes[..4], b"\0\x01\0\0" | b"true") {
        return false;
    }
    let count = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
    let end = 12 + 16 * count;
    let Some(directory) = bytes.get(12..end) else {
        return false;
    };
    let mut needed = [false; 4];
    for table in directory.as_chunks::<16>().0 {
        let offset = u32::from_be_bytes(table[8..12].try_into().unwrap()) as usize;
        let len = u32::from_be_bytes(table[12..16].try_into().unwrap()) as usize;
        if offset < end || offset > bytes.len() || len > bytes.len() - offset {
            return false;
        }
        let data = &bytes[offset..offset + len];
        let tag = &table[..4];
        if matches!(tag, b"cmap" | b"kern") {
            if len < 4 {
                return false;
            }
            if tag == b"kern" && data[..2] != [0, 0] {
                if len < 8 || u32::from_be_bytes(data[4..8].try_into().unwrap()) > 32 {
                    return false;
                }
            } else {
                let n = u16::from_be_bytes([data[2], data[3]]) as usize;
                if n > 32 || (tag == b"cmap" && (n == 0 || len < 4 + 8 * n)) {
                    return false;
                }
            }
        }
        for (flag, required) in needed.iter_mut().zip([b"cmap", b"glyf", b"hmtx", b"loca"]) {
            *flag |= tag == required && len > 0;
        }
    }
    needed.iter().all(|&present| present)
}
