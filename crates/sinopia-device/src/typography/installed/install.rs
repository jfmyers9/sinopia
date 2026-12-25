//! One exclusive writer on a mounted card. Never open a destination for
//! writing. A reset can leave a .TMP file, which boot ignores.
use super::{
    Fonts, MAX_ENTRIES, MAX_FACES, MAX_FILE, MAX_TOTAL, candidate, face_id, identity, update_id,
    validate,
};
use std::{
    fs::{self, File, Metadata},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallError {
    Name,
    Size,
    Invalid,
    Full,
    Exists,
    Storage,
    Memory,
}

impl From<io::Error> for InstallError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            ErrorKind::AlreadyExists => Self::Exists,
            ErrorKind::StorageFull => Self::Full,
            ErrorKind::OutOfMemory => Self::Memory,
            _ => Self::Storage,
        }
    }
}

/// USB v1 accepts a single portable ASCII filename, never a path or FAT
/// short-name alias. Device names are reserved even with an extension.
pub fn valid_filename(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if !ext.eq_ignore_ascii_case("ttf")
        || !(1..=60).contains(&stem.len())
        || !stem.as_bytes()[0].is_ascii_alphanumeric()
        || !stem
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return false;
    }
    !["CON", "PRN", "AUX", "NUL"]
        .iter()
        .any(|s| stem.eq_ignore_ascii_case(s))
        && !(stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit()
            && (stem[..3].eq_ignore_ascii_case("COM") || stem[..3].eq_ignore_ascii_case("LPT")))
}

/// Install a complete, transport-checked TTF into the Sinopia state root.
/// The caller owns the only upload buffer. Existing catalogs are immutable
/// until the next boot, so admission always inspects the card itself.
/// Call after the final cancellation point with exclusive card access.
/// At most 128 entries and 2 MiB of existing fonts are scanned. Verification
/// reads the staged upload once, using a 1 KiB buffer.
pub fn install(root: &Path, name: &str, bytes: &[u8]) -> Result<(), InstallError> {
    if !valid_filename(name) {
        return Err(InstallError::Name);
    }
    if !(12..=MAX_FILE).contains(&bytes.len()) {
        return Err(InstallError::Size);
    }
    // A correct transport CRC can still carry a damaged source file.
    // TrueType checkSumAdjustment makes the padded big-endian sum constant.
    let (words, tail) = bytes.as_chunks::<4>();
    let mut last = [0; 4];
    last[..tail.len()].copy_from_slice(tail);
    let sum = words.iter().fold(u32::from_be_bytes(last), |sum, &word| {
        sum.wrapping_add(u32::from_be_bytes(word))
    });
    if sum != 0xb1b0_afba {
        return Err(InstallError::Invalid);
    }
    validate(bytes)?;
    let id = identity(bytes);
    let builtins = Fonts(sinopia_fonts::SERIF);
    if (0..2).any(|i| face_id(&builtins, i) == Some(id)) {
        return Err(InstallError::Exists);
    }

    let dir = root.join("Fonts");
    directory(root)?;
    directory(&dir)?;
    admit(&dir, name, bytes.len(), id)?;
    let (pending, mut file) = Pending::create(&dir)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    written?;
    pending.publish(&dir.join(name), bytes)
}

fn metadata(path: &Path) -> io::Result<Metadata> {
    // ESP-IDF FAT has no symbolic links or lstat requirement.
    #[cfg(target_os = "espidf")]
    return path.metadata();
    #[cfg(not(target_os = "espidf"))]
    path.symlink_metadata()
}

fn directory(path: &Path) -> Result<(), InstallError> {
    match metadata(path) {
        Ok(m) if m.is_dir() => Ok(()),
        Ok(_) => Err(InstallError::Storage),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(fs::create_dir(path)?),
        Err(e) => Err(e.into()),
    }
}

