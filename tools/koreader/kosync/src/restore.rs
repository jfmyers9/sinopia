//! Explicit, single-writer progress changes for offline EPUB reviews.
use crate::epub::{EXCERPT_CHARS, stopped};
use crate::{Action, Decision, Document, Error, Local, Preview, Sender};
use sinopia_core::{
    BookId, EpubError, EpubLimits, ProgressStore, Publication, ReadAt, ReadingPosition, location,
    xpointer,
};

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
    derived: bool,
}

// Bind the local key and remote fingerprint to the very same immutable bytes.
// Either key alone can match a different file.
fn matching_book<'a, E>(
    source: &'a impl ReadAt,
    limits: EpubLimits,
    cancelled: &'a impl Fn() -> bool,
    book: BookId,
    document: &Document,
) -> Result<Publication<'a>, RestoreError<E>> {
    let digest = Document::fingerprint_at(source, cancelled).map_err(RestoreError::Review)?;
    if &digest != document {
        return Err(RestoreError::Review(Error::WrongDocument));
    }
    let publication = Publication::with_limits(xpointer::bounded(source, cancelled), limits)
        .map_err(RestoreError::Publication)?;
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
    cancelled: &impl Fn() -> bool,
) -> Result<(), RestoreError<P::Error>> {
    if store.load(book).map_err(RestoreError::Store)? != Some(expected) {
        return Err(RestoreError::Review(Error::Changed));
    }
    if cancelled() {
        return Err(RestoreError::Review(stopped(cancelled)));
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
        self.apply_remote_at(current, book, &epub, EpubLimits::default(), || false, store)
    }

    /// Confirm and save against a fresh, immutable storage snapshot. Derived
    /// reviews validate the original fraction and excerpt in decoder windows.
    pub fn apply_remote_at<P: ProgressStore>(
        self,
        current: &Local,
        book: BookId,
        source: &impl ReadAt,
        limits: EpubLimits,
        cancelled: impl Fn() -> bool,
        store: &mut P,
    ) -> Result<Option<Undo>, RestoreError<P::Error>> {
        if cancelled() {
            return Err(RestoreError::Review(stopped(&cancelled)));
        }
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
        let publication = matching_book(source, limits, &cancelled, book, &current.document)?;
        let derived = self.snapshot.book.is_some();
        if derived {
            if location::fraction(&publication, previous) != Some(current.whole_book_fraction) {
                return Err(RestoreError::Review(stopped(&cancelled)));
            }
            if location::excerpt(&publication, target, EXCERPT_CHARS).as_deref()
                != Some(pair.text.as_str())
            {
                return Err(RestoreError::PassageMismatch);
            }
        } else {
            // Manual captures require a raw prefix check, not a normalized excerpt.
            validate(&publication, previous, None)?;
            validate(&publication, target, Some(&pair.text))?;
        }
        replace(store, book, previous, target, &cancelled)?;
        Ok(Some(Undo {
            book,
            document: self.snapshot.local.document,
            restored: target,
            previous,
            derived,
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
        self.undo_at(current, &epub, EpubLimits::default(), || false, store)
    }

    /// Undo on a seekable source with the same identity and freshness gates.
    pub fn undo_at<P: ProgressStore>(
        self,
        current: ReadingPosition,
        source: &impl ReadAt,
        limits: EpubLimits,
        cancelled: impl Fn() -> bool,
        store: &mut P,
    ) -> Result<(), RestoreError<P::Error>> {
        if current != self.restored {
            return Err(RestoreError::Review(Error::Changed));
        }
        let publication = matching_book(source, limits, &cancelled, self.book, &self.document)?;
        if self.derived {
            // Every reviewed destination had non-empty display text. The
            // previous anchor may instead be whitespace or a final newline.
            if location::excerpt(&publication, self.restored, EXCERPT_CHARS).is_none()
                || location::fraction(&publication, self.previous).is_none()
            {
                return Err(RestoreError::Review(stopped(&cancelled)));
            }
        } else {
            validate(&publication, self.restored, None)?;
            validate(&publication, self.previous, None)?;
        }
        replace(store, self.book, self.restored, self.previous, &cancelled)
    }
}
