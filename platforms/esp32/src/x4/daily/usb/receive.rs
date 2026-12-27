//! One opt-in transfer. At most four 512-byte reads per input poll. Do
//! not touch the card until the exact payload and CRC are available.
use super::{super::sleep, UsbSerial};
pub(super) const IMAGE: &str = "sleep.mono";
use alloc::{string::String, vec::Vec};
use sinopia_device::typography::{self, InstallError};
use sinopia_storage::font_file::{MAX_FILE, valid_filename};
use std::{
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};

const MAX_LINE: usize = 1100;
const BLOCK: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    Image,
    Installed,
    LostReceipt,
    Cancelled,
    Disconnected,
    Timeout,
    BadData,
    Rejected(InstallError),
}

impl End {
    fn code(self) -> &'static str {
        match self {
            Self::Cancelled => "CANCELLED",
            Self::Disconnected | Self::BadData => "PROTOCOL",
            Self::Timeout => "TIMEOUT",
            Self::Rejected(reason) => match reason {
                InstallError::Name => "NAME",
                InstallError::Size => "SIZE",
                InstallError::Invalid => "INVALID",
                InstallError::Full => "FULL",
                InstallError::Exists => "EXISTS",
                InstallError::Storage => "STORAGE",
                InstallError::Memory => "MEMORY",
            },
            Self::Image | Self::Installed | Self::LostReceipt => unreachable!(),
        }
    }
}

struct Upload {
    name: String,
    data: Vec<u8>,
    length: usize,
    crc: u32,
}

fn lower_hex(value: &str) -> bool {
    value.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
}

fn decimal(field: &str) -> Option<usize> {
    field
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| field.parse().ok())
        .flatten()
}

impl Upload {
    fn begin(size: &str, crc: &str, name: &str) -> Result<Self, End> {
        let length = decimal(size)
            .filter(|n| (12..=MAX_FILE).contains(n))
            .ok_or(End::Rejected(InstallError::Size))?;
        if name == IMAGE {
            if length != sleep::BYTES {
                return Err(End::Rejected(InstallError::Size));
            }
        } else if !valid_filename(name) {
            return Err(End::Rejected(InstallError::Name));
        }
        if crc.len() != 8 || !lower_hex(crc) {
            return Err(End::BadData);
        }
        let crc = u32::from_str_radix(crc, 16).map_err(|_| End::BadData)?;
        let mut key = String::new();
        let mut data = Vec::new();
        let oom = |_| End::Rejected(InstallError::Memory);
        key.try_reserve_exact(name.len()).map_err(oom)?;
        key.push_str(name);
        data.try_reserve_exact(length).map_err(oom)?;
        Ok(Self {
            name: key,
            data,
            length,
            crc,
        })
    }

    fn append(&mut self, offset: &str, hex: &str) -> Result<usize, End> {
        if decimal(offset) != Some(self.data.len())
            || hex.is_empty()
            || hex.len() > 2 * BLOCK
            || !hex.len().is_multiple_of(2)
            || hex.len() / 2 > self.length - self.data.len()
            || !lower_hex(hex)
        {
            return Err(End::BadData);
        }
        let nibble = |b: u8| if b <= b'9' { b - b'0' } else { b - b'a' + 10 };
        for pair in hex.as_bytes().as_chunks::<2>().0 {
            self.data.push(nibble(pair[0]) << 4 | nibble(pair[1]));
        }
        Ok(self.data.len())
    }
}

pub(super) struct Receiver {
    pub(super) index: Option<usize>,
    pub(super) allow_image: bool,
    line: Vec<u8>,
    id: Option<u64>,
    upload: Option<Upload>,
    opened: Instant,
    last: Instant,
}

fn reply(port: &mut dyn UsbSerial, id: u64, msg: core::fmt::Arguments<'_>) -> Result<(), End> {
    let mut buf = [0u8; 64];
    let mut out = &mut buf[..];
    writeln!(out, "SNP1 {id:016x} {msg}").map_err(|_| End::BadData)?;
    let used = 64 - out.len();
    port.send(&buf[..used]).map_err(|_| End::Disconnected)
}

impl Receiver {
    pub(super) fn new() -> Result<Self, End> {
        let mut line = Vec::new();
        line.try_reserve_exact(MAX_LINE)
            .map_err(|_| End::Rejected(InstallError::Memory))?;
        let opened = Instant::now();
        Ok(Self {
            index: None,
            allow_image: false,
            line,
            id: None,
            upload: None,
            opened,
            last: opened,
        })
    }

    pub(super) fn progress(&self) -> Option<(&str, usize, usize)> {
        let u = self.upload.as_ref()?;
        Some((&u.name, u.data.len(), u.length))
    }

