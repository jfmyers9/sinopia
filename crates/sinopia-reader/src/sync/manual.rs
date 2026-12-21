//! Manual review between a completed pull and the protocol's fresh comparison.
//! Hosts present the choices and solicit an explicit response. Never reuse a
//! response for another review, or infer approval from the newest timestamp.
use super::{Blocked, Evidence, Relation};

/// The host supplies the upload mode it can actually support. A new event
/// requires a separate interactive action, never a fabricated reading time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upload {
    NoDevice,
    KoSync,
    BookOrbit,
    SetBookOrbitNow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Empty,
    Unmapped,
    Same,
    Approximate,
    UnknownOrder,
    EqualTimes,
    RemoteOlder,
    RemoteNewer,
}

/// The exact wording and input bindings belong to each host. In particular,
/// an exact restore command cannot also accept an estimated destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    KeepLocal,
    UseRemote,
    JumpNear,
    PushLocal,
    SetNow,
}

/// These requests still require protocol confirmation against a fresh GET.
#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    Restore,
    Push,
    PublishNow,
}

/// A single-use menu. No snapshots, credentials, text or clock handles.
#[must_use]
pub struct Review {
    choices: [Choice; 3],
    len: u8,
    status: Status,
    missing_settings: bool,
}

impl Review {
    /// Supply only unique matches from the same immutable preview.
    pub fn new(
        relation: Relation,
        incoming: Option<Evidence>,
        outgoing: Option<Evidence>,
        local_time: u64,
        remote_time: Option<u64>,
        upload: Upload,
    ) -> Self {
        let status = match relation {
            Relation::Empty if incoming.is_none() => Status::Empty,
            Relation::Unmapped | Relation::Empty => Status::Unmapped,
            _ if matches!(incoming, None | Some(Evidence::Synthetic)) => Status::Unmapped,
            _ if incoming == Some(Evidence::Approximate) => Status::Approximate,
            Relation::Same => Status::Same,
            _ if local_time == 0 || remote_time.unwrap_or_default() == 0 => Status::UnknownOrder,
            Relation::Conflict => Status::EqualTimes,
            Relation::RemoteOlder => Status::RemoteOlder,
            Relation::RemoteNewer => Status::RemoteNewer,
        };
        let mut review = Self {
            choices: [Choice::KeepLocal; 3],
            len: 1,
            status,
            missing_settings: false,
        };
        if relation == Relation::Same || status == Status::Unmapped {
            return review;
        }
        if status == Status::Approximate {
            review.offer(Choice::JumpNear);
            return review;
        }
        if status != Status::Empty {
            review.offer(Choice::UseRemote);
        }
        if matches!(
            outgoing,
            Some(Evidence::ClientVerified | Evidence::EpubDerived)
        ) {
            match upload {
                Upload::NoDevice => review.missing_settings = true,
                Upload::BookOrbit if local_time == 0 => review.missing_settings = true,
                Upload::SetBookOrbitNow => review.offer(Choice::SetNow),
                Upload::KoSync | Upload::BookOrbit => review.offer(Choice::PushLocal),
            }
        }
        review
    }

    fn offer(&mut self, choice: Choice) {
        self.choices[self.len as usize] = choice;
        self.len += 1;
    }

    pub fn status(&self) -> Status {
        self.status
    }

    /// Always begins with Keep. At most one restore and one upload follow.
    pub fn choices(&self) -> &[Choice] {
        &self.choices[..self.len as usize]
    }

    pub fn missing_settings(&self) -> bool {
        self.missing_settings
    }

