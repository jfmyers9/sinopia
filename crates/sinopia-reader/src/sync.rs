//! Sync decisions independent of transport, storage and clocks.
//!
//! Hosts validate file identity, resolve unique anchors and retain complete
//! local and remote snapshots. They can discard the review or pending action
//! at any time. Neither step writes anything or retains a copy of a record.

pub mod manual;

use sinopia_core::ReadingPosition;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evidence {
    Synthetic,
    ClientVerified,
    /// Mapped directly against this EPUB. No manual client attestation.
    EpubDerived,
    /// Local preview only, never a source for an upload.
    Approximate,
}

/// An existing but ambiguous or percentage-only record is never an empty slot.
pub enum Remote {
    Empty,
    Unmapped,
    Mapped {
        position: ReadingPosition,
        modified: Option<u64>,
        evidence: Evidence,
    },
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    KeepLocal,
    UseRemote,
    PushLocal,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Blocked {
    Changed,
    ReviewOnly,
}

/// A previous successful comparison for this exact edition, account and
/// service. The host compares the complete remote revision, including absence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Agreement {
    pub local_unchanged: bool,
    pub remote_unchanged: bool,
    pub remote_was_empty: bool,
}

/// A retry is eligible only on a successful close and a fresh comparison.
/// No result ever authorizes a write in the absence of those checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Automatic {
    Ready,
    Restore(ReadingPosition),
    Retry,
}

/// Decide what an opted-in reader may do after a successful pull. A fresh
/// reader has no saved position. Never infer that from a damaged save.
pub fn automatic_open(
    saved: Option<ReadingPosition>,
    remote: Remote,
    agreement: Option<Agreement>,
) -> Result<Automatic, Blocked> {
    let target = match remote {
        Remote::Empty => None,
        Remote::Mapped {
            position,
            evidence: Evidence::EpubDerived | Evidence::ClientVerified,
            ..
        } => Some(position),
        _ => return Err(Blocked::ReviewOnly),
    };
    if saved.is_some() && saved == target {
        return Ok(Automatic::Ready);
    }
    if let Some(prior) = agreement {
        if target.is_none() && !prior.remote_was_empty {
            return Err(Blocked::Changed);
        }
        if !prior.local_unchanged {
            return if saved.is_some() && prior.remote_unchanged {
                Ok(Automatic::Retry)
            } else {
                Err(Blocked::Changed)
            };
        }
        // A local save beside an empty remote was never an agreement on
        // a passage. A new save on another device still needs review.
        if prior.remote_was_empty && saved.is_some() && target.is_some() {
            return Err(Blocked::Changed);
        }
    } else if saved.is_some() && target.is_some() {
        return Err(Blocked::Changed);
    }
    Ok(target.map_or(Automatic::Ready, Automatic::Restore))
}

pub struct Review<'a> {
    pub position: ReadingPosition,
    pub modified: u64,
    pub remote: Remote,
    /// A unique, host-approved outbound location. Supply None for an
    /// ambiguous local anchor. Synthetic locations are for fixtures only.
    pub outgoing: Option<&'a str>,
}

/// The host must re-read the remote record before obtaining the action.
#[must_use]
pub struct Pending<'a>(Action<'a>);

#[derive(Debug, PartialEq, Eq)]
#[must_use]
pub enum Action<'a> {
    Push(&'a str),
    Restore {
        target: ReadingPosition,
        undo: ReadingPosition,
    },
}

impl<'a> Review<'a> {
    /// Timestamps describe a difference. They never choose a winner.
    pub fn relation(&self) -> Relation {
        match self.remote {
            Remote::Empty => Relation::Empty,
            Remote::Unmapped => Relation::Unmapped,
            Remote::Mapped { position, .. } if position == self.position => Relation::Same,
            Remote::Mapped { modified, .. } => match modified {
                Some(t) if t < self.modified => Relation::RemoteOlder,
                Some(t) if t > self.modified => Relation::RemoteNewer,
                _ => Relation::Conflict,
            },
        }
    }

    /// Compare the complete host snapshots, including identity and revision.
    /// Ok(None) ends the review without further I/O. Only an explicit push
    /// can produce an outbound action, even when the remote record is empty.
    pub fn decide<L: PartialEq + ?Sized>(
        self,
        decision: Decision,
        reviewed: &L,
        current: &L,
    ) -> Result<Option<Pending<'a>>, Blocked> {
        if decision == Decision::KeepLocal {
            return Ok(None);
        }
        if reviewed != current {
            return Err(Blocked::Changed);
        }
        match self.relation() {
            Relation::Same => return Ok(None),
            Relation::Unmapped => return Err(Blocked::ReviewOnly),
            _ => (),
        }
        let action = match (decision, self.remote) {
            // Estimating a local passage gives us no authority to replace
            // the server's original, unresolved location.
            (
                Decision::PushLocal,
                Remote::Mapped {
                    evidence: Evidence::Approximate,
                    ..
                },
            ) => return Err(Blocked::ReviewOnly),
            (Decision::PushLocal, _) => {
                let pointer = self
                    .outgoing
                    .filter(|s| !s.is_empty())
                    .ok_or(Blocked::ReviewOnly)?;
                Action::Push(pointer)
            }
            (
                Decision::UseRemote,
                Remote::Mapped {
                    position,
                    evidence:
                        Evidence::ClientVerified | Evidence::EpubDerived | Evidence::Approximate,
                    ..
                },
            ) => Action::Restore {
                target: position,
                undo: self.position,
            },
            _ => return Err(Blocked::ReviewOnly),
        };
        Ok(Some(Pending(action)))
    }
}

