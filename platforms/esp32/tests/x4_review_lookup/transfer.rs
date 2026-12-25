//! Keep the comparison and confirmation separate. Only the two worker
//! jobs may hold an extra EPUB handle, never the decision screens.
use super::{
    Button, Event, NEXT, Outcome, Path, ReadingPosition, Reviewer, Rig, Transfer, check_spare, fs,
};
use sinopia_storage::record;

const SELECT: Event = Event::Button(Button::Middle);

impl Rig<'_> {
    pub(super) fn transfer(
        &mut self,
        action: Transfer,
        book: &Path,
        progress: &Path,
        green: ReadingPosition,
    ) {
        let session = self.reader.app().session();
        let id = session.reader().book_id();
        let local = session.displayed().unwrap();
        let result = match action {
            Transfer::Restore => {
                assert_ne!(local, green);
                Outcome::Restore(green)
            }
            Transfer::Publish => {
                assert_eq!(local, green);
                Outcome::Unverified
            }
            Transfer::SetNow => unreachable!(),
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
        self.send(Event::Poll, 1);
        assert_eq!(self.worker.confirmed, None);
        check_spare(book, 2);
        if result == Outcome::Unverified {
            // The notice must not trigger a retry. Resume the local page.
            assert!(!self.reader.loading() && !self.reader.reading());
            self.send(Event::Poll, 0);
            self.send(SELECT, 1);
        }
        assert_eq!(self.worker.polls, 4);
        assert_eq!(self.worker.cancelled, 0);
    }
}