    pub(super) fn cancel(&self, port: &mut dyn UsbSerial) {
        self.notify(port, End::Cancelled);
    }

    fn notify(&self, port: &mut dyn UsbSerial, reason: End) {
        if let Some(id) = self.id {
            let _ = reply(port, id, format_args!("ERR {}", reason.code()));
        }
    }

    pub(super) fn poll(&mut self, root: &Path, port: &mut dyn UsbSerial) -> Option<End> {
        match self.advance(root, port) {
            Ok(result) => result,
            Err(reason) => {
                if reason != End::Disconnected {
                    self.notify(port, reason);
                }
                Some(reason)
            }
        }
    }

    fn advance(&mut self, root: &Path, port: &mut dyn UsbSerial) -> Result<Option<End>, End> {
        let idle = if self.id.is_some() { 30 } else { 120 };
        if self.opened.elapsed() >= Duration::from_secs(600)
            || self.last.elapsed() >= Duration::from_secs(idle)
        {
            return Err(End::Timeout);
        }
        let mut block = [0; BLOCK];
        for _ in 0..4 {
            let count = match port.read(&mut block) {
                Ok(0) => break,
                Ok(n) if n <= BLOCK => n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                _ => return Err(End::Disconnected),
            };
            for &byte in &block[..count] {
                if byte == b'\n' {
                    let mut line = core::mem::take(&mut self.line);
                    let result = self.packet(root, port, &line)?;
                    line.clear();
                    self.line = line;
                    if result.is_some() {
                        return Ok(result);
                    }
                } else if self.line.len() < MAX_LINE - 1 {
                    self.line.push(byte);
                } else {
                    return Err(End::BadData);
                }
            }
        }
        Ok(None)
    }

    fn packet(
        &mut self,
        root: &Path,
        port: &mut dyn UsbSerial,
        line: &[u8],
    ) -> Result<Option<End>, End> {
        let raw = line.strip_suffix(b"\r").unwrap_or(line);
        if !raw.starts_with(b"SNP1 ") {
            return Ok(None);
        }
        let line = core::str::from_utf8(raw).map_err(|_| End::BadData)?;
        let mut fields = line[5..].split(' ');
        let token = fields.next().ok_or(End::BadData)?;
        if token.len() != 16 || !lower_hex(token) {
            return Err(End::BadData);
        }
        let id = u64::from_str_radix(token, 16).map_err(|_| End::BadData)?;
        let cmd = fields.next().ok_or(End::BadData)?;
        if self.id.is_none() {
            if cmd != "HELLO" || fields.next().is_some() {
                return Ok(None);
            }
            self.id = Some(id);
            self.last = Instant::now();
            reply(port, id, format_args!("READY"))?;
            return Ok(None);
        }
        if self.id != Some(id) {
            return Ok(None);
        }
        self.last = Instant::now();
        match (
            cmd,
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) {
            ("BEGIN", Some(size), Some(crc), Some(name), None) if self.upload.is_none() => {
                if name == IMAGE && !self.allow_image {
                    return Err(End::Rejected(InstallError::Name));
                }
                self.upload = Some(Upload::begin(size, crc, name)?);
                reply(port, id, format_args!("ACK 0"))?;
            }
            ("DATA", Some(offset), Some(hex), None, None) => {
                let next = self
                    .upload
                    .as_mut()
                    .ok_or(End::BadData)?
                    .append(offset, hex)?;
                reply(port, id, format_args!("ACK {next}"))?;
            }
            ("END", None, None, None, None) => {
                let upload = self.upload.take().ok_or(End::BadData)?;
                if upload.data.len() != upload.length {
                    return Err(End::BadData);
                }
                if crc32fast::hash(&upload.data) != upload.crc {
                    let _ = reply(port, id, format_args!("ERR CHECKSUM"));
                    return Ok(Some(End::BadData));
                }
                if upload.name == IMAGE {
                    sleep::install(root, &upload.data)
                        .map_err(|_| End::Rejected(InstallError::Storage))?;
                    // The card already committed, even if the host missed OK.
                    let _ = reply(port, id, format_args!("OK"));
                    return Ok(Some(End::Image));
                }
                self.index = typography::install_live(
                    &root.join("Sinopia"),
                    crate::FONT,
                    upload.name,
                    upload.data,
                )
                .map_err(End::Rejected)?;
                return Ok(Some(if reply(port, id, format_args!("OK")).is_ok() {
                    End::Installed
                } else {
                    End::LostReceipt
                }));
            }
            ("CANCEL", None, None, None, None) => return Err(End::Cancelled),
            _ => return Err(End::BadData),
        }
        Ok(None)
    }
}

#[cfg(all(test, not(target_os = "espidf")))]
mod tests;
