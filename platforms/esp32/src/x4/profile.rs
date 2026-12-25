//! Opt-in X4 setup defaults. The caller owns consent and must still verify
//! the destination on every connection. These plaintext fields are hints.
//! CRC-32 detects card damage, not tampering. Never serialize a whole form.
use alloc::string::String;
use core::fmt::Write as _;
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

#[cfg(test)]
mod tests;

pub(super) struct Profile {
    pub ssid: String,
    pub origin: String,
    pub user: String,
    pub bookorbit: bool,
}

// One FAT 8.3 stem reserved for this record. The normal 64-byte FAT helper
// cannot fit all four fields in one atomic update.
const FILE: &str = "x4sync.txt";
const MAX: usize = 512;

fn valid_origin(origin: &str) -> bool {
    if origin.len() > 160 {
        return false;
    }
    let Some(authority) = origin.strip_prefix("https://") else {
        return false;
    };
    if authority.contains('.') {
        return super::connect::parse_origin(origin).is_some();
    }
    // A short MagicDNS label is resolved by the host before TLS. Only a
    // single DNS label is allowed here, never a path or a literal address.
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    let label = match authority.split_once(':') {
        None => authority,
        Some((label, port))
            if !port.starts_with('0')
                && port.bytes().all(|c| c.is_ascii_digit())
                && port.parse::<u16>().is_ok() =>
        {
            label
        }
        _ => return false,
    };
    (1..=63).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && !label
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("xn--"))
        && label.bytes().any(|c| c.is_ascii_alphabetic())
        && !label
            .strip_prefix("0x")
            .or_else(|| label.strip_prefix("0X"))
            .is_some_and(|hex| hex.bytes().all(|c| c.is_ascii_hexdigit()))
        && label
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

fn valid(ssid: &str, origin: &str, user: &str) -> bool {
    let printable = |s: &str| s.bytes().all(|b| (32..=126).contains(&b));
    (1..=32).contains(&ssid.len())
        && printable(ssid)
        && !ssid.trim().is_empty()
        && valid_origin(origin)
        && (1..=256).contains(&user.len())
        && printable(user)
        && user.trim() == user
}

fn decode(bytes: &[u8]) -> Option<(&str, &str, &str, bool)> {
    let text = core::str::from_utf8(bytes).ok()?.strip_suffix('\n')?;
    let (fields, crc) = text.rsplit_once('\n')?;
    if crc.len() != 8
        || !crc.bytes().all(|b| b.is_ascii_hexdigit())
        || u32::from_str_radix(crc, 16).ok()? != crc32fast::hash(fields.as_bytes())
    {
        return None;
    }
    let mut lines = fields.strip_prefix("x4sync1\n")?.split('\n');
    let bookorbit = match lines.next()? {
        "0" => false,
        "1" => true,
        _ => return None,
    };
    let (ssid, origin, user) = (lines.next()?, lines.next()?, lines.next()?);
    (lines.next().is_none() && valid(ssid, origin, user)).then_some((ssid, origin, user, bookorbit))
}

// The mount is single-writer. FAT has no links and ESP-IDF need not
// implement lstat. On virtual cards reject both redirects and aliases.
fn inspect(path: &Path, directory: bool, writing: bool) -> io::Result<bool> {
    #[cfg(not(target_os = "espidf"))]
    let result = path.symlink_metadata();
    #[cfg(target_os = "espidf")]
    let result = path.metadata();
    let meta = match result {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        result => result?,
    };
    if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
        return Err(ErrorKind::InvalidData.into());
    }
    #[cfg(all(unix, not(target_os = "espidf")))]
    if !directory && std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
        return Err(ErrorKind::InvalidData.into());
    }
    if cfg!(not(target_os = "espidf")) && writing && meta.permissions().readonly() {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(true)
}

fn record(root: &Path, writing: bool) -> io::Result<PathBuf> {
    #[cfg(not(target_os = "espidf"))]
    inspect(root, true, false)?;
    let dir = root.join("Sinopia");
    inspect(&dir, true, writing)?;
    let path = dir.join(FILE);
    if writing {
        for ext in ["txt", "bak", "new"] {
            inspect(&path.with_extension(ext), false, true)?;
        }
    }
    Ok(path)
}

fn read(path: &Path) -> io::Result<Option<Profile>> {
    if !inspect(path, false, false)? {
        return Ok(None);
    }
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    if len > MAX as u64 {
        return Ok(None);
    }
    let mut buf = [0; MAX];
    let bytes = &mut buf[..len as usize];
    file.read_exact(bytes)?;
    let Some((ssid, origin, user, bookorbit)) = decode(bytes) else {
        return Ok(None);
    };
    let copy = |s: &str| -> io::Result<String> {
        let mut value = String::new();
        value
            .try_reserve_exact(s.len())
            .map_err(|_| ErrorKind::OutOfMemory)?;
        value.push_str(s);
        Ok(value)
    };
    Ok(Some(Profile {
        ssid: copy(ssid)?,
        origin: copy(origin)?,
        user: copy(user)?,
        bookorbit,
    }))
}

/// Read committed records only. A reset between renames leaves the old
/// record in .bak. Missing or damaged defaults give an empty form.
pub(super) fn load(root: &Path) -> io::Result<Option<Profile>> {
    let path = record(root, false)?;
    match read(&path)? {
        None => read(&path.with_extension("bak")),
        found => Ok(found),
    }
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Call only when Remember was selected. Sync before rotating the last
/// valid record. Retire the previous identity once publication succeeds.
pub(super) fn save(
    root: &Path,
    ssid: &str,
    origin: &str,
    user: &str,
    bookorbit: bool,
) -> io::Result<()> {
    if !valid(ssid, origin, user) {
        return Err(ErrorKind::InvalidInput.into());
    }
    let path = record(root, true)?;
    let staged = path.with_extension("new");
    let backup = path.with_extension("bak");
    let primary = read(&path)?;
    if primary.as_ref().is_some_and(|p| {
        p.ssid == ssid && p.origin == origin && p.user == user && p.bookorbit == bookorbit
    }) {
        remove(&staged)?;
        return remove(&backup);
    }
    let mut text = String::new();
    text.try_reserve_exact(MAX)
        .map_err(|_| ErrorKind::OutOfMemory)?;
    write!(
        text,
        "x4sync1\n{}\n{ssid}\n{origin}\n{user}",
        u8::from(bookorbit)
    )
    .unwrap();
    let crc = crc32fast::hash(text.as_bytes());
    writeln!(text, "\n{crc:08x}").unwrap();
    let dir = root.join("Sinopia");
    if !dir.try_exists()? {
        fs::create_dir(&dir)?;
    }
    let mut file = File::create(&staged)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    if primary.is_some() {
        remove(&backup)?;
        fs::rename(&path, &backup)?;
    } else {
        remove(&path)?;
    }
    fs::rename(staged, path)?;
    remove(&backup)
}

/// Remove unpublished and fallback copies first so a forgotten profile
/// cannot reappear through recovery. Never create a directory on opt-out.
pub(super) fn forget(root: &Path) -> io::Result<()> {
    let path = record(root, true)?;
    remove(&path.with_extension("new"))?;
    remove(&path.with_extension("bak"))?;
    remove(&path)
}
