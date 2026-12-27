//! Opt-in X4 setup defaults. The caller owns consent and must still verify
//! the destination on every connection. Version 1 contains public fields.
//! Version 2 masks passwords per device. An empty SSID and Wi-Fi password
//! together indicate a service login independent of the shared Wi-Fi list.
//! CRC-32 detects card damage, not tampering. Never serialize a whole form.
use super::connect::{Form, Route};
use alloc::{string::String, vec::Vec};
use core::fmt::Write as _;
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

#[cfg(test)]
mod tests;
pub(crate) mod wifi;

struct Profile {
    pub ssid: String,
    pub origin: String,
    pub user: String,
    pub bookorbit: bool,
    passwords: Option<Passwords>,
}

// One FAT 8.3 stem reserved for this record. The normal 64-byte FAT helper
// cannot fit all four fields in one atomic update.
const OPDS_HEADER: &[u8] = b"x4opds2\0";
const FILE: &str = "x4sync.txt";
const MAX: usize = 512;
const HEADER: &[u8] = b"x4sync2\0";
// Header, provider, five separators, bounded ASCII fields and CRC.
const FULL_MAX: usize = HEADER.len() + 1 + 5 + 1023 + 4;

// Like CrossPoint, hide values from a casual glance at a card. The device
// address is public. Anyone with the card should be considered able to
// read or modify these fields. Never use this for a Tailscale identity.
fn mask(body: &mut [u8], device: [u8; 6]) {
    let pattern = crc32fast::hash(&device).to_le_bytes();
    for (byte, part) in body.iter_mut().zip(pattern.iter().cycle()) {
        *byte ^= part | 0x80;
    }
}

struct Passwords([String; 2]);
impl Drop for Passwords {
    fn drop(&mut self) {
        for password in &mut self.0 {
            core::mem::take(password).into_bytes().fill(0);
        }
    }
}

fn valid_origin(origin: &str) -> bool {
    origin.len() <= 160 && Route::for_origin(origin).is_some()
}

fn printable(text: &str) -> bool {
    text.bytes().all(|b| (32..=126).contains(&b))
}

fn valid_name(ssid: &str) -> bool {
    (1..=32).contains(&ssid.len()) && printable(ssid) && !ssid.trim().is_empty()
}

fn valid(ssid: &str, origin: &str, user: &str) -> bool {
    valid_name(ssid) && valid_service(origin, user)
}

fn valid_service(origin: &str, user: &str) -> bool {
    valid_origin(origin)
        && (1..=256).contains(&user.len())
        && printable(user)
        && user.trim() == user
}

