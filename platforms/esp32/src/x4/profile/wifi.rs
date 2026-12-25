//! Preferred first, shared by both services. A committed empty list is
//! significant: never re-import an old account after the last removal.
//! Use the account store's single-writer FAT rotation and reversible mask.
use super::{inspect, load_account, mask, printable, publish, record_path, valid_name};
use crate::x4::connect::Networks;
use alloc::vec::Vec;
use std::{
    fs::File,
    io::{self, ErrorKind, Read},
    path::Path,
};

const FILE: &str = "x4wifi.txt";
const HEADER: &[u8] = b"x4wifi1\0";
const LIMIT: usize = 5;
const PAYLOAD: usize = LIMIT * (32 + 1 + 63 + 1);
const MAX: usize = HEADER.len() + PAYLOAD + 4;

pub(super) fn valid(name: &str, password: &str) -> bool {
    valid_name(name) && (8..=63).contains(&password.len()) && printable(password)
}

// One bounded allocation. No Debug, no password copies for lookup, no
// reallocations leaving discarded passwords behind.
#[derive(Default)]
pub(crate) struct Saved(Vec<u8>);

impl Drop for Saved {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

impl Saved {
    fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        let mut fields = core::str::from_utf8(&self.0)
            .expect("validated ASCII")
            .split_terminator('\n');
        core::iter::from_fn(move || Some((fields.next()?, fields.next()?)))
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.entries().map(|(name, _)| name)
    }

    pub(crate) fn password(&self, name: &str) -> Option<&str> {
        self.entries()
            .find(|(ssid, _)| *ssid == name)
            .map(|(_, key)| key)
    }

    pub(crate) fn choose(&self, visible: &Networks) -> Option<&str> {
        self.names().find(|name| visible.contains(name))
    }

    fn push(&mut self, name: &str, password: &str) -> io::Result<()> {
        if !valid(name, password) || self.names().count() == LIMIT || self.password(name).is_some()
        {
            return Err(ErrorKind::InvalidData.into());
        }
        if self.0.is_empty() {
            self.0
                .try_reserve_exact(PAYLOAD)
                .map_err(|_| ErrorKind::OutOfMemory)?;
        }
        for field in [name, password] {
            self.0.extend_from_slice(field.as_bytes());
            self.0.push(b'\n');
        }
        Ok(())
    }
}

fn checksum(data: &[u8], device: [u8; 6]) -> [u8; 4] {
    let mut hash = crc32fast::Hasher::new();
    hash.update(&device);
    hash.update(data);
    hash.finalize().to_le_bytes()
}

