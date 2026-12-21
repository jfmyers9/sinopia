//! Derive only the two passages needed for a single review.
use crate::{Client, Document, Error, Evidence, Local, Passage, Preview, Remote, Sender, Snapshot};
use sinopia_core::{Publication, ReadingPosition, location, xpointer};
use std::{borrow::Cow, io::Cursor};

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

fn incoming(book: &Publication<'_>, epub: &[u8], record: &Remote) -> Option<Passage> {
    if let Some(pointer) = &record.progress
        && let Some(position) = xpointer::resolve(epub, pointer)
    {
        return passage(book, position, pointer.clone(), Evidence::EpubDerived);
    }
    // The original, unresolved pointer remains in Remote for the second GET.
    // A percentage supplies a local target only, never an outbound pointer.
    let position = location::approximate(book, record.percentage)?;
    passage(book, position, String::new(), Evidence::Approximate)
}

impl<S: Sender> Client<S> {
    /// Review an immutable EPUB without a manual capture map. Share no EPUB
    /// bytes with the transport and keep only the derived passages and IDs.
    pub fn pull_epub<'a>(
        &'a mut self,
        local: &Local,
        epub: &[u8],
    ) -> Result<Preview<'a, S>, Error> {
        let document = Document::fingerprint(Cursor::new(epub)).map_err(|_| Error::InvalidLocal)?;
        if document != local.document {
            return Err(Error::WrongDocument);
        }
        let book = Publication::open(epub).map_err(|_| Error::InvalidLocal)?;
        if location::fraction(&book, local.position) != Some(local.whole_book_fraction) {
            return Err(Error::InvalidLocal);
        }
        let outgoing = xpointer::encode(epub, local.position)
            .filter(|pointer| xpointer::resolve(epub, pointer) == Some(local.position))
            .and_then(|pointer| passage(&book, local.position, pointer, Evidence::EpubDerived));
        let remote = self.get(&document)?;
        let incoming = remote.as_ref().and_then(|r| incoming(&book, epub, r));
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
