//! One worker at a time. Only a closed book with a final saved turn
//! can join the queue. A reopened book also gets its own live comparison
//! after the queued work, so a late result cannot change its visible page.
use super::{Handoff, Job, Opening, Status, Work, retry};
use crate::services::{
    config::SessionConfig,
    sync::{
        ProgressDirs,
        automatic::{self, Account, Edit, Edition, Failure, Ledger},
    },
};
use sinopia_core::{BookId, ReadingPosition};
use std::collections::VecDeque;

const MAX_CLOSED: usize = 32;
const MAX_PATH: usize = 8192;

struct Deferred {
    opening: Opening,
    at: ReadingPosition,
    account: Account,
}

#[derive(Default)]
pub(super) struct Queue {
    waiting: VecDeque<Deferred>,
    sending: Option<Edit>,
    pub(super) ledger: Option<Ledger>,
    ids: Vec<BookId>,
    pub(super) edits: Vec<Edit>,
    unavailable: bool,
}

impl Queue {
    pub(super) fn authorized(&self, config: &SessionConfig) -> bool {
        let Some(first) = self.waiting.front() else {
            return true;
        };
        Handoff::account(config).is_some_and(|current| {
            let original = &first.account;
            current.user == original.user
                && current.origin == original.origin
                && current.service == original.service
                && current.device == original.device
                && current.password == original.password
        })
    }

    pub(super) fn cancel(&mut self) {
        self.waiting.clear();
        self.sending = None;
    }

    pub(super) fn reload(&mut self) {
        self.ids.clear();
        self.edits.clear();
        self.unavailable = false;
        if let Some(ledger) = &self.ledger {
            match ledger.read() {
                Ok(entries) if self.ids.try_reserve(entries.len()).is_ok() => {
                    self.ids.extend(entries.iter().map(|e| e.book));
                    self.edits = entries;
                }
                _ => self.unavailable = true,
            }
        }
    }

    pub(super) fn status(&self) -> Option<Status> {
        if self.unavailable {
            Some(Status::Unavailable)
        } else if self.waiting() {
            Some(Status::Queued)
        } else if !self.ids.is_empty() {
            Some(Status::NeedsReview)
        } else {
            None
        }
    }
    pub(super) fn waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    pub(super) fn record(&mut self, edit: Edit) {
        if !self.ids.contains(&edit.book) {
            if self.ids.try_reserve(1).is_err() {
                self.unavailable = true;
                return;
            }
            self.ids.push(edit.book);
        }
        if self
            .ledger
            .as_ref()
            .is_none_or(|ledger| ledger.remember(edit).is_err())
        {
            self.unavailable = true;
        } else {
            self.reload();
        }
    }

    pub(super) fn submitted(&mut self, edit: Edit) {
        self.sending = Some(edit);
    }

    pub(super) fn ack(&mut self, edit: Edit) {
        if let Some(ledger) = &self.ledger {
            if ledger.confirm(edit).is_err() {
                self.unavailable = true;
                return;
            }
            self.reload();
        }
    }

    pub(super) fn complete(&mut self, success: bool) {
        if let Some(edit) = self.sending.take()
            && success
        {
            self.ack(edit);
        }
    }

    pub(super) fn defer(
        &mut self,
        opening: Opening,
        at: ReadingPosition,
        account: Account,
    ) -> Status {
        // A later persisted turn in the same book supersedes the older
        // one. Never preserve an unbounded list of paths or credentials.
        self.waiting
            .retain(|prior| prior.opening.book != opening.book);
        if self.waiting.len() >= MAX_CLOSED
            || self.waiting.try_reserve(1).is_err()
            || opening.path.as_os_str().len() > MAX_PATH
        {
            return Status::NeedsReview;
        }
        self.waiting.push_back(Deferred {
            opening,
            at,
            account,
        });
        Status::Queued
    }

    pub(super) fn next(&mut self) -> Option<Job> {
        let Deferred {
            opening,
            at,
            account,
        } = self.waiting.pop_front()?;
        self.submitted(opening.edit(at));
        Some(Job::start(true, move |cancel, flag| {
            let mut session = retry(cancel, flag, || {
                if Edition::read(&opening.path)? != opening.edition
                    || automatic::opening_save(&opening.dirs, opening.book)? != Some(at)
                {
                    return Err(Failure::Conflict);
                }
                automatic::prepare(
                    &account,
                    &opening.path,
                    &opening.dirs,
                    opening.book,
                    opening.saved,
                    cancel,
                )
            })?;
            cancel.check().map_err(|_| Failure::Conflict)?;
            opening.prepare_close(&mut session, &account, at)?;
            retry(cancel, flag, || session.finish(&account, cancel)).map(|()| Work::Sent)
        }))
    }
}

impl Opening {
    pub(super) fn edit(&self, at: ReadingPosition) -> Edit {
        Edit {
            book: self.book,
            at,
            edition: self.edition,
        }
    }
    pub(super) fn needs_send(&self, at: ReadingPosition) -> bool {
        self.anchor != at || self.previous.is_some()
    }

