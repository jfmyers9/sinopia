//! Explicit exact-only transfers. Drop a review to keep the local passage.
//! No progress store, retry queue, automatic timestamp or transport setup.
use crate::{
    Action, Client, Comparison, Decision, Document, Error, Local, Passage, Relation, Sender,
    Service, Snapshot, TransportError, epub, wire::Identity,
};
use sinopia_core::{BookId, EpubLimits, Publication, ReadAt, ReadingPosition, location, xpointer};
use std::borrow::Cow;

/// Acknowledged reader state. Zero means the reading event time is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub book: BookId,
    pub position: ReadingPosition,
    pub modified: u64,
}

/// Supply only after a separate affirmative user action for this review.
pub enum Confirmation {
    Restore,
    Publish,
    /// A distinct "set BookOrbit here now" action with trusted Unix seconds.
    SetBookOrbitNow(u64),
}

impl Confirmation {
    /// The device supplies the wall clock only for an explicit set-now action.
    pub fn bookorbit_now(now: std::time::SystemTime) -> Option<Self> {
        now.duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|duration| duration.as_secs())
            .filter(|time| (1_704_067_200..4_102_444_800).contains(time))
            .map(Self::SetBookOrbitNow)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Exact agreement, including a BookOrbit read-back with normalized metadata.
    /// Does not attribute a write to this client.
    Unchanged,
    /// The caller still has to present the page and acknowledge its save.
    RestoreCandidate {
        target: ReadingPosition,
        previous: ReadingPosition,
    },
    Published {
        timestamp: u64,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum TransferError {
    /// No PUT was attempted.
    Rejected(Error),
    /// PUT was attempted. Never assume it failed or replay it automatically.
    Unverified(Error),
}

/// Reasons an initial exact review could not be offered. An empty server
/// record is a successful review with no remote passage.
#[derive(Debug, PartialEq, Eq)]
pub enum ReviewError {
    /// The displayed position failed its local XPointer round trip.
    LocalUnmapped,
    /// A record exists but its progress pointer is absent, null or blank.
    MissingPointer,
    /// A nonblank pointer could not identify one supported text position.
    RemoteUnmapped,
    /// Preserve protocol, storage, cancellation and identity failures.
    Other(Error),
}

impl From<Error> for TransferError {
    fn from(error: Error) -> Self {
        Self::Rejected(error)
    }
}

#[must_use = "drop to keep the local passage or explicitly confirm one transfer"]
pub struct Review<'a, S> {
    client: &'a mut Client<S>,
    anchor: Anchor,
    snapshot: Snapshot<'static>,
}

/// An owned, single-use review. Retains neither transport nor EPUB handle.
/// Drop it on cancel, account edits, book switch or destination changes.
#[must_use = "drop to keep the local passage or explicitly confirm one transfer"]
pub struct Pending {
    identity: Identity,
    anchor: Anchor,
    snapshot: Snapshot<'static>,
}

impl Pending {
    /// The immutable local position that produced the reviewed excerpt.
    pub fn reader_position(&self) -> ReadingPosition {
        self.anchor.position
    }

    /// Only a pointer resolved against the reviewed EPUB has a position.
    /// Display metadata cannot authorize a transfer.
    pub fn server_position(&self) -> Option<ReadingPosition> {
        self.snapshot.incoming.as_deref().map(|p| p.position)
    }

    /// Reader and server excerpts from the exact EPUB used for this review.
    /// A missing server save has no excerpt. Borrow only the display text,
    /// keeping the pointer, account and single-use decision private.
    pub fn passages(&self) -> (&str, Option<&str>) {
        let reader = self
            .snapshot
            .outgoing
            .as_deref()
            .expect("exact local passage");
        let server = self.snapshot.incoming.as_deref();
        (&reader.text, server.map(|p| p.text.as_str()))
    }

    /// Remote passage relative to the acknowledged page, in spine order.
    pub fn comparison(&self) -> Comparison {
        match self.snapshot.incoming.as_deref() {
            Some(remote) => Comparison::exact(self.anchor.position, remote.position),
            None if self.snapshot.remote.is_none() => Comparison::Missing,
            None => Comparison::Unmapped,
        }
    }

