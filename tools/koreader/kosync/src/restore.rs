//! Explicit, single-writer progress changes for offline EPUB reviews.
use crate::{Action, Decision, Document, Error, Local, Preview, Sender};
use sinopia_core::{BookId, EpubError, ProgressStore, Publication, ReadingPosition};
use std::io::Cursor;

#[derive(Debug, PartialEq, Eq)]
pub enum RestoreError<E> {
    Review(Error),
    Publication(EpubError),
    InvalidAnchor,
    PassageMismatch,
    Store(E),
}

/// A single-use local undo. Only a successful reviewed save issues one.
/// Keep this token in memory while the reader reopens the saved passage.
#[derive(Debug)]
#[must_use]
pub struct Undo {
    book: BookId,
    document: Document,
    restored: ReadingPosition,
    previous: ReadingPosition,
}

// Bind the local key and remote fingerprint to the very same immutable bytes.
// Either key alone can match a different file.
fn matching_book<'a, E>(
    bytes: &'a [u8],
    book: BookId,
    document: &Document,
) -> Result<Publication<'a>, RestoreError<E>> {
    let digest = Document::fingerprint(Cursor::new(bytes))
        .map_err(|_| RestoreError::Review(Error::InvalidLocal))?;
    if &digest != document {
        return Err(RestoreError::Review(Error::WrongDocument));
    }
    let publication = Publication::open(bytes).map_err(RestoreError::Publication)?;
    if publication.book_id() != book {
        return Err(RestoreError::Review(Error::WrongDocument));
    }
    Ok(publication)
}

fn validate<E>(
    publication: &Publication<'_>,
    position: ReadingPosition,
    expected: Option<&str>,
) -> Result<(), RestoreError<E>> {
    let chapter = position.chapter.ok_or(RestoreError::InvalidAnchor)? as usize;
    if chapter >= publication.spine().len() {
        return Err(RestoreError::InvalidAnchor);
    }
    let section = publication
        .open_chapter(chapter)
        .map_err(RestoreError::Publication)?
        .ok_or(RestoreError::InvalidAnchor)?;
    let offset = usize::try_from(position.byte_offset).map_err(|_| RestoreError::InvalidAnchor)?;
    let suffix = section
        .text()
        .get(offset..)
        .filter(|s| !s.is_empty())
        .ok_or(RestoreError::InvalidAnchor)?;
    if expected.is_some_and(|passage| !suffix.starts_with(passage)) {
        return Err(RestoreError::PassageMismatch);
    }
    Ok(())
}

// ProgressStore has no compare-and-swap. The host must serialize writers.
// Require a real prior save, since the trait cannot undo an insertion.
fn replace<P: ProgressStore>(
    store: &mut P,
    book: BookId,
    expected: ReadingPosition,
    replacement: ReadingPosition,
) -> Result<(), RestoreError<P::Error>> {
    if store.load(book).map_err(RestoreError::Store)? != Some(expected) {
        return Err(RestoreError::Review(Error::Changed));
    }
    store.save(book, replacement).map_err(RestoreError::Store)
}

impl<S: Sender> Preview<'_, S> {
    /// Explicitly accept the remote passage. Supply the fresh reader snapshot,
    /// its streaming BookId and the EPUB it opened. A no-op returns None.
    /// The public Outcome alone cannot authorize a write.
    pub fn apply_remote<P: ProgressStore>(
        self,
        current: &Local,
        book: BookId,
        epub: &[u8],
        store: &mut P,
    ) -> Result<Option<Undo>, RestoreError<P::Error>> {
        if self.snapshot.book.is_some_and(|reviewed| reviewed != book) {
            return Err(RestoreError::Review(Error::WrongDocument));
        }
        let (target, previous) = match self
            .snapshot
            .confirm(self.client, current, Decision::UseRemote)
            .map_err(RestoreError::Review)?
        {
            None => return Ok(None),
            Some(Action::Restore { target, undo }) => (target, undo),
            Some(Action::Push(_)) => return Err(RestoreError::Review(Error::ReviewOnly)),
        };
        let pair = self
            .incoming()
            .ok_or(RestoreError::Review(Error::ReviewOnly))?;
        let publication = matching_book(epub, book, &current.document)?;
        validate(&publication, previous, None)?;
        if self.snapshot.book.is_some() {
            // The displayed excerpt may span or normalize whitespace. Compare
            // it using the same bounded helper, not as a raw chapter prefix.
            validate(&publication, target, None)?;
            if sinopia_core::location::excerpt(&publication, target, crate::epub::EXCERPT_CHARS)
                .as_deref()
                != Some(pair.text.as_str())
            {
                return Err(RestoreError::PassageMismatch);
            }
        } else {
            validate(&publication, target, Some(&pair.text))?;
        }
        replace(store, book, previous, target)?;
        Ok(Some(Undo {
            book,
            document: self.snapshot.local.document,
            restored: target,
            previous,
        }))
    }
}

impl Undo {
    /// Undo only while both the live anchor and saved position still match.
    /// Reopening a book must preserve its exact anchor across page reflow.
    pub fn undo<P: ProgressStore>(
        self,
        current: ReadingPosition,
        epub: &[u8],
        store: &mut P,
    ) -> Result<(), RestoreError<P::Error>> {
        if current != self.restored {
            return Err(RestoreError::Review(Error::Changed));
        }
        let publication = matching_book(epub, self.book, &self.document)?;
        validate(&publication, self.restored, None)?;
        validate(&publication, self.previous, None)?;
        replace(store, self.book, self.restored, self.previous)
    }
}