fn valid_fields(
    ssid: &str,
    wifi: &str,
    origin: &str,
    user: &str,
    sync: &str,
    catalog: bool,
) -> bool {
    // Service-only profiles may omit the password. An empty username
    // denotes public access only in a separate catalog profile.
    if ssid.is_empty() && wifi.is_empty() && sync.is_empty() {
        return valid_service(origin, user) || (catalog && user.is_empty() && valid_origin(origin));
    }
    ((ssid.is_empty() && wifi.is_empty()) || wifi::valid(ssid, wifi))
        && valid_service(origin, user)
        && (1..=512).contains(&sync.len())
        && printable(sync)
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
pub(super) fn inspect(path: &Path, directory: bool, writing: bool) -> io::Result<bool> {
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

fn record(root: &Path, writing: bool, catalog: bool) -> io::Result<PathBuf> {
    record_path(root, writing, if catalog { "x4opds.txt" } else { FILE })
}

fn record_path(root: &Path, writing: bool, filename: &str) -> io::Result<PathBuf> {
    #[cfg(not(target_os = "espidf"))]
    inspect(root, true, false)?;
    let dir = root.join("Sinopia");
    inspect(&dir, true, writing)?;
    let path = dir.join(filename);
    if writing {
        for ext in ["txt", "bak", "new"] {
            inspect(&path.with_extension(ext), false, true)?;
        }
    }
    Ok(path)
}

fn read(path: &Path, device: Option<[u8; 6]>) -> io::Result<Option<Profile>> {
    if !inspect(path, false, false)? {
        return Ok(None);
    }
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    if len > FULL_MAX as u64 {
        return Ok(None);
    }
    let mut buf = [0; FULL_MAX];
    let bytes = &mut buf[..len as usize];
    file.read_exact(bytes)?;
    let result = if path.file_stem().is_some_and(|s| s == "x4opds") {
        if !bytes.starts_with(OPDS_HEADER) {
            Ok(None)
        } else {
            parse(bytes, device)
        }
    } else if bytes.starts_with(OPDS_HEADER) {
        Ok(None)
    } else {
        parse(bytes, device)
    };
    bytes.fill(0);
    result
}

fn decode_saved(data: &[u8], catalog: bool) -> Option<(&str, &str, &str, bool, &str, &str)> {
    let mut fields = core::str::from_utf8(data).ok()?.split('\n');
    // 0/1 retain the complete legacy profile contract. 2/3 explicitly
    // mark an account without a saved password. 4 is public OPDS only.
    let tag = fields.next()?;
    let provider = match tag {
        "0" | "2" => false,
        "1" | "3" => true,
        "4" if catalog => true,
        _ => return None,
    };
    let (ssid, origin, user) = (fields.next()?, fields.next()?, fields.next()?);
    let (wifi, sync) = (fields.next()?, fields.next()?);
    if sync.is_empty() != matches!(tag, "2" | "3" | "4") || user.is_empty() != (tag == "4") {
        return None;
    }
    (fields.next().is_none() && valid_fields(ssid, wifi, origin, user, sync, catalog))
        .then_some((ssid, origin, user, provider, wifi, sync))
}

fn parse(bytes: &mut [u8], device: Option<[u8; 6]>) -> io::Result<Option<Profile>> {
    let catalog = bytes.starts_with(OPDS_HEADER);
    let (ssid, origin, user, bookorbit, secrets) = if bytes.starts_with(HEADER) || catalog {
        let Some(id) = device else {
            return Err(ErrorKind::Unsupported.into());
        };
        let body = &mut bytes[HEADER.len()..];
        mask(body, id);
        let Some((data, checksum)) = body.split_last_chunk::<4>() else {
            return Ok(None);
        };
        if crc32fast::hash(data).to_le_bytes() != *checksum {
            return Ok(None);
        }
        let Some((ssid, origin, user, bookorbit, wifi, sync)) = decode_saved(data, catalog) else {
            return Ok(None);
        };
        (ssid, origin, user, bookorbit, Some([wifi, sync]))
    } else {
        let Some((ssid, origin, user, bookorbit)) = decode(bytes) else {
            return Ok(None);
        };
        (ssid, origin, user, bookorbit, None)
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
        passwords: match secrets {
            Some([wifi, sync]) => Some(Passwords([copy(wifi)?, copy(sync)?])),
            None => None,
        },
    }))
}

#[cfg(test)]
fn load(root: &Path) -> io::Result<Option<Profile>> {
    load_for(root, None)
}

/// Read committed records only. A reset between renames leaves the old
/// record in .bak. Missing or damaged defaults give an empty form.
fn load_for(root: &Path, device: Option<[u8; 6]>) -> io::Result<Option<Profile>> {
    load_account(root, device, false)
}

fn load_account(
    root: &Path,
    device: Option<[u8; 6]>,
    catalog: bool,
) -> io::Result<Option<Profile>> {
    let path = record(root, false, catalog)?;
    match read(&path, device)? {
        None => read(&path.with_extension("bak"), device),
        found => Ok(found),
    }
}

pub(super) fn catalog_status(root: &Path, device: [u8; 6]) -> &'static str {
    match load_account(root, Some(device), true) {
        Ok(Some(_)) => "Saved",
        Ok(None) => "Set up",
        Err(_) => "Check card",
    }
}

pub(super) fn restore(root: &Path, form: &mut Form, device: Option<[u8; 6]>) {
    form.can_save_passwords = device.is_some();
    match load_account(root, device, form.catalog) {
        Ok(Some(p)) => {
            let restored = if let Some(Passwords([wifi, sync])) = &p.passwords {
                form.recall([&p.ssid, wifi, &p.origin, &p.user, sync], p.bookorbit)
            } else {
                form.restore(&p.ssid, &p.origin, &p.user, p.bookorbit)
            };
            if !restored {
                form.message = Some("Cannot use saved setup on this reader.");
            }
        }
        Err(_) => form.message = Some("Could not read saved setup."),
        Ok(None) if form.catalog => {
            if let Ok(Some(p)) = load_for(root, device) {
                let wifi = p.passwords.as_ref().map_or("", |s| s.0[0].as_str());
                form.catalog_defaults(&p.ssid, wifi, if p.bookorbit { &p.origin } else { "" });
            }
        }
        Ok(None) => {}
    }
}