    /// Reconnect with the same immutable settings. The sender must pin
    /// the same actual origin because the client sees only a loopback URL.
    /// Consumes the review even on cancellation or uncertain delivery.
    pub fn confirm(
        self,
        client: &mut Client<impl Sender>,
        confirmation: Confirmation,
        source: &impl ReadAt,
        current: impl Fn() -> Option<Anchor>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Outcome, TransferError> {
        if client.identity != self.identity {
            return Err(Error::Changed.into());
        }
        drop(self.identity);
        Review {
            client,
            anchor: self.anchor,
            snapshot: self.snapshot,
        }
        .confirm(confirmation, source, current, cancelled)
    }
}

fn check(cancelled: &impl Fn() -> bool) -> Result<(), Error> {
    if cancelled() {
        Err(Error::Transport(TransportError::Cancelled))
    } else {
        Ok(())
    }
}

fn limits() -> EpubLimits {
    EpubLimits {
        collected_chapter_bytes: 0,
        ..EpubLimits::embedded()
    }
}

// Repeat the same bounded derivation on a freshly opened source at confirmation.
// Never send a new fingerprint under an earlier review.
fn inspect<'a>(
    source: &'a impl ReadAt,
    anchor: Anchor,
    prior: Option<&Document>,
    cancelled: &'a impl Fn() -> bool,
) -> Result<(Publication<'a>, Local, Passage), Error> {
    let limits = limits();
    let fail = || epub::stopped(cancelled);
    let document = Document::fingerprint_at(source, cancelled)?;
    if prior.is_some_and(|previous| previous != &document) {
        return Err(Error::WrongDocument);
    }
    let book = Publication::with_limits(xpointer::bounded(source, cancelled), limits)
        .map_err(|_| fail())?;
    if book.book_id() != anchor.book {
        return Err(Error::WrongDocument);
    }
    let mut outgoing = epub::outgoing(&book, source, limits, cancelled, anchor.position)?
        .ok_or(Error::ReviewOnly)?;
    // The encoder reserves a full 1 KiB path even for a short pointer.
    outgoing.pointer.shrink_to_fit();
    let local = Local {
        document,
        position: anchor.position,
        modified: anchor.modified,
        whole_book_fraction: location::fraction(&book, anchor.position).ok_or_else(fail)?,
    };
    Ok((book, local, outgoing))
}

fn get(
    client: &mut Client<impl Sender>,
    document: &Document,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<crate::Remote>, Error> {
    check(cancelled)?;
    let result = client.get(document);
    check(cancelled)?;
    result
}

fn resolve(
    book: &Publication<'_>,
    source: &impl ReadAt,
    remote: Option<&crate::Remote>,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<Passage>, Error> {
    remote
        .map(|record| {
            epub::exact_incoming(book, source, limits(), cancelled, record)?
                .ok_or(Error::ReviewOnly)
        })
        .transpose()
}

impl<S: Sender> Client<S> {
    /// One GET for an explicit review. Keep storage immutable during each
    /// call and share a sticky cancellation flag with the supplied sender.
    pub fn manual_at(
        &mut self,
        source: &impl ReadAt,
        anchor: Anchor,
        cancelled: impl Fn() -> bool,
    ) -> Result<Review<'_, S>, Error> {
        self.manual_at_detailed(source, anchor, cancelled)
            .map_err(|failure| match failure {
                ReviewError::Other(error) => error,
                _ => Error::ReviewOnly,
            })
    }

    /// Like [Self::manual_at], distinguishing failures without returning
    /// server text or granting a transfer on an inexact mapping.
    pub fn manual_at_detailed(
        &mut self,
        source: &impl ReadAt,
        anchor: Anchor,
        cancelled: impl Fn() -> bool,
    ) -> Result<Review<'_, S>, ReviewError> {
        self.manual_at_with_history(source, anchor, cancelled, |_, _| {})
    }

    /// A manual BookOrbit check can send this book's dated intervals after
    /// a validated GET, even if the remote passage cannot be mapped. The
    /// history receipt and the position decision are independent.
    pub fn manual_at_with_history(
        &mut self,
        source: &impl ReadAt,
        anchor: Anchor,
        cancelled: impl Fn() -> bool,
        history: impl FnOnce(&mut Self, &Document),
    ) -> Result<Review<'_, S>, ReviewError> {
        let cancelled = crate::compare::latch(cancelled);
        let (book, local, outgoing) =
            inspect(source, anchor, None, &cancelled).map_err(|error| match error {
                Error::ReviewOnly => ReviewError::LocalUnmapped,
                other => ReviewError::Other(other),
            })?;
        let remote = get(self, &local.document, &cancelled).map_err(ReviewError::Other)?;
        if self.identity.service == Service::BookOrbit {
            history(self, &local.document);
            check(&cancelled).map_err(ReviewError::Other)?;
        }
        if remote.as_ref().is_some_and(|record| {
            record
                .progress
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
        }) {
            return Err(ReviewError::MissingPointer);
        }
        let incoming =
            resolve(&book, source, remote.as_ref(), &cancelled).map_err(|error| match error {
                Error::ReviewOnly => ReviewError::RemoteUnmapped,
                other => ReviewError::Other(other),
            })?;
        check(&cancelled).map_err(ReviewError::Other)?;
        let snapshot = Snapshot {
            local,
            remote,
            book: Some(anchor.book),
            outgoing: Some(Cow::Owned(outgoing)),
            incoming: incoming.map(Cow::Owned),
        };
        Ok(Review {
            client: self,
            anchor,
            snapshot,
        })
    }
}