    /// Recheck the complete local snapshot only for a confirmed, available
    /// change. Cancellation before or during that check ends the review.
    /// The host must continue to check cancellation at the write boundary.
    pub fn confirm(
        self,
        choice: Choice,
        cancelled: impl Fn() -> bool,
        unchanged: impl FnOnce() -> bool,
    ) -> Result<Option<Request>, Blocked> {
        if choice == Choice::KeepLocal || cancelled() {
            return Ok(None);
        }
        if !self.choices().contains(&choice) {
            return Err(Blocked::ReviewOnly);
        }
        let fresh = unchanged();
        if cancelled() {
            return Ok(None);
        }
        if !fresh {
            return Err(Blocked::Changed);
        }
        Ok(match choice {
            Choice::KeepLocal => None,
            Choice::UseRemote | Choice::JumpNear => Some(Request::Restore),
            Choice::PushLocal => Some(Request::Push),
            Choice::SetNow => Some(Request::PublishNow),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Choice::*;
    use core::cell::Cell;

    fn review(incoming: Evidence, upload: Upload) -> Review {
        Review::new(
            Relation::RemoteNewer,
            Some(incoming),
            Some(Evidence::EpubDerived),
            100,
            Some(110),
            upload,
        )
    }

    #[test]
    fn only_the_presented_operation_can_be_confirmed() {
        assert!(size_of::<Review>() <= 8);
        for (evidence, upload, expected) in [
            (Evidence::Synthetic, Upload::KoSync, &[KeepLocal][..]),
            (
                Evidence::Approximate,
                Upload::SetBookOrbitNow,
                &[KeepLocal, JumpNear],
            ),
            (
                Evidence::ClientVerified,
                Upload::NoDevice,
                &[KeepLocal, UseRemote],
            ),
            (
                Evidence::EpubDerived,
                Upload::BookOrbit,
                &[KeepLocal, UseRemote, PushLocal],
            ),
            (
                Evidence::EpubDerived,
                Upload::SetBookOrbitNow,
                &[KeepLocal, UseRemote, SetNow],
            ),
        ] {
            assert_eq!(review(evidence, upload).choices(), expected);
            for choice in [KeepLocal, UseRemote, JumpNear, PushLocal, SetNow] {
                let result = review(evidence, upload).confirm(choice, || false, || true);
                if !expected.contains(&choice) {
                    assert_eq!(result, Err(Blocked::ReviewOnly));
                } else {
                    let request = match choice {
                        KeepLocal => None,
                        UseRemote | JumpNear => Some(Request::Restore),
                        PushLocal => Some(Request::Push),
                        SetNow => Some(Request::PublishNow),
                    };
                    assert_eq!(result, Ok(request));
                }
            }
        }
    }

    #[test]
    fn no_implicit_write_on_cancel_keep_or_stale_check() {
        let fresh = || review(Evidence::ClientVerified, Upload::BookOrbit);
        assert_eq!(fresh().confirm(KeepLocal, || false, || panic!()), Ok(None));
        for change in [UseRemote, PushLocal] {
            assert_eq!(fresh().confirm(change, || true, || panic!()), Ok(None));
            assert_eq!(
                fresh().confirm(change, || false, || false),
                Err(Blocked::Changed)
            );
            let stop = Cell::new(false);
            assert_eq!(
                fresh().confirm(
                    change,
                    || stop.get(),
                    || {
                        stop.set(true);
                        true
                    }
                ),
                Ok(None)
            );
        }
    }

    #[test]
    fn unknown_times_do_not_rank_events_or_supply_bookorbit_time() {
        let untimed = |upload| {
            Review::new(
                Relation::RemoteNewer,
                Some(Evidence::ClientVerified),
                Some(Evidence::ClientVerified),
                0,
                Some(200),
                upload,
            )
        };
        assert_eq!(untimed(Upload::BookOrbit).status(), Status::UnknownOrder);
        assert_eq!(
            untimed(Upload::BookOrbit).choices(),
            &[KeepLocal, UseRemote]
        );
        assert!(untimed(Upload::BookOrbit).missing_settings());
        assert_eq!(
            untimed(Upload::KoSync).choices(),
            &[KeepLocal, UseRemote, PushLocal]
        );
    }

    #[test]
    fn unsafe_outgoing_or_unresolved_remote_cannot_enable_upload() {
        for outgoing in [None, Some(Evidence::Approximate), Some(Evidence::Synthetic)] {
            let review = Review::new(
                Relation::Conflict,
                Some(Evidence::EpubDerived),
                outgoing,
                1,
                Some(1),
                Upload::SetBookOrbitNow,
            );
            assert_eq!(review.choices(), &[KeepLocal, UseRemote]);
        }
        for relation in [Relation::Unmapped, Relation::Same, Relation::Empty] {
            let review = Review::new(
                relation,
                Some(Evidence::EpubDerived),
                Some(Evidence::ClientVerified),
                1,
                Some(1),
                Upload::KoSync,
            );
            assert_eq!(review.choices(), &[KeepLocal]);
        }
        let empty = Review::new(
            Relation::Empty,
            None,
            Some(Evidence::ClientVerified),
            1,
            None,
            Upload::KoSync,
        );
        assert_eq!(empty.choices(), &[KeepLocal, PushLocal]);
    }
}