impl<'a> Pending<'a> {
    /// Compare the full previous and freshly fetched records, including
    /// absence. A failed fetch must discard this pending decision.
    pub fn confirm<R: PartialEq + ?Sized>(
        self,
        reviewed: &R,
        current: &R,
    ) -> Result<Action<'a>, Blocked> {
        if reviewed != current {
            return Err(Blocked::Changed);
        }
        Ok(self.0)
    }
}

/// A canonical, lower-case Tailscale HTTPS machine name without port or scheme.
pub fn tailnet_host(name: &str) -> bool {
    name.strip_suffix(".ts.net")
        .and_then(|prefix| prefix.split_once('.'))
        .is_some_and(|(machine, tailnet)| dns_label(machine) && dns_label(tailnet))
}

fn dns_label(label: &str) -> bool {
    (1..=63).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && !label.starts_with("xn--")
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_canonical_tailnet_hosts_are_accepted() {
        assert!(tailnet_host("shelf-1.reader.ts.net"));
        for host in [
            "Shelf.reader.ts.net",
            "shelf.Reader.ts.net",
            "XN--ab.reader.ts.net",
            "xn--ab.reader.ts.net",
        ] {
            assert!(!tailnet_host(host));
        }
    }

    const LOCAL: ReadingPosition = ReadingPosition {
        chapter: Some(1),
        byte_offset: 439,
    };
    const OTHER: ReadingPosition = ReadingPosition {
        chapter: Some(0),
        byte_offset: 54,
    };

    fn review(remote: Remote) -> Review<'static> {
        Review {
            position: LOCAL,
            modified: 100,
            remote,
            outgoing: Some("local"),
        }
    }

    fn mapped(modified: Option<u64>, evidence: Evidence) -> Remote {
        Remote::Mapped {
            position: OTHER,
            modified,
            evidence,
        }
    }

    #[test]
    fn automatic_open_requires_one_unchanged_side_and_exact_evidence() {
        use Automatic::*;
        let remote = || mapped(Some(200), Evidence::EpubDerived);
        let mut prior = Agreement {
            local_unchanged: true,
            remote_unchanged: false,
            remote_was_empty: false,
        };
        assert_eq!(automatic_open(None, remote(), None), Ok(Restore(OTHER)));
        assert_eq!(automatic_open(Some(OTHER), remote(), None), Ok(Ready));
        assert_eq!(
            automatic_open(Some(LOCAL), remote(), None),
            Err(Blocked::Changed)
        );
        assert_eq!(
            automatic_open(Some(LOCAL), remote(), Some(prior)),
            Ok(Restore(OTHER))
        );
        assert_eq!(
            automatic_open(Some(LOCAL), Remote::Empty, Some(prior)),
            Err(Blocked::Changed)
        );
        prior.local_unchanged = false;
        assert_eq!(
            automatic_open(Some(LOCAL), remote(), Some(prior)),
            Err(Blocked::Changed)
        );
        prior.remote_unchanged = true;
        assert_eq!(
            automatic_open(Some(LOCAL), remote(), Some(prior)),
            Ok(Retry)
        );
        assert_eq!(
            automatic_open(None, remote(), Some(prior)),
            Err(Blocked::Changed)
        );
        for evidence in [Evidence::Approximate, Evidence::Synthetic] {
            assert_eq!(
                automatic_open(None, mapped(Some(300), evidence), None),
                Err(Blocked::ReviewOnly)
            );
        }
        prior.remote_was_empty = true;
        assert_eq!(
            automatic_open(Some(LOCAL), Remote::Empty, Some(prior)),
            Ok(Retry)
        );
        prior.local_unchanged = true;
        prior.remote_unchanged = false;
        assert_eq!(
            automatic_open(Some(LOCAL), remote(), Some(prior)),
            Err(Blocked::Changed)
        );
        assert_eq!(
            automatic_open(None, remote(), Some(prior)),
            Ok(Restore(OTHER))
        );
    }

    #[test]
    fn fixed_size_review_borrows_the_hosts_outbound_location() {
        // Handle sizes only. Excludes host snapshots, string storage and stack frames.
        assert!(size_of::<Review<'_>>() <= 96);
        assert!(size_of::<Pending<'_>>() <= 40);
        static LOCATION: [u8; 4096] = [b'x'; 4096];
        let pointer = core::str::from_utf8(&LOCATION).unwrap();
        let item = Review {
            outgoing: Some(pointer),
            ..review(mapped(Some(101), Evidence::ClientVerified))
        };
        let pending = item
            .decide(Decision::PushLocal, &LOCAL, &LOCAL)
            .unwrap()
            .unwrap();
        let Action::Push(sent) = pending.confirm(&OTHER, &OTHER).unwrap() else {
            panic!("expected explicit push");
        };
        assert!(core::ptr::eq(sent, pointer));
    }

    #[test]
    fn approximate_location_only_supports_an_explicit_local_restore() {
        let item = || review(mapped(Some(101), Evidence::Approximate));
        assert_eq!(
            item().decide(Decision::PushLocal, &LOCAL, &LOCAL).err(),
            Some(Blocked::ReviewOnly)
        );
        let pending = || {
            item()
                .decide(Decision::UseRemote, &LOCAL, &LOCAL)
                .unwrap()
                .unwrap()
        };
        assert_eq!(pending().confirm(&OTHER, &LOCAL), Err(Blocked::Changed));
        assert_eq!(
            pending().confirm(&OTHER, &OTHER),
            Ok(Action::Restore {
                target: OTHER,
                undo: LOCAL
            })
        );
    }

    #[test]
    fn age_only_classifies_and_never_grants_trust() {
        for (time, expected) in [
            (Some(99), Relation::RemoteOlder),
            (Some(101), Relation::RemoteNewer),
            (Some(100), Relation::Conflict),
            (None, Relation::Conflict),
        ] {
            let item = review(mapped(time, Evidence::Synthetic));
            assert_eq!(item.relation(), expected);
            assert_eq!(
                item.decide(Decision::UseRemote, &LOCAL, &LOCAL).err(),
                Some(Blocked::ReviewOnly)
            );
            let keep = review(mapped(time, Evidence::ClientVerified));
            assert!(
                keep.decide(Decision::KeepLocal, &LOCAL, &OTHER)
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[test]
    fn unchanged_absent_and_unmapped_are_distinct() {
        for decision in [Decision::UseRemote, Decision::PushLocal] {
            let same = review(Remote::Mapped {
                position: LOCAL,
                modified: Some(200),
                evidence: Evidence::Synthetic,
            });
            assert_eq!(same.relation(), Relation::Same);
            assert!(same.decide(decision, &LOCAL, &LOCAL).unwrap().is_none());
            let unknown = review(Remote::Unmapped);
            assert_eq!(unknown.relation(), Relation::Unmapped);
            assert_eq!(
                unknown.decide(decision, &LOCAL, &LOCAL).err(),
                Some(Blocked::ReviewOnly)
            );
        }
        let empty = review(Remote::Empty);
        assert_eq!(empty.relation(), Relation::Empty);
        assert_eq!(
            empty.decide(Decision::UseRemote, &LOCAL, &LOCAL).err(),
            Some(Blocked::ReviewOnly)
        );
        for outgoing in [None, Some("")] {
            let missing = Review {
                outgoing,
                ..review(Remote::Empty)
            };
            assert_eq!(
                missing.decide(Decision::PushLocal, &LOCAL, &LOCAL).err(),
                Some(Blocked::ReviewOnly)
            );
        }
    }

    #[test]
    fn explicit_push_requires_still_empty_or_unchanged_record() {
        for now in [None, Some(OTHER)] {
            let pending = review(Remote::Empty)
                .decide(Decision::PushLocal, &LOCAL, &LOCAL)
                .unwrap()
                .unwrap();
            let expected = if now.is_none() {
                Ok(Action::Push("local"))
            } else {
                Err(Blocked::Changed)
            };
            assert_eq!(pending.confirm(&None, &now), expected);
        }
    }

    #[test]
    fn stale_snapshots_block_either_direction_even_at_the_same_anchor() {
        for decision in [Decision::UseRemote, Decision::PushLocal] {
            let item = || review(mapped(Some(100), Evidence::ClientVerified));
            assert_eq!(
                item().decide(decision, &(LOCAL, 1), &(LOCAL, 2)).err(),
                Some(Blocked::Changed)
            );
            let pending = item().decide(decision, &LOCAL, &LOCAL).unwrap().unwrap();
            assert_eq!(
                pending.confirm(&(OTHER, 1), &(OTHER, 2)),
                Err(Blocked::Changed)
            );
        }
    }

    #[test]
    fn verified_restore_carries_the_original_anchor_for_undo() {
        let item = review(mapped(None, Evidence::ClientVerified));
        let pending = item
            .decide(Decision::UseRemote, &LOCAL, &LOCAL)
            .unwrap()
            .unwrap();
        assert_eq!(
            pending.confirm(&OTHER, &OTHER),
            Ok(Action::Restore {
                target: OTHER,
                undo: LOCAL
            })
        );
    }
}
