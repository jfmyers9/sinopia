//! Explicit, one-shot KOSync reviews for the host compatibility probe.
//! No network implementation, automatic writes, progress store or reader mutation.
mod progress;
pub use progress::{ProgressError, whole_book_fraction};
mod wire;
pub use wire::*;

use sinopia_core::ReadingPosition;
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
    /// Use an independent handle. Reads at most 12 KiB and moves its cursor.
    pub fn fingerprint(mut file: impl Read + Seek) -> io::Result<Self> {
        let mut digest = md5::Context::new();
        let mut block = Vec::with_capacity(1024);
        for offset in std::iter::once(0).chain((0..=10).map(|i| 1024_u64 << (2 * i))) {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evidence {
    Synthetic,
    ClientVerified,
}

/// Supply only paired anchors for the exact file. A synthetic pair can be
/// previewed and sent to the loopback fixture, never accepted into the reader.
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

#[derive(Debug, PartialEq, Eq)]
pub enum Relation {
    Empty,
    Same,
    RemoteOlder,
    RemoteNewer,
    Conflict,
    Unmapped,
}

pub struct Preview<'a, S> {
    client: &'a mut Client<S>,
    local: Local,
    remote: Option<Remote>,
    outgoing: Option<&'a Passage>,
    incoming: Option<&'a Passage>,
}

#[derive(Clone, Copy)]
pub enum Decision {
    KeepLocal,
    UseRemote,
    PushLocal,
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
            local: local.clone(),
            remote,
            incoming,
            outgoing: map.unique(|p| p.position == local.position),
        })
    }
}

impl<S: Sender> Preview<'_, S> {
    pub fn remote(&self) -> Option<&Remote> {
        self.remote.as_ref()
    }
    pub fn incoming(&self) -> Option<&Passage> {
        self.incoming
    }
    pub fn outgoing(&self) -> Option<&Passage> {
        self.outgoing
    }

    pub fn relation(&self) -> Relation {
        let Some(remote) = self.remote() else {
            return Relation::Empty;
        };
        let Some(pair) = self.incoming else {
            return Relation::Unmapped;
        };
        if pair.position == self.local.position {
            return Relation::Same;
        }
        match remote.timestamp {
            Some(t) if t < self.local.modified => Relation::RemoteOlder,
            Some(t) if t > self.local.modified => Relation::RemoteNewer,
            _ => Relation::Conflict,
        }
    }

    /// Consume the review, even on a failed request. Retrying requires another
    /// pull and explicit decision, including when a PUT acknowledgement was lost.
    pub fn decide(self, current: &Local, decision: Decision) -> Result<Outcome, Error> {
        if matches!(decision, Decision::KeepLocal) {
            return Ok(Outcome::Unchanged);
        }
        if *current != self.local {
            return Err(Error::Changed);
        }
        match self.relation() {
            Relation::Same => return Ok(Outcome::Unchanged),
            Relation::Unmapped => return Err(Error::ReviewOnly),
            _ => (),
        }
        let target = if matches!(decision, Decision::UseRemote) {
            self.incoming
                .filter(|p| p.evidence == Evidence::ClientVerified)
        } else {
            self.outgoing
        }
        .ok_or(Error::ReviewOnly)?;
        // Neither protocol promises compare-and-swap. Narrow the race and
        // refuse to act on a stale preview, including a formerly empty record.
        if self.client.get(&current.document)? != self.remote {
            return Err(Error::Changed);
        }
        match decision {
            Decision::UseRemote => Ok(Outcome::Restore {
                target: target.position,
                undo: current.position,
            }),
            Decision::PushLocal => Ok(Outcome::Acknowledged {
                timestamp: self.client.put(current, &target.pointer)?,
            }),
            Decision::KeepLocal => unreachable!(),
        }
    }
}
