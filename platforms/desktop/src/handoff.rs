//! One automatic progress session per desktop window. The protocol worker
//! never holds a view. Only the event loop may accept a restore.
mod queue;
mod retry_pending;
use crate::{
    services::{
        ServicesPanel,
        config::SessionConfig,
        sync::{
            ProgressDirs,
            automatic::{self, Account, Edit, Edition, Failure, Ledger, Session},
        },
    },
    window::WindowView,
};
use queue::Queue;
pub(crate) use retry_pending::Pending;
use sinopia::networking::Cancellation;
use sinopia_core::{BookId, ReadingPosition};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Checking,
    Retrying,
    Ready,
    Restored,
    Pending,
    Queued,
    NeedsReview,
    Sending,
    Sent,
    Review,
    Offline,
    SignIn,
    Unavailable,
    Local,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Checking => "Checking progress…",
            Self::Retrying => "Retrying sync…",
            Self::Ready => "Sync ready",
            Self::Restored => "Resumed from KOReader",
            Self::Queued => "Progress queued",
            Self::NeedsReview => "Pending progress · K to review",
            Self::Pending => "Will sync on close",
            Self::Sending => "Sending progress…",
            Self::Sent => "Progress synced",
            Self::Review => "Progress differs · K to review",
            Self::Offline => "Sync offline · reading locally",
            Self::SignIn => "Sync paused · K to sign in",
            Self::Unavailable => "Sync unavailable · K to review",
            Self::Local => "Reading locally · K to review",
        }
    }
}

impl From<Failure> for Status {
    fn from(error: Failure) -> Self {
        match error {
            Failure::Offline => Self::Offline,
            Failure::Conflict => Self::Review,
            Failure::Credentials => Self::SignIn,
            Failure::Unavailable => Self::Unavailable,
        }
    }
}

struct Opening {
    edition: Edition,
    previous: Option<Edit>,
    path: PathBuf,
    dirs: ProgressDirs,
    book: BookId,
    anchor: ReadingPosition,
    saved: Option<ReadingPosition>,
}

struct Active {
    book: BookId,
    session: Session,
    initial: ReadingPosition,
}

enum Work {
    Open(Box<Session>),
    Sent,
    MissingCopy,
}

struct Job {
    cancel: Cancellation,
    result: Receiver<Result<Work, Failure>>,
    sending: bool,
    retrying: Arc<AtomicBool>,
}

// Retry only transient failures. A send always starts over with a fresh
// comparison, including when the server might have received the last PUT.
fn retry<T>(
    cancel: &Cancellation,
    retrying: &AtomicBool,
    mut run: impl FnMut() -> Result<T, Failure>,
) -> Result<T, Failure> {
    match run() {
        Err(Failure::Offline) => {
            retrying.store(true, Ordering::Relaxed);
            for _ in 0..10 {
                cancel.check().map_err(|_| Failure::Conflict)?;
                thread::sleep(Duration::from_millis(25));
            }
            cancel.check().map_err(|_| Failure::Conflict)?;
            run()
        }
        result => result,
    }
}

impl Job {
    fn start(
        sending: bool,
        run: impl FnOnce(&Cancellation, &AtomicBool) -> Result<Work, Failure> + Send + 'static,
    ) -> Self {
        Self::spawn(sending, Cancellation::default(), Arc::default(), run)
    }

    fn spawn(
        sending: bool,
        cancel: Cancellation,
        retrying: Arc<AtomicBool>,
        run: impl FnOnce(&Cancellation, &AtomicBool) -> Result<Work, Failure> + Send + 'static,
    ) -> Self {
        let token = cancel.clone();
        let flag = retrying.clone();
        let (tx, result) = mpsc::channel();
        // A failed spawn disconnects the receiver, just like a worker that
        // exited without a result. The local book remains usable either way.
        let _ = thread::Builder::new()
            .name("sinopia-progress".into())
            .spawn(move || {
                let _ = tx.send(run(&token, &flag));
            });
        Self {
            cancel,
            result,
            sending,
            retrying,
        }
    }
}

impl Drop for Handoff {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Default)]
pub struct Handoff {
    job: Option<Job>,
    queue: Queue,
    batch: Option<retry_pending::Batch>,
    report: Option<retry_pending::Report>,
    opening: Option<Opening>,
    active: Option<Active>,
    status: Option<Status>,
}

impl Handoff {
    pub fn cancel(&mut self) {
        self.batch = None;
        self.report = None;
        self.queue.cancel();
        if let Some(job) = self.job.take() {
            job.cancel.cancel();
        }
        self.active = None;
        self.opening = None;
        self.status = None;
    }