// Reserve one directory entry, one slot and the bytes before staging.
// Count every boot candidate, even a damaged file. Thus no sort order
// can exclude the new face or evict an older one at the next boot.
fn admit(dir: &Path, name: &str, size: usize, id: u64) -> Result<(), InstallError> {
    let mut faces = Vec::new();
    faces
        .try_reserve_exact(MAX_FACES)
        .map_err(|_| InstallError::Memory)?;
    for (index, entry) in fs::read_dir(dir)?.enumerate() {
        if index >= MAX_ENTRIES - 1 {
            return Err(InstallError::Full);
        }
        let entry = entry?;
        let Ok(existing) = entry.file_name().into_string() else {
            continue;
        };
        if existing
            .trim_end_matches([' ', '.'])
            .eq_ignore_ascii_case(name)
        {
            return Err(InstallError::Exists);
        }
        if candidate(&existing) {
            if !entry.file_type()?.is_file() {
                return Err(InstallError::Storage);
            }
            if faces.len() == MAX_FACES {
                return Err(InstallError::Full);
            }
            faces.push(existing);
        }
    }

    let mut remaining = MAX_TOTAL;
    let mut scratch = [0; 1024];
    for existing in &faces {
        let path = dir.join(existing);
        let info = metadata(&path)?;
        if !info.is_file() {
            return Err(InstallError::Storage);
        }
        let len = usize::try_from(info.len()).map_err(|_| InstallError::Full)?;
        remaining = remaining.checked_sub(len).ok_or(InstallError::Full)?;
        let mut file = File::open(&path)?;
        let mut key = identity(&[]);
        let mut left = len;
        while left > 0 {
            let n = left.min(scratch.len());
            file.read_exact(&mut scratch[..n])?;
            key = update_id(key, &scratch[..n]);
            left -= n;
        }
        if file.read(&mut [0])? != 0 {
            return Err(InstallError::Storage);
        }
        if key == id {
            return Err(InstallError::Exists);
        }
    }
    if faces.len() >= MAX_FACES || size > remaining {
        return Err(InstallError::Full);
    }
    Ok(())
}

struct Pending {
    path: PathBuf,
    #[cfg(all(unix, not(target_os = "espidf")))]
    original: Metadata,
}

impl Pending {
    fn create(dir: &Path) -> Result<(Self, File), InstallError> {
        for slot in 0..8 {
            let path = dir.join(format!("FONT{slot:04}.TMP"));
            let file = match File::create_new(&path) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                result => result?,
            };
            let pending = Self {
                path,
                #[cfg(all(unix, not(target_os = "espidf")))]
                original: file.metadata()?,
            };
            return Ok((pending, file));
        }
        Err(InstallError::Full)
    }

    fn owned(&self) -> bool {
        let Ok(info) = metadata(&self.path) else {
            return false;
        };
        #[cfg(all(unix, not(target_os = "espidf")))]
        {
            use std::os::unix::fs::MetadataExt;
            if info.dev() != self.original.dev() || info.ino() != self.original.ino() {
                return false;
            }
        }
        info.is_file()
    }

    fn publish(self, destination: &Path, bytes: &[u8]) -> Result<(), InstallError> {
        if !self.owned() {
            return Err(InstallError::Storage);
        }
        let mut file = File::open(&self.path)?;
        let mut scratch = [0; 1024];
        for chunk in bytes.chunks(scratch.len()) {
            file.read_exact(&mut scratch[..chunk.len()])?;
            if &scratch[..chunk.len()] != chunk {
                return Err(InstallError::Storage);
            }
        }
        if file.read(&mut [0])? != 0 {
            return Err(InstallError::Storage);
        }
        drop(file);

        // Native hard-link publication cannot replace a racing target.
        // ESP-IDF implements link by copying, so use FAT's same-directory
        // non-replacing rename with all handles closed on the reader.
        #[cfg(not(target_os = "espidf"))]
        match fs::hard_link(&self.path, destination) {
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::Unsupported | ErrorKind::PermissionDenied
                ) =>
            {
                self.rename_on_fat(destination)
            }
            result => result.map_err(Into::into),
        }
        #[cfg(target_os = "espidf")]
        self.rename_on_fat(destination)
    }

    fn rename_on_fat(&self, destination: &Path) -> Result<(), InstallError> {
        match metadata(destination) {
            Ok(_) => Err(InstallError::Exists),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(fs::rename(&self.path, destination)?),
            Err(e) => Err(e.into()),
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.owned() {
            let _ = fs::remove_file(&self.path);
        }
    }
}
