//! Validate with the same device fonts and streaming layout as desktop
//! device staging. A damaged later chapter must not become a shelf entry.
use super::super::{DEFAULT_SIZE, FONT, Probe};
use alloc::rc::Rc;
use core::cell::Cell;
use sinopia_core::{BookId, EpubError, Input, Publication, ReadAt, TextReader, TextStyle, View};
use sinopia_reader::Limits;
use sinopia_storage::ReadSeekReader;
use std::{
    fs::File,
    io::{self, ErrorKind},
};

const READ_BUDGET: usize = 128 << 20;
const PAGE_LIMIT: usize = 16_384;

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

pub(super) fn book(file: &File, check: &dyn Fn() -> io::Result<()>) -> io::Result<BookId> {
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
        let limits = Limits::embedded();
        let book = Rc::new(Publication::with_limits(source, limits.epub).map_err(invalid)?);
        let mut frame = limits.frame(480, 800).map_err(io::Error::other)?;
        let mut first = |font: &'static [u8]| {
            check()?;
            let reader = TextReader::from_publication(
                book.clone(),
                0,
                font,
                &frame,
                TextStyle::new(DEFAULT_SIZE),
            )
            .map_err(invalid)?;
            check()?;
            reader.render(&mut frame);
            if reader.page_text().trim().is_empty() || frame.pixels().iter().all(|&b| b == 255) {
                return Err(io::Error::from(ErrorKind::InvalidData));
            }
            Ok(reader)
        };
        drop(first(sinopia_fonts::SANS)?);
        let mut reader = first(FONT)?;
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