fn decode(bytes: &mut [u8], device: [u8; 6]) -> io::Result<Saved> {
    if !bytes.starts_with(HEADER) {
        return Err(ErrorKind::InvalidData.into());
    }
    let body = &mut bytes[HEADER.len()..];
    mask(body, device);
    let (data, crc) = body.split_last_chunk::<4>().ok_or(ErrorKind::InvalidData)?;
    if checksum(data, device) != *crc || !(data.is_empty() || data.ends_with(b"\n")) {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut fields = core::str::from_utf8(data)
        .map_err(|_| ErrorKind::InvalidData)?
        .split_terminator('\n');
    let mut saved = Saved::default();
    while let Some(name) = fields.next() {
        saved.push(name, fields.next().ok_or(ErrorKind::InvalidData)?)?;
    }
    Ok(saved)
}

fn read(path: &Path, device: [u8; 6]) -> io::Result<Saved> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    if len > MAX as u64 {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut bytes = [0; MAX];
    let bytes = &mut bytes[..len as usize];
    file.read_exact(bytes)?;
    let saved = decode(bytes, device);
    bytes.fill(0);
    saved
}

fn write(root: &Path, device: [u8; 6], saved: &Saved, rotate: bool) -> io::Result<()> {
    let path = record_path(root, true, FILE)?;
    let mut bytes = [0; MAX];
    let end = HEADER.len() + saved.0.len();
    bytes[..HEADER.len()].copy_from_slice(HEADER);
    bytes[HEADER.len()..end].copy_from_slice(&saved.0);
    bytes[end..end + 4].copy_from_slice(&checksum(&saved.0, device));
    mask(&mut bytes[HEADER.len()..end + 4], device);
    publish(root, &path, &bytes[..end + 4], rotate)
}

// A damaged or foreign record is not an uninitialized card. A valid
// backup can recover a torn primary, but never rotate damage over it.
fn committed(root: &Path, device: [u8; 6]) -> io::Result<Option<(Saved, bool)>> {
    let path = record_path(root, false, FILE)?;
    let primary = if inspect(&path, false, false)? {
        match read(&path, device) {
            Ok(saved) => return Ok(Some((saved, true))),
            Err(error) if error.kind() == ErrorKind::InvalidData => Some(error),
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    let backup = path.with_extension("bak");
    if inspect(&backup, false, false)? {
        return Ok(Some((read(&backup, device)?, false)));
    }
    match primary {
        Some(error) => Err(error),
        None => Ok(None),
    }
}

// Only the original password opt-in transfers. Sync wins for duplicate
// SSIDs. Never infer a Wi-Fi credential from a service password.
fn legacy(root: &Path, device: [u8; 6]) -> io::Result<Saved> {
    let mut saved = Saved::default();
    for catalog in [false, true] {
        if let Some(account) = load_account(root, Some(device), catalog)?
            && let Some(passwords) = account.passwords
            && !account.ssid.is_empty()
            && saved.password(&account.ssid).is_none()
        {
            saved.push(&account.ssid, &passwords.0[0])?;
        }
    }
    Ok(saved)
}

pub(crate) fn load(root: &Path, device: [u8; 6]) -> io::Result<Saved> {
    migrate(root, device, false)
}

/// Before replacing a legacy service login, commit both previously opted-in
/// networks. Even an empty record disables any later legacy import.
pub(crate) fn materialize(root: &Path, device: [u8; 6]) -> io::Result<()> {
    migrate(root, device, true).map(drop)
}

fn migrate(root: &Path, device: [u8; 6], include_empty: bool) -> io::Result<Saved> {
    if let Some((saved, _)) = committed(root, device)? {
        return Ok(saved);
    }
    let saved = legacy(root, device)?;
    if include_empty || !saved.0.is_empty() {
        write(root, device, &saved, false)?;
    }
    Ok(saved)
}

/// Explicit opt-in or successful use of a saved network. Move it to the
/// front and retain up to four other networks in their previous order.
pub(crate) fn save(root: &Path, device: [u8; 6], name: &str, password: &str) -> io::Result<()> {
    if !valid(name, password) {
        return Err(ErrorKind::InvalidInput.into());
    }
    update(root, device, name, Some(password))
}

pub(crate) fn forget(root: &Path, device: [u8; 6], name: &str) -> io::Result<()> {
    if !valid_name(name) {
        return Err(ErrorKind::InvalidInput.into());
    }
    update(root, device, name, None)
}

fn update(root: &Path, device: [u8; 6], name: &str, password: Option<&str>) -> io::Result<()> {
    let (old, rotate) = match committed(root, device)? {
        Some(record) => record,
        None => (legacy(root, device)?, false),
    };
    if password.is_none() && old.password(name).is_none() {
        return if rotate {
            super::cleanup(&record_path(root, true, FILE)?)
        } else {
            write(root, device, &old, false)
        };
    }
    let mut next = Saved::default();
    if let Some(password) = password {
        next.push(name, password)?;
    }
    for (ssid, key) in old
        .entries()
        .filter(|(ssid, _)| *ssid != name)
        .take(LIMIT - 1)
    {
        next.push(ssid, key)?;
    }
    if rotate && old.0 == next.0 {
        return Ok(());
    }
    write(root, device, &next, rotate)
}
