//! Persist a single frontlight setting when leaving quick settings.
use alloc::format;
use sinopia_storage::fat;
use std::{fs, io, path::Path};

pub const DEFAULT: (u8, u8) = (0, 50);
const FILE: &str = "Sinopia/frontlight.txt";

fn decode(line: &str) -> Option<(u8, u8)> {
    // Require the terminator so a torn write cannot change e.g. 90 to 9.
    let (level, warmth) = line
        .strip_prefix("v1 ")?
        .strip_suffix('\n')?
        .split_once(' ')?;
    let pair = (level.parse::<u8>().ok()?, warmth.parse::<u8>().ok()?);
    (pair.0 <= 100 && pair.1 <= 100).then_some(pair)
}

pub fn load(root: &Path) -> io::Result<(u8, u8)> {
    Ok(fat::load(&root.join(FILE), decode)?.unwrap_or(DEFAULT))
}

pub fn save(root: &Path, (level, warmth): (u8, u8)) -> io::Result<()> {
    if level > 100 || warmth > 100 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    fs::create_dir_all(root.join("Sinopia"))?;
    fat::save(&root.join(FILE), &format!("v1 {level} {warmth}\n"), decode)
}
