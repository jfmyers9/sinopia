//! Keep the comparison and confirmation separate. Only the two worker
//! jobs may hold an extra EPUB handle, never the decision screens.
use super::{
    BACK, Button, DISMISS, Event, NEXT, Outcome, Path, ReadingPosition, Reviewer, Rig, Transfer,
    check_spare, fs,
};
use sinopia_storage::record;

const SELECT: Event = Event::Button(Button::Middle);

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Exit {
    Restore,
    CancelDecision,
    CancelSend,
    Unverified,
    Published,
}

impl Rig<'_> {
    pub(super) fn transfer(
        &mut self,
        exit: Exit,
        book: &Path,
        progress: &Path,
        green: ReadingPosition,
    ) {
        let session = self.reader.app().session();
        let id = session.reader().book_id();
        let local = session.displayed().unwrap();
        let cancelled = self.worker.cancelled;
        assert_eq!(local != green, exit == Exit::Restore);
        let (action, result) = match exit {
            Exit::Restore => (Transfer::Restore, Outcome::Restore(green)),
            Exit::Unverified => (Transfer::Publish, Outcome::Unverified),
            Exit::CancelDecision | Exit::CancelSend | Exit::Published => {
                (Transfer::Publish, Outcome::Published)
            }
        };
        self.worker.plan = Some((id, action, result));
        self.review();
        assert_eq!(self.worker.requested, Some(local));
        assert_eq!(self.worker.upload(), None);
        for _ in 0..2 {
            self.send(Event::Poll, 0);
            check_spare(book, 1);
        }
        self.send(Event::Poll, 1);
        assert_eq!(self.worker.upload(), Some(Transfer::Publish));
        check_spare(book, 2);

        // Resume is selected initially, followed by Restore and Send.
        self.send(NEXT, 1);
        if action == Transfer::Publish {
            self.send(NEXT, 1);
        }
        self.send(SELECT, 1);
        if exit == Exit::CancelDecision {
            // A detached comparison still holds the one-use form. Back
            // must discard it without reopening the book for a send.
            assert!(self.worker.held_form.is_some());
            self.send(BACK, 1);
            assert_eq!(self.worker.cancelled, cancelled + 1);
            assert_eq!(self.worker.polls, 3);
            return;
        }
        self.send(NEXT, 1);
        assert_eq!(self.worker.upload(), Some(Transfer::Publish));
        assert_eq!(self.reader.app().session().displayed(), Some(local));
        assert_eq!(fs::read_to_string(progress).unwrap(), record::encode(local));
        check_spare(book, 2);

        self.send(SELECT, 1);
        assert_eq!(self.worker.upload(), None);
        assert_eq!(self.worker.confirmed, Some(result));
        assert!(self.reader.loading());
        check_spare(book, 1);
        assert_eq!(fs::read_to_string(progress).unwrap(), record::encode(local));
        for _ in 0..2 {
            self.send(Event::Poll, 0);
            check_spare(book, 1);
        }
        if exit == Exit::CancelSend {
            self.send(DISMISS, 1);
            assert_eq!(self.worker.polls, 2);
            assert_eq!(self.worker.cancelled, cancelled + 1);
        } else {
            self.send(Event::Poll, 1);
            assert_eq!(self.worker.polls, 3);
            assert_eq!(self.worker.cancelled, cancelled);
        }
        assert_eq!(self.worker.confirmed, None);
        check_spare(book, 2);
        if action == Transfer::Publish {
            // The notice must not trigger a retry. Resume the local page.
            assert!(!self.reader.loading() && !self.reader.reading());
            self.send(Event::Poll, 0);
            self.send(SELECT, 1);
        }
    }
}