impl<S: Sender> Review<'_, S> {
    /// Release the client while the reader decides. No further I/O occurs.
    pub fn detach(self) -> Pending {
        Pending {
            identity: self.client.identity.clone(),
            anchor: self.anchor,
            snapshot: self.snapshot,
        }
    }

    pub fn local(&self) -> &Passage {
        self.snapshot
            .outgoing
            .as_deref()
            .expect("exact local passage")
    }
    pub fn remote(&self) -> Option<&Passage> {
        self.snapshot.incoming.as_deref()
    }
    pub fn relation(&self) -> Relation {
        self.snapshot.review().relation()
    }

    /// Consume the user's confirmation. Reopen the same EPUB and supply a
    /// fresh reader checkpoint before and after the confirmation GET. The
    /// caller must serialize local changes through the final handoff.
    pub fn confirm(
        self,
        confirmation: Confirmation,
        source: &impl ReadAt,
        current: impl Fn() -> Option<Anchor>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Outcome, TransferError> {
        let cancelled = crate::compare::latch(cancelled);
        check(&cancelled)?;
        let (decision, timestamp) = match confirmation {
            Confirmation::Restore => (Decision::UseRemote, self.anchor.modified),
            Confirmation::Publish
                if self.client.identity.service == Service::BookOrbit
                    && self.anchor.modified == 0 =>
            {
                return Err(Error::InvalidLocal.into());
            }
            Confirmation::Publish => (Decision::PushLocal, self.anchor.modified),
            Confirmation::SetBookOrbitNow(t)
                if self.client.identity.service == Service::BookOrbit && t != 0 =>
            {
                (Decision::PushLocal, t)
            }
            Confirmation::SetBookOrbitNow(_) => return Err(Error::InvalidLocal.into()),
        };
        let live = current().ok_or(Error::Changed)?;
        let Some(pending) = self
            .snapshot
            .review()
            .decide(decision, &self.anchor, &live)
            .map_err(Error::from)?
        else {
            return Ok(Outcome::Unchanged);
        };
        // Release the publication and each new passage before reconnecting.
        // Compare exact values, including both excerpts and the fraction.
        {
            let (book, local, outgoing) = inspect(
                source,
                self.anchor,
                Some(&self.snapshot.local.document),
                &cancelled,
            )?;
            if local != self.snapshot.local || &outgoing != self.local() {
                return Err(Error::Changed.into());
            }
            drop(outgoing);
            let incoming = resolve(&book, source, self.snapshot.remote.as_ref(), &cancelled)?;
            if incoming.as_ref() != self.remote() {
                return Err(Error::Changed.into());
            }
        }
        let action = pending
            .confirm(
                &self.snapshot.remote,
                &get(self.client, &self.snapshot.local.document, &cancelled)?,
            )
            .map_err(Error::from)?;
        if current() != Some(self.anchor) {
            return Err(Error::Changed.into());
        }
        check(&cancelled)?;
        match action {
            Action::Restore { target, undo } => Ok(Outcome::RestoreCandidate {
                target,
                previous: undo,
            }),
            Action::Push(_) => {
                // Move the exact approved pointer out of its owning passage.
                // Neither snapshot's remote strings need overlap PUT or read-back.
                let pointer = self
                    .snapshot
                    .outgoing
                    .ok_or(Error::ReviewOnly)?
                    .into_owned()
                    .pointer;
                let first = self.snapshot.remote.is_none();
                drop(self.snapshot.remote);
                drop(self.snapshot.incoming);
                let mut outgoing = self.snapshot.local;
                outgoing.modified = timestamp;
                publish(self.client, &outgoing, &pointer, first, &cancelled)
                    .map_err(TransferError::Unverified)
            }
        }
    }
}

fn publish(
    client: &mut Client<impl Sender>,
    local: &Local,
    pointer: &str,
    first: bool,
    cancelled: &impl Fn() -> bool,
) -> Result<Outcome, Error> {
    let receipt = client.put(local, pointer);
    check(cancelled)?;
    let timestamp = receipt?;
    let record = client.get(&local.document);
    check(cancelled)?;
    let record = record?.ok_or(Error::Changed)?;
    if record.progress.as_deref() != Some(pointer) {
        return Err(Error::Changed);
    }
    let own = record.device_id.as_deref() == Some(client.identity.device_id.as_str());
    if own && record.timestamp == Some(timestamp) {
        return Ok(Outcome::Published { timestamp });
    }
    // BookOrbit can insert the shared row just after the device row on
    // first save and serve that same XPointer as "web". It also clamps a
    // fast device clock on storage but echoes the submitted time in the PUT
    // receipt. Report agreement only, never verified authorship. Require
    // the complete pointer, matching fraction and a plausible server time.
    if client.identity.service == Service::BookOrbit
        && timestamp == local.modified
        && record
            .timestamp
            .is_some_and(|t| t != 0 && t.abs_diff(timestamp) <= 120)
        && (record.percentage - local.whole_book_fraction).abs() <= 0.000051
        && ((first
            && record.device.as_deref() == Some("web")
            && record.device_id.as_deref() == Some("bookorbit-web"))
            || (own && record.timestamp < Some(timestamp)))
    {
        return Ok(Outcome::Unchanged);
    }
    Err(Error::Changed)
}
