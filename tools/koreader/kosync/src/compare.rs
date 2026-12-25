//! A single user-requested progress lookup. No restore, retry or upload.
use crate::{Client, Document, Error, Request, Response, Sender, Service, TransportError};
use sinopia_core::{EpubLimits, Publication, ReadAt, ReadingPosition, location, xpointer};
use std::{
    cell::{Cell, RefCell},
    cmp::Ordering,
    io::{self, Read, Seek, SeekFrom},
};

/// Remote position relative to the supplied local EPUB passage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comparison {
    /// The server returned an empty progress object.
    Missing,
    Same,
    /// The remote passage is further through the linear spine.
    Ahead,
    /// The remote passage is earlier in the linear spine.
    Behind,
    /// A record exists without a unique, supported text XPointer.
    Unmapped,
}

impl Comparison {
    pub(super) fn exact(local: ReadingPosition, remote: ReadingPosition) -> Self {
        let (Some(here), Some(there)) = (local.chapter, remote.chapter) else {
            return Self::Unmapped;
        };
        match (there, remote.byte_offset).cmp(&(here, local.byte_offset)) {
            Ordering::Equal => Self::Same,
            Ordering::Greater => Self::Ahead,
            Ordering::Less => Self::Behind,
        }
    }
}

/// Adapt a dedicated seekable file to synchronous EPUB reads. Reads move
/// the cursor. The core's bounded adapters split these requests into sectors.
pub struct FileSource<F>(pub RefCell<F>);

impl<F: Read + Seek> ReadAt for FileSource<F> {
    type Error = io::Error;

    fn size(&self) -> io::Result<u64> {
        self.0
            .try_borrow_mut()
            .map_err(io::Error::other)?
            .seek(SeekFrom::End(0))
    }

    fn read_exact_at(&self, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
        let mut file = self.0.try_borrow_mut().map_err(io::Error::other)?;
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(bytes)
    }
}

/// Check an acknowledged local passage against one BookOrbit GET. Supply a
/// stable EPUB and a sender that pins the loopback placeholder to the trusted
/// service. The sender owns transport limits and cancellation. The original
/// file offset is restored on return unless the final seek itself fails.
pub fn compare_at<S: Sender>(
    sender: S,
    file: &mut (impl Read + Seek),
    position: ReadingPosition,
    username: &str,
    password: &str,
) -> Result<Comparison, Error> {
    compare_at_cancellable(sender, file, position, username, password, || false)
}

// Check at the actual transport boundary, before decoding even an empty
// record or translating the response status. The sender cancels blocked I/O.
struct Cancellable<S, C> {
    sender: S,
    cancelled: C,
}

impl<S: Sender, C: Fn() -> bool> Sender for Cancellable<S, C> {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        if (self.cancelled)() {
            return Err(TransportError::Cancelled);
        }
        let response = self.sender.send(request);
        if (self.cancelled)() {
            return Err(TransportError::Cancelled);
        }
        response
    }
}

// Keep one-shot input events asserted across parser errors and cleanup.
pub(super) fn latch(cancelled: impl Fn() -> bool) -> impl Fn() -> bool {
    let latched = Cell::new(false);
    move || {
        latched.set(latched.get() || cancelled());
        latched.get()
    }
}

/// Like [compare_at], with cooperative cancellation before each sector,
/// on both sides of the GET and during XPointer resolution. Share the
/// cancellation signal with the sender to interrupt in-flight operations.
pub fn compare_at_cancellable<S: Sender>(
    sender: S,
    file: &mut (impl Read + Seek),
    position: ReadingPosition,
    username: &str,
    password: &str,
    cancelled: impl Fn() -> bool,
) -> Result<Comparison, Error> {
    compare_service_at_cancellable(
        sender,
        file,
        position,
        Service::BookOrbit,
        username,
        password,
        cancelled,
    )
}

/// Like [compare_at_cancellable], with an explicit service and no fallback.
/// The sender should require [crate::progress_request] to match that service
/// before remapping the placeholder to its trusted HTTPS origin.
pub fn compare_service_at_cancellable<S: Sender>(
    sender: S,
    file: &mut (impl Read + Seek),
    position: ReadingPosition,
    service: Service,
    username: &str,
    password: &str,
    cancelled: impl Fn() -> bool,
) -> Result<Comparison, Error> {
    let cancelled = latch(cancelled);
    if cancelled() {
        return Err(Error::Transport(TransportError::Cancelled));
    }
    let client = Client::loopback(
        Cancellable {
            sender,
            cancelled: &cancelled,
        },
        1,
        service,
        username,
        password,
        "Sinopia",
        "local",
    )?;
    let cursor = file.stream_position().map_err(|_| Error::InvalidLocal)?;
    let result = compare(
        client,
        &FileSource(RefCell::new(&mut *file)),
        position,
        &cancelled,
    );
    let restored = file.seek(SeekFrom::Start(cursor));
    if cancelled() {
        return Err(Error::Transport(TransportError::Cancelled));
    }
    restored.map_err(|_| Error::InvalidLocal)?;
    result
}

fn compare(
    mut client: Client<impl Sender>,
    source: &impl ReadAt,
    position: ReadingPosition,
    cancelled: &impl Fn() -> bool,
) -> Result<Comparison, Error> {
    let limits = EpubLimits {
        collected_chapter_bytes: 0,
        ..EpubLimits::embedded()
    };
    position.chapter.ok_or(Error::InvalidLocal)?;
    // Keep only the two independent keys across interactive enrollment.
    // Reopen metadata and verify the local chapter CRC and scalar boundary
    // on both sides of the wait, without retaining decoder windows.
    let identify = || -> Result<_, Error> {
        let book = Publication::with_limits(xpointer::bounded(source, cancelled), limits)
            .map_err(|_| Error::InvalidLocal)?;
        location::excerpt(&book, position, 1).ok_or(Error::InvalidLocal)?;
        let id = book.book_id();
        drop(book);
        Ok((Document::fingerprint_at(source, cancelled)?, id))
    };
    let (document, book) = identify()?;
    let progress = client.get(&document)?.map(|r| r.progress);
    drop(client);
    if identify()? != (document, book) {
        return Err(Error::WrongDocument);
    }
    let pointer = match progress {
        None => return Ok(Comparison::Missing),
        Some(None) => return Ok(Comparison::Unmapped),
        Some(Some(pointer)) => pointer,
    };
    let Some(remote) = xpointer::resolve_at(source, &pointer, limits, cancelled)
        .map_err(|_| Error::InvalidLocal)?
    else {
        return Ok(Comparison::Unmapped);
    };
    Ok(Comparison::exact(position, remote))
}
