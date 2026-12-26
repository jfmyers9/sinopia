//! One automatic progress session per desktop window. The protocol worker
//! never holds a view. Only the event loop may accept an opening result.
use crate::{
    services::{
        ServicesPanel,
        config::SessionConfig,
        sync::{
            ProgressDirs,
            automatic::{self, Account, Failure, Session},
        },
    },
    window::WindowView,
};
use sinopia::networking::Cancellation;
use sinopia_core::{BookId, ReadingPosition};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Checking,
    Ready,
    Restored,
    Pending,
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
            Self::Ready => "Sync ready",
            Self::Restored => "Resumed from KOReader",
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
    path: PathBuf,
    dirs: ProgressDirs,
    book: BookId,
    anchor: ReadingPosition,
}

struct Active {
    session: Session,
    initial: ReadingPosition,
}

enum Work {
    Open(Box<Session>),
    Sent,
}

struct Job {
    cancel: Cancellation,
    result: Receiver<Result<Work, Failure>>,
    sending: bool,
}

impl Job {
    fn start(
        sending: bool,
        run: impl FnOnce(&Cancellation) -> Result<Work, Failure> + Send + 'static,
    ) -> Self {
        let cancel = Cancellation::default();
        let token = cancel.clone();
        let (tx, result) = mpsc::channel();
        // A failed spawn disconnects the receiver, just like a worker that
        // exited without a result. The local book remains usable either way.
        let _ = thread::Builder::new()
            .name("sinopia-progress".into())
            .spawn(move || {
                let _ = tx.send(run(&token));
            });
        Self {
            cancel,
            result,
            sending,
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
    opening: Option<Opening>,
    active: Option<Active>,
    status: Option<Status>,
}

impl Handoff {
    pub fn cancel(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel.cancel();
        }
        self.active = None;
        self.opening = None;
        self.status = None;
    }

    // A close can only finish an already activated session. Never accept
    // a late open during shutdown, including after a forced window close.
    pub fn drain(&mut self, timeout: std::time::Duration) -> bool {
        if !self.sending() {
            self.cancel();
            return false;
        }
        let Some(job) = &self.job else {
            return false;
        };
        match job.result.recv_timeout(timeout) {
            Err(mpsc::RecvTimeoutError::Timeout) => return true,
            Ok(Ok(Work::Sent)) => self.status = Some(Status::Sent),
            Ok(Err(error)) => self.status = Some(Status::from(error)),
            _ => self.status = Some(Status::Unavailable),
        }
        self.job = None;
        false
    }

    pub fn status(&self, view: Option<&dyn WindowView>) -> Option<Status> {
        if let Some(active) = &self.active {
            return match view.and_then(WindowView::sync_anchor) {
                None => Some(Status::Unavailable),
                Some(at) if at != active.initial || active.session.pending() => {
                    Some(Status::Pending)
                }
                _ => self.status,
            };
        }
        self.status
    }

    pub fn pending(&self) -> bool {
        self.job.is_some()
    }

    pub fn sending(&self) -> bool {
        self.job
            .as_ref()
            .is_some_and(|job| job.sending && job.cancel.check().is_ok())
    }

    pub fn panel_changed(&mut self, panel: &ServicesPanel, config: &SessionConfig) {
        // Manual review takes over for this book. A later sign-in must not
        // inherit a previous account's open session or pending upload.
        if !config.automatic_sync() || panel.reviewed_sync() {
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
        self.opening = Some(Opening {
            path: path.to_owned(),
            dirs: dirs.clone(),
            book,
            anchor,
        });
        self.start(config);
    }

    fn start(&mut self, config: &SessionConfig) {
        // Serialize a previous send, even when reopening the same EPUB.
        // Rapid switches retain at most one worker and the latest open.
        if self.job.is_some() {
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
        let (path, dirs, book) = (open.path.clone(), open.dirs.clone(), open.book);
        self.status = Some(Status::Checking);
        self.job = Some(Job::start(false, move |cancel| {
            automatic::prepare(&account, &path, &dirs, book, cancel)
                .map(Box::new)
                .map(Work::Open)
        }));
    }

    pub fn close(&mut self, config: &SessionConfig, view: &dyn WindowView) {
        self.opening = None;
        if let Some(job) = &self.job {
            if !job.sending && job.cancel.check().is_ok() {
                job.cancel.cancel();
                self.status = Some(Status::Local);
            }
            return;
        }
        let Some(Active {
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
        session.expect_close(at);
        self.status = Some(Status::Sending);
        self.job = Some(Job::start(true, move |cancel| {
            session.finish(&account, cancel).map(|()| Work::Sent)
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
        if !job.sending && view.as_ref().is_some_and(|view| view.menu_open()) {
            return false;
        }
        let result = match job.result.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(Failure::Unavailable),
            Ok(result) => result,
        };
        let cancelled = job.cancel.check().is_err();
        let sending = job.sending;
        self.job = None;
        if cancelled {
            // Release the previous book's agreement lock before a rapid reopen.
            drop(result);
        } else {
            match result {
                Ok(Work::Sent) => self.status = Some(Status::Sent),
                Ok(Work::Open(session)) => {
                    if let (Some(open), Some(view)) = (self.opening.take(), view) {
                        self.status = Some(
                            self.accept(open, *session, view)
                                .unwrap_or_else(Status::from),
                        );
                    }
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
        open: Opening,
        mut session: Session,
        view: &mut dyn WindowView,
    ) -> Result<Status, Failure> {
        // Never move a reader who has already started navigating. A changed
        // save on disk is checked again by activate, immediately before commit.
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
            Ok(Some(at)) => (at, Status::Restored),
            Ok(None) => (open.anchor, Status::Ready),
            Err(error) => {
                if target.is_some() && !view.restore_position(open.book, open.anchor) {
                    return Err(Failure::Unavailable);
                }
                return Err(error);
            }
        };
        self.active = Some(Active { session, initial });
        Ok(status)
    }
}