    pub(super) fn prepare_close(
        &self,
        session: &mut automatic::Session,
        account: &Account,
        at: ReadingPosition,
    ) -> Result<(), Failure> {
        session.check_account(account)?;
        self.verify(session)?;
        if self.anchor != at {
            session.moved(self.anchor, at)?;
        } else {
            // The reader reopened a pending turn but closed before its
            // check ran. Never restore anything from a closed book.
            if self.previous.is_none()
                || session.restore_target().is_some()
                || self.saved != Some(at)
            {
                return Err(Failure::Conflict);
            }
            session.activate()?;
        }
        session.expect_close(at);
        Ok(())
    }

    pub(super) fn verify(&self, session: &mut automatic::Session) -> Result<(), Failure> {
        if self.edition != session.edition() {
            return Err(Failure::Conflict);
        }
        if let Some(edit) = self.previous {
            session.resume_edit(edit)?;
        }
        Ok(())
    }
}

impl Handoff {
    /// Read local hints only. Call after loading preferences, even on a
    /// shelf-only launch. Sending requires an opening or explicit retry.
    pub fn resume(&mut self, config: &SessionConfig, dirs: Option<&ProgressDirs>) {
        let ledger = Self::account(config)
            .zip(dirs)
            .and_then(|(account, dirs)| Ledger::for_account(&dirs.current, &account).ok());
        if self
            .batch
            .as_ref()
            .is_some_and(|batch| !batch.authorized(config))
        {
            self.cancel_retry();
        }
        if ledger != self.queue.ledger {
            if self.queue.ledger.is_some() {
                self.cancel();
            }
            self.queue.ledger = ledger;
        }
        self.queue.reload();
    }

    pub fn pending_books(&self) -> &[BookId] {
        &self.queue.ids
    }

    pub(super) fn prior(&self, book: BookId) -> Result<Option<Edit>, Failure> {
        let Some(ledger) = &self.queue.ledger else {
            return Err(Failure::Unavailable);
        };
        Ok(ledger.read()?.into_iter().find(|edit| edit.book == book))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::WindowView;
    use sinopia_core::{
        Frame, ProgressStore, Publication, View,
        controls::{Change, Command},
    };
    use std::{fs, sync::mpsc, time::Duration};

    struct Reader(ReadingPosition);
    impl WindowView for Reader {
        fn sync_anchor(&self) -> Option<ReadingPosition> {
            Some(self.0)
        }
        fn content(&self) -> &dyn View {
            unreachable!()
        }
        fn command(&mut self, _: Command, _: &Frame) -> Change {
            unreachable!()
        }
    }

    fn config() -> SessionConfig {
        let mut cfg = SessionConfig::default();
        cfg.sync_origin = Some("https://fixture.invalid".into());
        cfg.sync_auth = Some(("reader".into(), "fixture".into()));
        cfg.set_automatic_sync(true).unwrap();
        cfg
    }

    #[test]
    fn a_slow_send_keeps_the_next_books_turn_across_quit_and_account_changes() {
        for quit in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let dirs = ProgressDirs {
                current: tmp.path().join("progress"),
                previous: None,
            };
            let path = tmp.path().join("B.epub");
            let bytes = &include_bytes!("../../tests/fixtures/the-tide-clock.epub")[..];
            fs::write(&path, bytes).unwrap();
            let id = Publication::open(bytes).unwrap().book_id();
            let cfg = config();
            let mut handoff = Handoff::default();
            handoff.resume(&cfg, Some(&dirs));
            let (tx, result) = mpsc::channel();
            handoff.job = Some(Job {
                cancel: Default::default(),
                result,
                sending: true,
                retrying: Default::default(),
            });
            handoff.status = Some(Status::Sending);
            let mut view = Reader(ReadingPosition {
                chapter: Some(0),
                byte_offset: 0,
            });
            handoff.open(&cfg, Some(&dirs), &path, id, &view);
            assert!(handoff.opening.is_some());
            view.0.byte_offset = 54;
            dirs.open_store().save(id, view.0).unwrap();
            handoff.close(&cfg, &view);
            assert_eq!(handoff.pending_books(), &[id]);
            assert_eq!(handoff.status(None), Some(Status::Queued));
            assert!(handoff.drain(Duration::ZERO));
            if quit {
                // A second quit aborts all workers. B's edit survives.
                handoff.cancel();
            } else {
                // Switching to C while A is sending cannot replace B's
                // intent. A file replacement before B runs prevents any HTTP.
                handoff.open(
                    &cfg,
                    Some(&dirs),
                    &tmp.path().join("C.txt"),
                    BookId::for_text("C"),
                    &view,
                );
                fs::write(&path, "changed").unwrap();
                tx.send(Ok(Work::Sent)).ok().unwrap();
                assert!(handoff.poll(&cfg, None));
                assert!(handoff.sending());
                assert_ne!(handoff.status(None), Some(Status::Sent));
                assert!(!handoff.drain(Duration::from_secs(5)));
                assert_eq!(handoff.status(None), Some(Status::Review));
            }
            drop(handoff);
            let mut restored = Handoff::default();
            restored.resume(&cfg, Some(&dirs));
            assert_eq!(restored.pending_books(), [id]);
            assert_eq!(restored.status(None), Some(Status::NeedsReview));
            assert!(!restored.pending());
            let mut alternate = config();
            alternate.sync_auth = Some(("someone else".into(), "fixture".into()));
            restored.resume(&alternate, Some(&dirs));
            assert!(restored.pending_books().is_empty());
            assert_eq!(restored.status(None), None);
            assert_eq!(dirs.open_store().load(id).unwrap(), Some(view.0));
        }
    }
}