pub(super) fn save_form(root: &Path, form: &Form, device: Option<[u8; 6]>) -> io::Result<()> {
    if !form.remember() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let (ssid, wifi, origin, user, sync) = form.fields();
    if !form.save_passwords && form.mode == super::connect::Mode::Session {
        if form.catalog {
            return Err(ErrorKind::Unsupported.into());
        }
        return save(root, ssid, origin, user, form.bookorbit());
    }
    let sync = if form.save_passwords { sync } else { "" };
    if !valid_fields(ssid, wifi, origin, user, sync, form.catalog)
        || form.public_catalog() != user.is_empty()
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    let id = device.ok_or(ErrorKind::Unsupported)?;
    if ssid.is_empty() {
        wifi::materialize(root, id)?;
    }
    let path = record(root, true, form.catalog)?;
    let primary = read(&path, Some(id))?;
    if primary.as_ref().is_some_and(|p| {
        p.ssid == ssid
            && p.origin == origin
            && p.user == user
            && p.bookorbit == form.bookorbit()
            && p.passwords
                .as_ref()
                .is_some_and(|v| v.0[0] == wifi && v.0[1] == sync)
    }) {
        return cleanup(&path);
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(FULL_MAX)
        .map_err(|_| ErrorKind::OutOfMemory)?;
    bytes.extend_from_slice(if form.catalog { OPDS_HEADER } else { HEADER });
    bytes.push(if form.public_catalog() {
        b'4'
    } else {
        let tag = if sync.is_empty() { b'2' } else { b'0' };
        tag + u8::from(form.bookorbit())
    });
    for field in [ssid, origin, user, wifi, sync] {
        bytes.push(b'\n');
        bytes.extend_from_slice(field.as_bytes());
    }
    let crc = crc32fast::hash(&bytes[HEADER.len()..]);
    bytes.extend_from_slice(&crc.to_le_bytes());
    mask(&mut bytes[HEADER.len()..], id);
    publish(root, &path, &bytes, primary.is_some())
}

fn cleanup(path: &Path) -> io::Result<()> {
    remove(&path.with_extension("new"))?;
    remove(&path.with_extension("bak"))
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Call only when Remember was selected. Sync before rotating the last
/// valid record. Retire the previous identity once publication succeeds.
fn save(root: &Path, ssid: &str, origin: &str, user: &str, bookorbit: bool) -> io::Result<()> {
    if !valid(ssid, origin, user) {
        return Err(ErrorKind::InvalidInput.into());
    }
    let path = record(root, true, false)?;
    let primary = read(&path, None)?;
    if primary.as_ref().is_some_and(|p| {
        p.ssid == ssid && p.origin == origin && p.user == user && p.bookorbit == bookorbit
    }) {
        return cleanup(&path);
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
    publish(root, &path, text.as_bytes(), primary.is_some())
}

fn publish(root: &Path, path: &Path, bytes: &[u8], rotate: bool) -> io::Result<()> {
    let staged = path.with_extension("new");
    let backup = path.with_extension("bak");
    let dir = root.join("Sinopia");
    if !dir.try_exists()? {
        fs::create_dir(&dir)?;
    }
    let mut file = File::create(&staged)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    // Verify the staged bytes before retiring a working profile.
    let mut check = [0; FULL_MAX];
    let mut file = File::open(&staged)?;
    file.read_exact(&mut check[..bytes.len()])?;
    if check[..bytes.len()] != *bytes || file.metadata()?.len() != bytes.len() as u64 {
        return Err(ErrorKind::InvalidData.into());
    }
    drop(file);
    if rotate {
        remove(&backup)?;
        fs::rename(path, &backup)?;
    } else {
        remove(path)?;
    }
    fs::rename(staged, path)?;
    remove(&backup)
}

/// Remove unpublished and fallback copies first so a forgotten profile
/// cannot reappear through recovery. Never create a directory on opt-out.
#[cfg(test)]
pub(super) fn forget(root: &Path) -> io::Result<()> {
    forget_account(root, false)
}

pub(super) fn forget_account(root: &Path, catalog: bool) -> io::Result<()> {
    let path = record(root, true, catalog)?;
    cleanup(&path)?;
    remove(&path)
}
