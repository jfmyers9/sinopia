//! Derive only the two passages needed for a single review.
use crate::{Client, Document, Error, Evidence, Local, Passage, Preview, Remote, Sender, Snapshot};
use sinopia_core::{EpubLimits, Publication, ReadAt, ReadingPosition, location, xpointer};
use std::borrow::Cow;

pub(super) const EXCERPT_CHARS: usize = 120;

fn passage(
    book: &Publication<'_>,
    position: ReadingPosition,
    pointer: String,
    evidence: Evidence,
) -> Option<Passage> {
    let text = location::excerpt(book, position, EXCERPT_CHARS)?;
    if text.trim().is_empty() {
        return None;
    }
    Some(Passage {
        position,
        pointer,
        text,
        evidence,
    })
}

pub(super) fn stopped(cancelled: &impl Fn() -> bool) -> Error {
    if cancelled() {
        Error::Transport(crate::TransportError::Cancelled)
    } else {
        Error::InvalidLocal
    }
}

impl Document {
    /// Same sparse binary identifier as [Self::fingerprint], without a
    /// shared cursor. At most twelve 1 KiB samples in sector-sized reads.
    pub fn fingerprint_at(
        source: &impl ReadAt,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, Error> {
        let file = xpointer::bounded(source, &cancelled);
        let size = file.size().map_err(|_| stopped(&cancelled))?;
        let mut digest = md5::Context::new();
        let mut block = [0u8; 1024];
        for offset in Self::sample_offsets().take_while(|&offset| offset < size) {
            let n = (size - offset).min(block.len() as u64) as usize;
            file.read_exact_at(offset, &mut block[..n])
                .map_err(|_| stopped(&cancelled))?;
            digest.consume(&block[..n]);
        }
        Ok(Self(format!("{:x}", digest.finalize())))
    }
}

pub(super) fn exact_incoming(
    book: &Publication<'_>,
    source: &impl ReadAt,
    limits: EpubLimits,
    cancelled: &impl Fn() -> bool,
    record: &Remote,
) -> Result<Option<Passage>, Error> {
    if let Some(pointer) = &record.progress
        && let Some(position) = xpointer::resolve_at(source, pointer, limits, cancelled)
            .map_err(|_| stopped(cancelled))?
    {
        return passage(book, position, pointer.clone(), Evidence::EpubDerived)
            .map(Some)
            .ok_or_else(|| stopped(cancelled));
    }
    Ok(None)
}

pub(super) fn outgoing(
    book: &Publication<'_>,
    source: &impl ReadAt,
    limits: EpubLimits,
    cancelled: &impl Fn() -> bool,
    position: ReadingPosition,
) -> Result<Option<Passage>, Error> {
    let fail = || stopped(cancelled);
    if let Some(pointer) =
        xpointer::encode_at(source, position, limits, cancelled).map_err(|_| fail())?
        && xpointer::resolve_at(source, &pointer, limits, cancelled).map_err(|_| fail())?
            == Some(position)
    {
        return passage(book, position, pointer, Evidence::EpubDerived)
            .map(Some)
            .ok_or_else(fail);
    }
    Ok(None)
}

fn incoming(
    book: &Publication<'_>,
    source: &impl ReadAt,
    limits: EpubLimits,
    cancelled: &impl Fn() -> bool,
    record: &Remote,
) -> Result<Passage, Error> {
    if let Some(exact) = exact_incoming(book, source, limits, cancelled, record)? {
        return Ok(exact);
    }
    // The original, unresolved pointer remains in Remote for the second GET.
    // A percentage supplies a local target only, never an outbound pointer.
    let position =
        location::approximate(book, record.percentage).ok_or_else(|| stopped(cancelled))?;
    passage(book, position, String::new(), Evidence::Approximate).ok_or_else(|| stopped(cancelled))
}

impl<S: Sender> Client<S> {
    /// Review an immutable EPUB without a manual capture map. Share no EPUB
    /// bytes with the transport and keep only the derived passages and IDs.
    pub fn pull_epub<'a>(
        &'a mut self,
        local: &Local,
        epub: &[u8],
    ) -> Result<Preview<'a, S>, Error> {
        self.pull_epub_at(local, &epub, EpubLimits::default(), || false)
    }

    /// Explicit review on immutable seekable storage. Keep cancellation
    /// asserted until return. No borrowed file handle escapes the review.
    /// The host remains responsible for cancelling any in-flight request.
    pub fn pull_epub_at<'a>(
        &'a mut self,
        local: &Local,
        source: &impl ReadAt,
        limits: EpubLimits,
        cancelled: impl Fn() -> bool,
    ) -> Result<Preview<'a, S>, Error> {
        let fail = || stopped(&cancelled);
        let document = Document::fingerprint_at(source, &cancelled)?;
        if document != local.document {
            return Err(Error::WrongDocument);
        }
        let book = Publication::with_limits(xpointer::bounded(source, &cancelled), limits)
            .map_err(|_| fail())?;
        if location::fraction(&book, local.position) != Some(local.whole_book_fraction) {
            return Err(fail());
        }
        let outgoing = outgoing(&book, source, limits, &cancelled, local.position)?;
        if cancelled() {
            return Err(fail());
        }
        let remote = self.get(&document)?;
        if cancelled() {
            return Err(fail());
        }
        let incoming = remote
            .as_ref()
            .map(|r| incoming(&book, source, limits, &cancelled, r))
            .transpose()?;
        if cancelled() {
            return Err(fail());
        }
        Ok(Preview {
            client: self,
            snapshot: Snapshot {
                local: local.clone(),
                remote,
                book: Some(book.book_id()),
                incoming: incoming.map(Cow::Owned),
                outgoing: outgoing.map(Cow::Owned),
            },
        })
    }
}
