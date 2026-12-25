//! Explicit, one-shot KOSync reviews for the host compatibility probe.
//! No network implementation, automatic writes or live reader mutation.
mod compare;
pub use compare::{
    Comparison, FileSource, compare_at, compare_at_cancellable, compare_service_at_cancellable,
};
mod epub;
pub mod manual;
mod progress;
pub use progress::{ProgressError, whole_book_fraction};
mod restore;
pub use restore::{RestoreError, Undo};
mod verified;
pub use verified::{MapError, verified_passages, verified_passages_at};
mod wire;
pub use wire::*;

use sinopia_core::{BookId, ReadingPosition};
use sinopia_reader::sync::{self, Action, Blocked, Review};
pub use sinopia_reader::sync::{Decision, Evidence, Relation};
use std::borrow::Cow;
use std::io::{self, Read, Seek, SeekFrom};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Transport(TransportError),
    Credentials,
    Http(u16),
    InvalidResponse,
    TooLarge,
    Pending,
    InvalidLocal,
    WrongDocument,
    Changed,
    ReviewOnly,
}

/// KOReader binary identifier, separate from the local BookId.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document(String);

impl Document {
    fn sample_offsets() -> impl Iterator<Item = u64> {
        std::iter::once(0).chain((0..=10).map(|i| 1024_u64 << (2 * i)))
    }

    /// Use an independent handle. Reads at most 12 KiB and moves its cursor.
    pub fn fingerprint(mut file: impl Read + Seek) -> io::Result<Self> {
        let mut digest = md5::Context::new();
        let mut block = Vec::with_capacity(1024);
        for offset in Self::sample_offsets() {
            file.seek(SeekFrom::Start(offset))?;
            block.clear();
            file.by_ref().take(1024).read_to_end(&mut block)?;
            digest.consume(&block);
            if block.len() < 1024 {
                break;
            }
        }
        Ok(Self(format!("{:x}", digest.finalize())))
    }

    pub fn digest(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Local {
    pub document: Document,
    pub position: ReadingPosition,
    pub whole_book_fraction: f64,
    /// Time of the reading event in Unix seconds, never the retry time.
    pub modified: u64,
}

/// Supply only paired anchors for the exact file. A synthetic pair can be
/// previewed and sent to the loopback fixture, never accepted into the reader.
#[derive(Clone, PartialEq, Eq)]
pub struct Passage {
    pub position: ReadingPosition,
    pub pointer: String,
    pub text: String,
    pub evidence: Evidence,
}

pub struct Passages {
    pub document: Document,
    pub entries: Vec<Passage>,
}

impl Passages {
    // Require the inverse to be unique too. Never select the first occurrence
    // of repeated text or guess which side of a collapsed boundary was meant.
    fn unique(&self, matches: impl Fn(&Passage) -> bool) -> Option<&Passage> {
        let found = self.entries.iter().find(|p| matches(p))?;
        if found.pointer.trim().is_empty()
            || found.text.trim().is_empty()
            || found.position.chapter.is_none()
            || self
                .entries
                .iter()
                .filter(|p| p.pointer == found.pointer || p.position == found.position)
                .nth(1)
                .is_some()
        {
            return None;
        }
        Some(found)
    }
}

pub struct Preview<'a, S> {
    client: &'a mut Client<S>,
    snapshot: Snapshot<'a>,
}

// Manual captures stay borrowed. Derived passages outlive the EPUB buffer,
// while the pending decision borrows only the snapshot, never the transport.
struct Snapshot<'a> {
    local: Local,
    remote: Option<Remote>,
    book: Option<BookId>,
    outgoing: Option<Cow<'a, Passage>>,
    incoming: Option<Cow<'a, Passage>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Unchanged,
    /// The host still needs to restore successfully before persisting anything.
    Restore {
        target: ReadingPosition,
        undo: ReadingPosition,
    },
    Acknowledged {
        timestamp: u64,
    },
}