    // A closing worker may finish a pending comparison for a saved turn.
    // No worker may apply a late restore, including during shutdown.
    pub fn drain(&mut self, timeout: std::time::Duration) -> bool {
        // On quit, leave unconfirmed shelf retries in the restart ledger.
        // A concurrently closed reading session still gets its normal send.
        if self.batch.take().is_some() {
            if let Some(job) = &self.job {
                job.cancel.cancel();
            }
            self.report = None;
        }
        if !self.sending() {
            self.cancel();
            return false;
        }
        let Some(job) = &self.job else {
            return false;
        };
        let result = job.result.recv_timeout(timeout);
        let cancelled = job.cancel.check().is_err();
        match result {
            Err(mpsc::RecvTimeoutError::Timeout) => return true,
            Ok(Ok(Work::Sent)) if !cancelled => self.status = Some(Status::Sent),
            Ok(Err(error)) => self.status = Some(Status::from(error)),
            _ => self.status = Some(Status::Unavailable),
        }
        drop(result);
        self.queue.complete(self.status == Some(Status::Sent));
        self.job = self.queue.next();
        if self.job.is_some() {
            self.status = Some(Status::Sending);
        }
        self.job.is_some()
    }

    pub fn status(&self, view: Option<&dyn WindowView>) -> Option<Status> {
        if self
            .job
            .as_ref()
            .is_some_and(|job| job.cancel.check().is_ok() && job.retrying.load(Ordering::Relaxed))
        {
            return Some(Status::Retrying);
        }
        if self.queue.waiting() {
            return Some(Status::Queued);
        }
        if let Some(active) = &self.active {
            return match view.and_then(WindowView::sync_anchor) {
                None => Some(Status::Unavailable),
                Some(at) if at != active.initial || active.session.pending() => {
                    Some(Status::Pending)
                }
                _ => self.status,
            };
        }
        if self.job.is_none()
            && matches!(
                self.status,
                None | Some(Status::Sent | Status::Local | Status::Ready)
            )
        {
            return self.queue.status().or(self.status);
        }
        self.status
    }

    pub fn pending(&self) -> bool {
        self.job.is_some()
    }

    pub fn sending(&self) -> bool {
        self.queue.waiting()
            || self
                .job
                .as_ref()
                .is_some_and(|job| job.sending && job.cancel.check().is_ok())
    }

    pub fn panel_changed(&mut self, panel: &ServicesPanel, config: &SessionConfig) {
        // Manual review takes over for this book. A later sign-in must not
        // inherit a previous account's open session or pending upload.
        if !config.automatic_sync() || panel.reviewed_sync() {
            self.cancel_retry();
            self.report = None;
            self.queue.cancel();
            if !config.automatic_sync() {
                self.queue = Queue::default();
            } else {
                self.queue.reload();
            }
            self.active = None;
            self.opening = None;
            if let Some(job) = &self.job {
                job.cancel.cancel();
            }
            self.status = None;
        }
    }

    fn account(config: &SessionConfig) -> Option<Account> {
        if !config.automatic_sync() {
            return None;
        }
        let (user, password) = config.sync_auth.as_ref()?;
        Some(Account {
            origin: config.sync_origin.clone()?,
            service: config.sync_service,
            user: user.clone(),
            password: password.clone(),
            device: config.device_id(),
        })
    }

    pub fn open(
        &mut self,
        config: &SessionConfig,
        dirs: Option<&ProgressDirs>,
        path: &Path,
        book: BookId,
        view: &dyn WindowView,
    ) {
        self.cancel_retry();
        self.resume(config, dirs);
        if !self.sending() {
            self.status = None;
        }
        if !config.automatic_sync()
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
        {
            return;
        }
        let Some(anchor) = view.sync_anchor() else {
            return;
        };
        let Some(dirs) = dirs else {
            self.status = Some(Status::Unavailable);
            return;
        };
        let saved = match automatic::opening_save(dirs, book) {
            Ok(saved) => saved,
            Err(error) => {
                self.status = Some(Status::from(error));
                return;
            }
        };
        let Ok(edition) = Edition::read(path) else {
            self.status = Some(Status::Unavailable);
            return;
        };
        if self
            .queue
            .ledger
            .as_ref()
            .is_some_and(|ledger| ledger.dismissed(book, saved).unwrap_or(true))
        {
            self.status = Some(Status::Review);
            return;
        }
        let previous = match self.prior(book) {
            Ok(edit) => edit,
            Err(error) => {
                self.status = Some(Status::from(error));
                return;
            }
        };
        if previous.is_some_and(|edit| edit.edition != edition || saved != Some(edit.at)) {
            self.status = Some(Status::Review);
            return;
        }
        self.opening = Some(Opening {
            edition,
            previous,
            path: path.to_owned(),
            dirs: dirs.clone(),
            book,
            anchor,
            saved,
        });
        self.start(config);
    }

