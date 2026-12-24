//! A single user-requested BookOrbit lookup. No restore, retry or upload.
use crate::{Client, Document, Error, Sender, Service};
use sinopia_core::{EpubLimits, Publication, ReadAt, ReadingPosition, location, xpointer};
use std::{
    cell::RefCell,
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

// Keep the synchronous file borrow private. The core's bounded adapters
// divide storage requests into sectors before they reach this cursor.
struct FileSource<F>(RefCell<F>);

impl<F: Read + Seek> ReadAt for FileSource<F> {
    type Error = io::Error;

    fn size(&self) -> io::Result<u64> {
        self.0.borrow_mut().seek(SeekFrom::End(0))
    }

    fn read_exact_at(&self, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
        let mut file = self.0.borrow_mut();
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
    let client = Client::loopback(
        sender,
        1,
        Service::BookOrbit,
        username,
        password,
        "Sinopia",
        "local",
    )?;
    let cursor = file.stream_position().map_err(|_| Error::InvalidLocal)?;
    let result = compare(client, &FileSource(RefCell::new(&mut *file)), position);
    file.seek(SeekFrom::Start(cursor))
        .map_err(|_| Error::InvalidLocal)?;
    result
}

fn compare(
    mut client: Client<impl Sender>,
    source: &impl ReadAt,
    position: ReadingPosition,
) -> Result<Comparison, Error> {
    let limits = EpubLimits {
        collected_chapter_bytes: 0,
        ..EpubLimits::embedded()
    };
    let chapter = position.chapter.ok_or(Error::InvalidLocal)?;
    // Check the local UTF-8 boundary and chapter CRC before sending anything.
    // A read-only comparison needs neither an outbound pointer nor a spine scan.
    let book = Publication::with_limits(xpointer::bounded(source, &|| false), limits)
        .map_err(|_| Error::InvalidLocal)?;
    location::excerpt(&book, position, 1).ok_or(Error::InvalidLocal)?;
    drop(book);

    let document = Document::fingerprint_at(source, || false)?;
    let progress = match client.get(&document)? {
        None => return Ok(Comparison::Missing),
        Some(record) => record.progress,
    };
    drop(client);
    let Some(pointer) = progress else {
        return Ok(Comparison::Unmapped);
    };
    let Some(remote) = xpointer::resolve_at(source, &pointer, limits, || false)
        .map_err(|_| Error::InvalidLocal)?
    else {
        return Ok(Comparison::Unmapped);
    };
    let Some(remote_chapter) = remote.chapter else {
        return Ok(Comparison::Unmapped);
    };
    Ok(
        match (remote_chapter, remote.byte_offset).cmp(&(chapter, position.byte_offset)) {
            Ordering::Equal => Comparison::Same,
            Ordering::Greater => Comparison::Ahead,
            Ordering::Less => Comparison::Behind,
        },
    )
}
