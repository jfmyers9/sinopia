//! SNP1 stop-and-wait sender. Every packet has one absolute deadline,
//! including partial writes, fragmented replies and unrelated diagnostics.
use std::{
    fmt::Write as _,
    io::{self, Read, Write},
    time::{Duration, Instant},
};

const LINE: usize = 1100;
const PACKET: usize = 512;
const STEP: Duration = Duration::from_secs(8);
const FINAL: Duration = Duration::from_secs(30);
const TOTAL: Duration = Duration::from_secs(15 * 60);
const SLICE: Duration = Duration::from_millis(100);

pub(super) trait Link: Read + Write {
    /// Report only acknowledged bytes. Saving still needs the final OK.
    fn progress(&self, _percent: usize) {}

    /// Wait at most one slice. Spurious readiness is fine on nonblocking I/O.
    fn wait(&mut self, writing: bool, timeout: Duration) -> io::Result<()>;
}

#[derive(Debug, PartialEq)]
pub(super) enum Error {
    Disconnected,
    Timeout,
    Protocol,
    Rejected(&'static str),
    Cancelled,
    Uncertain,
}

impl Error {
    pub(super) fn message(&self) -> &'static str {
        match self {
            Self::Disconnected => "USB transfer interrupted. Check the reader and USB connection.",
            Self::Timeout => {
                "USB timed out. Choose Home → Settings → Reading defaults → Install via USB."
            }
            Self::Protocol => {
                "Unexpected USB reply. Check that the reader is ready for font installation."
            }
            Self::Rejected(reason) => reason,
            Self::Cancelled => "USB font transfer cancelled.",
            Self::Uncertain => {
                "Font installation result is uncertain. Check the reader before retrying."
            }
        }
    }
}

type Result<T> = std::result::Result<T, Error>;

fn reject(code: &[u8]) -> Error {
    Error::Rejected(match code {
        b"NAME" => "Reader rejected the font name (NAME).",
        b"SIZE" => "Reader rejected the file size (SIZE).",
        b"INVALID" => "Reader could not load this TrueType font (INVALID).",
        b"FULL" => "Reader font catalog is full (FULL).",
        b"EXISTS" => "Font already exists on the reader (EXISTS). Nothing was overwritten.",
        b"STORAGE" => "Reader could not save the font. Check the SD card (STORAGE).",
        b"MEMORY" => "Insufficient memory on the reader (MEMORY).",
        b"PROTOCOL" => "Reader rejected the USB request (PROTOCOL).",
        b"CHECKSUM" => "Reader detected damaged font data (CHECKSUM).",
        b"TIMEOUT" => "Reader timed out during font transfer (TIMEOUT).",
        b"CANCELLED" => "Font transfer cancelled on the reader (CANCELLED).",
        _ => return Error::Protocol,
    })
}

struct Session<'a, L> {
    link: &'a mut L,
    prefix: String,
    stop: &'a dyn Fn() -> bool,
    until: Instant,
    // Do not append a CANCEL command to an interrupted partial line.
    boundary: bool,
    end_sent: bool,
}