    fn start(&mut self, config: &SessionConfig) {
        // Serialize a previous send, even when reopening the same EPUB.
        // Rapid switches retain one network operation and the latest open.
        if self.job.is_some() {
            return;
        }
        if !self.queue.authorized(config) {
            self.cancel();
            self.queue = Queue::default();
            return;
        }
        if let Some(job) = self.queue.next() {
            self.status = Some(Status::Sending);
            self.job = Some(job);
            return;
        }
        let Some(open) = &self.opening else {
            return;
        };
        let Some(account) = Self::account(config) else {
            self.opening = None;
            self.status = Some(Status::SignIn);
            return;
        };
        let (path, dirs, book, saved) =
            (open.path.clone(), open.dirs.clone(), open.book, open.saved);
        self.status = Some(Status::Checking);
        self.job = Some(Job::start(false, move |cancel, flag| {
            retry(cancel, flag, || {
                automatic::prepare(&account, &path, &dirs, book, saved, cancel)
            })
            .map(Box::new)
            .map(Work::Open)
        }));
    }

    pub fn close(&mut self, config: &SessionConfig, view: &dyn WindowView) {
        if !self.queue.authorized(config) {
            self.cancel();
            self.queue = Queue::default();
            return;
        }
        let opening = self.opening.take();
        if let Some(open) = &opening
            && Self::account(config)
                .and_then(|account| Ledger::for_account(&open.dirs.current, &account).ok())
                != self.queue.ledger
        {
            self.cancel();
            self.queue = Queue::default();
            return;
        }
        if let Some(job) = self.job.take() {
            if job.sending || job.cancel.check().is_err() {
                self.job = Some(job);
                if let (Some(open), Some(at), Some(account)) =
                    (opening, view.sync_anchor(), Self::account(config))
                    && open.needs_send(at)
                {
                    self.queue.record(open.edit(at));
                    self.status = Some(self.queue.defer(open, at, account));
                }
                return;
            }
            // A rapid close can precede the first comparison. Continue that
            // same cancellable job with the final saved anchor, never the view.
            if let (Some(open), Some(at), Some(account)) =
                (opening, view.sync_anchor(), Self::account(config))
                && open.needs_send(at)
            {
                let edit = open.edit(at);
                self.queue.record(edit);
                self.queue.submitted(edit);
                self.status = Some(Status::Sending);
                self.job = Some(Job::spawn(
                    true,
                    job.cancel,
                    job.retrying,
                    move |cancel, flag| {
                        let Work::Open(mut session) =
                            job.result.recv().map_err(|_| Failure::Unavailable)??
                        else {
                            return Err(Failure::Conflict);
                        };
                        cancel.check().map_err(|_| Failure::Conflict)?;
                        open.prepare_close(&mut session, &account, at)?;
                        retry(cancel, flag, || session.finish(&account, cancel))
                            .map(|()| Work::Sent)
                    },
                ));
            } else {
                job.cancel.cancel();
                self.status = Some(Status::Local);
                self.job = Some(job);
            }
            return;
        }
        // An offline opening comparison left no session. Remember only a
        // successfully saved turn, so a later reopen can check it afresh.
        if let Some(open) = opening
            && self.status == Some(Status::Offline)
            && let Some(at) = view.sync_anchor()
            && open.anchor != at
            && automatic::opening_save(&open.dirs, open.book) == Ok(Some(at))
        {
            self.queue.record(open.edit(at));
        }
        let Some(Active {
            book,
            mut session,
            initial,
        }) = self.active.take()
        else {
            return;
        };
        let Some(at) = view.sync_anchor() else {
            self.status = Some(Status::Unavailable);
            return;
        };
        self.status = None;
        if initial == at && !session.pending() {
            return;
        }
        let Some(account) = Self::account(config) else {
            return;
        };
        let edit = Edit {
            book,
            at,
            edition: session.edition(),
        };
        self.queue.record(edit);
        self.queue.submitted(edit);
        session.expect_close(at);
        self.status = Some(Status::Sending);
        self.job = Some(Job::start(true, move |cancel, flag| {
            retry(cancel, flag, || session.finish(&account, cancel)).map(|()| Work::Sent)
        }));
    }