impl<S: Sender> Client<S> {
    pub fn pull<'a>(
        &'a mut self,
        local: &Local,
        map: &'a Passages,
    ) -> Result<Preview<'a, S>, Error> {
        if local.document != map.document {
            return Err(Error::WrongDocument);
        }
        if local.position.chapter.is_none() || !(0.0..=1.0).contains(&local.whole_book_fraction) {
            return Err(Error::InvalidLocal);
        }
        let remote = self.get(&local.document)?;
        let incoming = remote
            .as_ref()
            .and_then(|r| r.progress.as_deref())
            .and_then(|xp| map.unique(|p| p.pointer == xp));
        Ok(Preview {
            client: self,
            snapshot: Snapshot {
                local: local.clone(),
                remote,
                book: None,
                incoming: incoming.map(Cow::Borrowed),
                outgoing: map
                    .unique(|p| p.position == local.position)
                    .map(Cow::Borrowed),
            },
        })
    }
}

impl From<Blocked> for Error {
    fn from(reason: Blocked) -> Self {
        match reason {
            Blocked::Changed => Self::Changed,
            Blocked::ReviewOnly => Self::ReviewOnly,
        }
    }
}

impl Snapshot<'_> {
    fn review(&self) -> Review<'_> {
        let remote = match (&self.remote, self.incoming.as_deref()) {
            (None, _) => sync::Remote::Empty,
            (Some(_), None) => sync::Remote::Unmapped,
            (Some(record), Some(pair)) => sync::Remote::Mapped {
                position: pair.position,
                modified: record.timestamp,
                evidence: pair.evidence,
            },
        };
        // The exact local preview is still useful beside an estimated remote
        // location. Never grant a push capability for an approximate review.
        let approximate = self
            .incoming
            .iter()
            .chain(&self.outgoing)
            .any(|pair| pair.evidence == Evidence::Approximate);
        Review {
            position: self.local.position,
            modified: self.local.modified,
            remote,
            outgoing: self
                .outgoing
                .as_deref()
                .filter(|_| !approximate)
                .map(|pair| pair.pointer.as_str()),
        }
    }

    fn confirm(
        &self,
        client: &mut Client<impl Sender>,
        current: &Local,
        decision: Decision,
    ) -> Result<Option<Action<'_>>, Error> {
        let Some(pending) = self.review().decide(decision, &self.local, current)? else {
            return Ok(None);
        };
        // Re-read before either effect. Neither service guarantees compare-and-swap.
        let fresh = client.get(&current.document)?;
        Ok(Some(pending.confirm(&self.remote, &fresh)?))
    }
}

impl<S: Sender> Preview<'_, S> {
    pub fn remote(&self) -> Option<&Remote> {
        self.snapshot.remote.as_ref()
    }
    pub fn incoming(&self) -> Option<&Passage> {
        self.snapshot.incoming.as_deref()
    }
    pub fn outgoing(&self) -> Option<&Passage> {
        self.snapshot.outgoing.as_deref()
    }

    pub fn relation(&self) -> Relation {
        self.snapshot.review().relation()
    }

    /// Consume the review, even on a failed request. Retrying requires another
    /// pull and explicit decision, including when a PUT acknowledgement was lost.
    pub fn decide(self, current: &Local, decision: Decision) -> Result<Outcome, Error> {
        self.finish(current, decision, None)
    }

    /// A new, explicitly confirmed "set server to here now" event. Never use
    /// this to refresh timestamps for a retry or an automatic reading event.
    pub fn publish_now(self, current: &Local, timestamp: u64) -> Result<Outcome, Error> {
        if timestamp == 0 {
            return Err(Error::InvalidLocal);
        }
        if [self.incoming(), self.outgoing()]
            .into_iter()
            .flatten()
            .any(|p| matches!(p.evidence, Evidence::Synthetic | Evidence::Approximate))
        {
            return Err(Error::ReviewOnly);
        }
        self.finish(current, Decision::PushLocal, Some(timestamp))
    }

    fn finish(
        self,
        current: &Local,
        decision: Decision,
        event: Option<u64>,
    ) -> Result<Outcome, Error> {
        let Some(action) = self.snapshot.confirm(self.client, current, decision)? else {
            return Ok(Outcome::Unchanged);
        };
        match action {
            Action::Restore { target, undo } => Ok(Outcome::Restore { target, undo }),
            Action::Push(pointer) => {
                // Compare the original snapshot first, then timestamp only the wire copy.
                let mut outgoing = current.clone();
                if let Some(timestamp) = event {
                    outgoing.modified = timestamp;
                }
                Ok(Outcome::Acknowledged {
                    timestamp: self.client.put(&outgoing, pointer)?,
                })
            }
        }
    }
}