impl<L: Link> Session<'_, L> {
    fn io(
        &mut self,
        writing: bool,
        deadline: Instant,
        mut operation: impl FnMut(&mut L) -> io::Result<usize>,
    ) -> Result<usize> {
        loop {
            if (self.stop)() {
                return Err(Error::Cancelled);
            }
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or(Error::Timeout)?;
            let result = match self.link.wait(writing, left.min(SLICE)) {
                // In particular, don't start END after an interrupt in poll.
                Ok(()) if (self.stop)() => return Err(Error::Cancelled),
                Ok(()) if Instant::now() >= deadline => return Err(Error::Timeout),
                Ok(()) => operation(self.link),
                Err(e) => Err(e),
            };
            match result {
                Ok(0) => return Err(Error::Disconnected),
                Ok(n) => return Ok(n),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) =>
                {
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::TimedOut => return Err(Error::Timeout),
                Err(_) => return Err(Error::Disconnected),
            }
        }
    }

    fn request(&mut self, command: &str, expected: &str, timeout: Duration) -> Result<()> {
        let deadline = self.until.min(Instant::now() + timeout);
        let line = format!("{}{command}\n", self.prefix);
        if line.len() > LINE {
            return Err(Error::Protocol);
        }
        let mut left = line.as_bytes();
        while !left.is_empty() {
            let n = self.io(true, deadline, |link| link.write(left))?;
            left = left.get(n..).ok_or(Error::Protocol)?;
            self.boundary = left.is_empty();
        }

        self.end_sent = command == "END";
        let mut buf = [0; 256];
        let mut line = [0; LINE];
        let mut len = 0;
        let mut allowance = 64 * 1024usize;
        loop {
            let n = self.io(false, deadline, |link| link.read(&mut buf))?;
            allowance = allowance.checked_sub(n).ok_or(Error::Protocol)?;
            for &b in buf.get(..n).ok_or(Error::Protocol)? {
                if b != b'\n' {
                    if len < LINE {
                        line[len] = b;
                    }
                    len += 1;
                    continue;
                }
                let bytes = &line[..len.min(LINE)];
                let too_long = len >= LINE;
                len = 0;
                let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
                let Some(reply) = bytes.strip_prefix(self.prefix.as_bytes()) else {
                    // Never print diagnostics, invalid UTF-8 or another session's replies.
                    continue;
                };
                if too_long {
                    return Err(Error::Protocol);
                }
                if reply == expected.as_bytes() {
                    return Ok(());
                }
                if let Some(code) = reply.strip_prefix(b"ERR ") {
                    return Err(reject(code));
                }
                return Err(Error::Protocol);
            }
        }
    }

    fn upload(&mut self, name: &str, data: &[u8], crc: u32) -> Result<()> {
        self.request(
            &format!("BEGIN {} {crc:08x} {name}", data.len()),
            "ACK 0",
            STEP,
        )?;
        let mut offset = 0;
        let mut reported = 0;
        let mut packet = String::with_capacity(LINE);
        for chunk in data.chunks(PACKET) {
            packet.clear();
            write!(packet, "DATA {offset} ").unwrap();
            for b in chunk {
                write!(packet, "{b:02x}").unwrap();
            }
            offset += chunk.len();
            self.request(&packet, &format!("ACK {offset}"), STEP)?;
            let percent = offset * 100 / data.len();
            if percent / 10 > reported / 10 {
                self.link.progress(percent);
                reported = percent;
            }
        }
        // After END the reader may have committed even if its reply was lost.
        match self.request("END", "OK", FINAL) {
            Ok(()) => Ok(()),
            Err(e @ Error::Rejected(_)) => Err(e),
            Err(e) if !self.end_sent => Err(e),
            Err(_) => Err(Error::Uncertain),
        }
    }
}

pub(super) fn install(
    link: &mut impl Link,
    tag: u64,
    name: &str,
    data: &[u8],
    stop: &dyn Fn() -> bool,
) -> Result<()> {
    let mut session = Session {
        link,
        prefix: format!("SNP1 {tag:016x} "),
        stop,
        until: Instant::now() + TOTAL,
        boundary: true,
        end_sent: false,
    };
    let crc = crc32fast::hash(data);
    session.request("HELLO", "READY", STEP)?;
    let result = session.upload(name, data, crc);
    if session.boundary
        && matches!(
            result,
            Err(Error::Protocol | Error::Timeout | Error::Cancelled)
        )
    {
        // One best-effort abort, with its own short deadline even on Ctrl-C.
        session.stop = &|| false;
        session.until = Instant::now() + Duration::from_millis(500);
        let _ = session.request("CANCEL", "ERR CANCELLED", STEP);
    }
    result
}