    pub fn poll(
        &mut self,
        config: &SessionConfig,
        view: Option<&mut (dyn WindowView + '_)>,
    ) -> bool {
        let Some(job) = &self.job else {
            return false;
        };
        if self
            .batch
            .as_ref()
            .is_some_and(|batch| !batch.authorized(config))
        {
            job.cancel.cancel();
        }
        if !job.sending && view.as_ref().is_some_and(|view| view.menu_open()) {
            return false;
        }
        let result = match job.result.try_recv() {
            Err(TryRecvError::Empty) => {
                if job.cancel.check().is_ok()
                    && job.retrying.load(Ordering::Relaxed)
                    && self.status != Some(Status::Retrying)
                {
                    self.status = Some(Status::Retrying);
                    return true;
                }
                return false;
            }
            Err(TryRecvError::Disconnected) => Err(Failure::Unavailable),
            Ok(result) => result,
        };
        let cancelled = job.cancel.check().is_err();
        let sending = job.sending;
        self.job = None;
        if self.batch.is_some() {
            self.finish_retry(result, cancelled);
            self.start(config);
            return true;
        }
        if sending {
            self.queue
                .complete(!cancelled && matches!(result, Ok(Work::Sent)));
        }
        if cancelled {
            // Release the previous book's agreement lock before a rapid reopen.
            drop(result);
        } else {
            match result {
                Ok(Work::Sent) => self.status = Some(Status::Sent),
                Ok(Work::MissingCopy) => self.status = Some(Status::Unavailable),
                Ok(Work::Open(session)) => {
                    if let (Some(open), Some(view)) = (self.opening.take(), view) {
                        self.status = Some(
                            self.accept(config, open, *session, view)
                                .unwrap_or_else(Status::from),
                        );
                    }
                }
                Err(Failure::Offline) if !sending => {
                    // Retain the opening stamp for close, without rescheduling
                    // the failed request or accepting a late restore.
                    self.status = Some(Status::Offline);
                    return true;
                }
                Err(error) => {
                    if !sending {
                        self.opening = None;
                    }
                    self.status = Some(Status::from(error));
                }
            }
        }
        self.start(config);
        true
    }

    fn accept(
        &mut self,
        config: &SessionConfig,
        open: Opening,
        mut session: Session,
        view: &mut dyn WindowView,
    ) -> Result<Status, Failure> {
        session.check_account(&Self::account(config).ok_or(Failure::Credentials)?)?;
        open.verify(&mut session)?;
        // Never move a reader who has already started navigating. A changed
        // save on disk is checked again by activate, immediately before commit.
        if let Some(at) = view.sync_anchor()
            && at != open.anchor
        {
            session.moved(open.anchor, at)?;
            self.active = Some(Active {
                book: open.book,
                session,
                initial: open.anchor,
            });
            // status() derives Pending only while a saved turn remains.
            return Ok(Status::Ready);
        }
        let target = session.restore_target();
        if view.sync_anchor() != Some(open.anchor)
            || session.opening_position().is_some_and(|p| p != open.anchor)
            || (target.is_some() && view.reader_tools().selection)
        {
            return Ok(if target.is_some() {
                Status::Review
            } else {
                Status::Local
            });
        }
        // A reader opened with tighter chapter limits might reject an
        // otherwise valid XPointer. Never change its save in that case.
        if let Some(at) = target
            && !view.restore_position(open.book, at)
        {
            return Err(Failure::Unavailable);
        }
        let (initial, status) = match session.activate() {
            Ok(Some(at)) => {
                view.confirm_restore();
                (at, Status::Restored)
            }
            Ok(None) => (open.anchor, Status::Ready),
            Err(error) => {
                if target.is_some() && !view.restore_position(open.book, open.anchor) {
                    return Err(Failure::Unavailable);
                }
                return Err(error);
            }
        };
        if !session.pending()
            && let Some(edit) = open.previous
        {
            self.queue.ack(edit);
        }
        self.active = Some(Active {
            book: open.book,
            session,
            initial,
        });
        Ok(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_is_bounded_cancellable_and_excludes_permanent_errors() {
        for failure in [
            Failure::Conflict,
            Failure::Credentials,
            Failure::Unavailable,
            Failure::Offline,
        ] {
            let flag = AtomicBool::new(false);
            let cancel = Cancellation::default();
            let mut attempts = 0;
            let result: Result<(), _> = retry(&cancel, &flag, || {
                attempts += 1;
                Err(failure)
            });
            assert_eq!(result, Err(failure));
            assert_eq!(flag.load(Ordering::Relaxed), failure == Failure::Offline);
            assert_eq!(attempts, if failure == Failure::Offline { 2 } else { 1 });
        }
        let cancel = Cancellation::default();
        let mut attempts = 0;
        let result: Result<(), _> = retry(&cancel, &AtomicBool::new(false), || {
            attempts += 1;
            cancel.cancel();
            Err(Failure::Offline)
        });
        assert_eq!(result, Err(Failure::Conflict));
        assert_eq!(attempts, 1);
    }
}
