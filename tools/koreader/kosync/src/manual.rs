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

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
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
        if client.identity() != self.identity {
            return Err(Error::Changed.into());
        }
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

// Repeat the same bounded derivation on a freshly opened source at confirmation.
// Never send a new fingerprint under an earlier review.
fn inspect(
    client: &mut Client<impl Sender>,
    source: &impl ReadAt,
    anchor: Anchor,
    prior: Option<&Snapshot<'_>>,
    cancelled: &impl Fn() -> bool,
) -> Result<Snapshot<'static>, Error> {
    let limits = EpubLimits {
        collected_chapter_bytes: 0,
        ..EpubLimits::embedded()
    };
    let fail = || epub::stopped(cancelled);
    let document = Document::fingerprint_at(source, cancelled)?;
    if prior.is_some_and(|snapshot| snapshot.local.document != document) {
        return Err(Error::WrongDocument);
    }
    let book = Publication::with_limits(xpointer::bounded(source, cancelled), limits)
        .map_err(|_| fail())?;
    if book.book_id() != anchor.book {
        return Err(Error::WrongDocument);
    }
    let outgoing = epub::outgoing(&book, source, limits, cancelled, anchor.position)?
        .ok_or(Error::ReviewOnly)?;
    let local = Local {
        document,
        position: anchor.position,
        modified: anchor.modified,
        whole_book_fraction: location::fraction(&book, anchor.position).ok_or_else(fail)?,
    };
    let mut get = || {
        check(cancelled)?;
        let result = client.get(&local.document);
        check(cancelled)?;
        result
    };
    let resolve = |remote: &Option<crate::Remote>| {
        remote
            .as_ref()
            .map(|record| {
                epub::exact_incoming(&book, source, limits, cancelled, record)?
                    .map(Cow::Owned)
                    .ok_or(Error::ReviewOnly)
            })
            .transpose()
    };
    let (remote, incoming) = match prior {
        None => {
            let remote = get()?;
            let incoming = resolve(&remote)?;
            (remote, incoming)
        }
        Some(previous) => {
            // Repeat expensive chapter work before the final GET. The caller
            // compares the full remote record before using this mapping.
            let incoming = resolve(&previous.remote)?;
            drop(book);
            (get()?, incoming)
        }
    };
    check(cancelled)?;
    Ok(Snapshot {
        local,
        remote,
        book: Some(anchor.book),
        outgoing: Some(Cow::Owned(outgoing)),
        incoming,
    })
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
        let cancelled = crate::compare::latch(cancelled);
        let snapshot = inspect(self, source, anchor, None, &cancelled)?;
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
            identity: self.client.identity(),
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
                if self.client.service == Service::BookOrbit && self.anchor.modified == 0 =>
            {
                return Err(Error::InvalidLocal.into());
            }
            Confirmation::Publish => (Decision::PushLocal, self.anchor.modified),
            Confirmation::SetBookOrbitNow(t)
                if self.client.service == Service::BookOrbit && t != 0 =>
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
        let fresh = inspect(
            self.client,
            source,
            self.anchor,
            Some(&self.snapshot),
            &cancelled,
        )?;
        let action = pending
            .confirm(&self.snapshot.remote, &fresh.remote)
            .map_err(Error::from)?;
        if fresh.local != self.snapshot.local
            || fresh.outgoing != self.snapshot.outgoing
            || fresh.incoming != self.snapshot.incoming
            || current() != Some(self.anchor)
        {
            return Err(Error::Changed.into());
        }
        check(&cancelled)?;
        match action {
            Action::Restore { target, undo } => Ok(Outcome::RestoreCandidate {
                target,
                previous: undo,
            }),
            Action::Push(pointer) => {
                let mut outgoing = fresh.local;
                outgoing.modified = timestamp;
                publish(self.client, &outgoing, pointer, &cancelled)
                    .map_err(TransferError::Unverified)
            }
        }
    }
}

fn publish(
    client: &mut Client<impl Sender>,
    local: &Local,
    pointer: &str,
    cancelled: &impl Fn() -> bool,
) -> Result<Outcome, Error> {
    let receipt = client.put(local, pointer);
    check(cancelled)?;
    let timestamp = receipt?;
    let record = client.get(&local.document);
    check(cancelled)?;
    let record = record?.ok_or(Error::Changed)?;
    if record.progress.as_deref() != Some(pointer)
        || record.timestamp != Some(timestamp)
        || record.device_id.as_deref() != Some(client.device_id.as_str())
    {
        return Err(Error::Changed);
    }
    Ok(Outcome::Published { timestamp })
}
