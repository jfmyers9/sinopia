//! Validate with the same device fonts and streaming layout as desktop
//! device staging. A damaged later chapter must not become a shelf entry.
use core::cell::Cell;
use sinopia_core::{BookId, EpubError, Input, Publication, ReadAt, TextReader, TextStyle, View};
use sinopia_core::{EpubLimits, Frame, PixelFormat};
use sinopia_storage::ReadSeekReader;
use std::rc::Rc;
use std::{
    fs::File,
    io::{self, ErrorKind},
};

const READ_BUDGET: usize = 128 << 20;
const PAGE_LIMIT: usize = 16_384;

// Account for seeks and tiny ZIP reads as well as payload bytes. Keep the
// exhausted state sticky, since optional navigation may ignore a read error.
pub struct Probe<'a> {
    pub file: ReadSeekReader<&'a File>,
    pub remaining: &'a Cell<Option<usize>>,
}

impl ReadAt for Probe<'_> {
    type Error = io::Error;

    fn size(&self) -> io::Result<u64> {
        self.file.size()
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let left = self
            .remaining
            .get()
            .and_then(|n| n.checked_sub(buf.len().max(512)));
        self.remaining.set(left);
        if left.is_none() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.file.read_exact_at(offset, buf)
    }
}

struct Source<'a> {
    probe: Probe<'a>,
    length: u64,
    check: &'a dyn Fn() -> io::Result<()>,
    failed: &'a Cell<Option<ErrorKind>>,
}

impl ReadAt for Source<'_> {
    type Error = io::Error;

    fn size(&self) -> io::Result<u64> {
        Ok(self.length)
    }

    fn read_exact_at(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        // Optional navigation can ignore an archive read error. A limit,
        // cancellation or failed card read must still abort publication.
        if let Some(kind) = self.failed.get() {
            return Err(kind.into());
        }
        // A seek past EOF on a writable FatFs handle can extend the file.
        // Never seek outside the synced response, even for malformed ZIPs.
        if at > self.length || buf.len() as u64 > self.length - at {
            self.failed.set(Some(ErrorKind::InvalidData));
            return Err(ErrorKind::InvalidData.into());
        }
        (self.check)()
            .and_then(|()| self.probe.read_exact_at(at, buf))
            .inspect_err(|e| self.failed.set(Some(e.kind())))
    }
}

pub fn book(file: &File, check: &dyn Fn() -> io::Result<()>) -> io::Result<BookId> {
    let remaining = Cell::new(Some(READ_BUDGET));
    let failed = Cell::new(None);
    let source = Source {
        length: file.metadata()?.len(),
        probe: Probe {
            // ESP-IDF FAT has no dup. Borrow the one seekable staging handle.
            file: ReadSeekReader::new(file),
            remaining: &remaining,
        },
        check,
        failed: &failed,
    };
    let invalid = |_: EpubError| io::Error::from(ErrorKind::InvalidData);
    let validate = || {
        let book =
            Rc::new(Publication::with_limits(source, EpubLimits::embedded()).map_err(invalid)?);
        let mut frame =
            Frame::with_format(480, 800, PixelFormat::Mono1, 48000).map_err(io::Error::other)?;
        let mut first = |font: &'static [u8]| {
            check()?;
            let reader =
                TextReader::from_publication(book.clone(), 0, font, &frame, TextStyle::new(24))
                    .map_err(invalid)?;
            check()?;
            reader.render(&mut frame);
            if reader.page_text().trim().is_empty() || frame.pixels().iter().all(|&b| b == 255) {
                return Err(io::Error::from(ErrorKind::InvalidData));
            }
            Ok(reader)
        };
        drop(first(sinopia_fonts::SANS)?);
        let mut reader = first(sinopia_fonts::SERIF)?;
        drop(frame);
        for _ in 0..PAGE_LIMIT {
            check()?;
            if !reader.try_turn(Input::Next).map_err(invalid)? {
                return Ok(book.book_id());
            }
        }
        Err(ErrorKind::FileTooLarge.into())
    };
    let result = validate();
    if remaining.get().is_none() {
        return Err(ErrorKind::FileTooLarge.into());
    }
    if let Some(kind) = failed.get() {
        return Err(kind.into());
    }
    result
}
