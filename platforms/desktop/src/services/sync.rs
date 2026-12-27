//! KOReader Sync (Standard KOSync & BookOrbit) manual progress sync for
//! standalone Desktop. Reuses `sinopia_kosync`, `sinopia_reader::sync::manual`,
//! and Desktop's progress store with guarded GET/PUT rechecks, read-back
//! verification, and undo.

pub mod automatic;

use crate::progress::LocalProgress;
use sinopia::networking::{Cancellation, kosync};
use sinopia_core::{
    BookId, EpubLimits, ProgressStore, Publication, ReadAt, ReadingPosition, location, xpointer,
};
use sinopia_kosync::{
    Client, Decision, Document, Error, Local, Outcome, Request, Response, RestoreError, Sender,
    Service, TransportError,
};
use sinopia_reader::sync::manual::{Choice, Request as ManualRequest, Review, Status, Upload};
use sinopia_storage::FileProgressStore;
use std::{
    cell::RefCell,
    fs::{self, File},
    hash::{BuildHasher, Hasher, RandomState},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, Sender as ChannelSender},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_EPUB_BYTES: usize = 64 * 1024 * 1024;
const SECTOR: usize = 512;

/// One local EPUB candidate that can be reviewed against a KOReader Sync server.
#[derive(Clone, Debug)]
pub struct SyncCandidate {
    /// Identity pinned by the catalog or the currently open reader.
    pub expected_id: Option<BookId>,
    pub path: PathBuf,
    pub title: String,
    pub has_save: bool,
}

/// Summary shown to the user before confirming any local or remote change.
#[derive(Clone, Debug)]
pub struct ReviewSummary {
    pub book_title: String,
    pub local_line: String,
    pub remote_line: String,
    pub status_line: String,
    pub local_excerpt: Option<String>,
    pub remote_excerpt: Option<String>,
    pub note: Option<String>,
    pub choices: Vec<Choice>,
}

/// Command sent from the UI to a waiting sync review worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncCommand {
    Keep,
    Apply(Choice),
    Undo,
}

/// Event sent from the sync review worker back to the UI thread.
#[derive(Debug)]
pub enum SyncEvent {
    Ready(ReviewSummary),
    Applied {
        book: BookId,
        position: ReadingPosition,
    },
    Undone {
        book: BookId,
        position: ReadingPosition,
    },
    Done(String),
    Failed(String),
}

/// Progress directory locations matching Desktop's `LocalProgress`.
#[derive(Clone, Debug)]
pub struct ProgressDirs {
    pub current: PathBuf,
    pub previous: Option<PathBuf>,
}

impl ProgressDirs {
    pub fn open_store(&self) -> LocalProgress {
        LocalProgress::from_dirs(self.current.clone(), self.previous.clone())
    }

    pub fn has_saved_book(&self, id: BookId) -> bool {
        self.open_store().load(id).ok().flatten().is_some()
    }
}

/// Read-only KOReader Sync credential check (`GET .../users/auth`).
pub fn check_credentials(
    origin: &str,
    service: Service,
    credentials: (&str, &str),
    cancel: &Cancellation,
) -> Result<(), String> {
    let sender = kosync::sender(origin, service, cancel.clone())
        .map_err(|_| "Check the KOReader sync server address.")?;
    let mut client = Client::loopback(
        sender,
        1,
        service,
        credentials.0,
        credentials.1,
        "Sinopia",
        "review",
    )
    .map_err(auth_failure)?;
    client.authorize().map_err(auth_failure)
}

fn auth_failure(error: Error) -> String {
    match error {
        Error::Credentials => "Check the KOReader username and password.".into(),
        Error::Transport(TransportError::Cancelled) => "Sign-in check cancelled.".into(),
        Error::Transport(TransportError::Timeout) => "KOReader sync sign-in timed out.".into(),
        Error::Transport(TransportError::Offline) => {
            "Could not reach the sync server. Check the server address and connection.".into()
        }
        _ => "The sync server could not confirm this KOReader account.".into(),
    }
}

fn sync_failure(error: Error) -> String {
    match error {
        Error::Credentials => "Check the KOReader username and password.".into(),
        Error::Transport(TransportError::Cancelled) | Error::Changed => {
            "Review cancelled or progress changed. Start a fresh review.".into()
        }
        Error::Transport(TransportError::Timeout) => "Sync timed out. Try again.".into(),
        Error::Transport(TransportError::Offline) => {
            "Could not reach the sync server. Check the server address and connection.".into()
        }
        Error::WrongDocument => "The server returned a different document.".into(),
        Error::Pending => "Still pending. Review again before retrying.".into(),
        Error::ReviewOnly => "No matching passage for that action.".into(),
        Error::Http(status) => {
            format!("Sync returned HTTP {status}. Check progress before retrying.")
        }
        other => format!("Sync failed ({other:?}). Check progress before retrying."),
    }
}

#[derive(PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
    #[cfg(not(unix))]
    created: Option<SystemTime>,
}

impl Stamp {
    fn read(path: &Path) -> io::Result<Self> {
        Self::from_metadata(path.symlink_metadata()?)
    }

    fn from_metadata(meta: fs::Metadata) -> io::Result<Self> {
        if !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Expected a regular EPUB file.",
            ));
        }
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
            #[cfg(not(unix))]
            created: meta.created().ok(),
        })
    }
}

struct BookFile {
    path: PathBuf,
    stamp: Stamp,
    file: RefCell<File>,
    len: u64,
    cancel: Cancellation,
    hasher: RandomState,
    revision: u64,
}

impl BookFile {
    fn open(path: &Path, cancel: Cancellation) -> io::Result<Self> {
        if cancel.check().is_err() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let stamp = Stamp::read(path)?;
        if stamp.len > MAX_EPUB_BYTES as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "EPUB exceeds the 64 MiB sync limit.",
            ));
        }
        let mut book = Self {
            path: path.to_owned(),
            len: stamp.len,
            stamp,
            file: RefCell::new(File::open(path)?),
            cancel,
            hasher: RandomState::new(),
            revision: 0,
        };
        book.revision = book.scan()?;
        Ok(book)
    }

    fn cancelled(&self) -> bool {
        self.cancel.check().is_err()
    }

    fn check(&self) -> io::Result<()> {
        if self.cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Review cancelled.",
            ));
        }
        Ok(())
    }

    fn check_identity(&self, file: &File) -> io::Result<()> {
        self.check()?;
        if Stamp::from_metadata(file.metadata()?)? != self.stamp
            || Stamp::read(&self.path)? != self.stamp
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "EPUB changed during review.",
            ));
        }
        Ok(())
    }

    fn scan(&self) -> io::Result<u64> {
        let mut file = self.file.borrow_mut();
        self.check_identity(&file)?;
        file.rewind()?;
        let mut digest = self.hasher.build_hasher();
        let mut sector = [0; SECTOR];
        let mut left = self.len as usize;
        while left > 0 {
            self.check()?;
            let n = left.min(SECTOR);
            file.read_exact(&mut sector[..n])?;
            digest.write(&sector[..n]);
            left -= n;
        }
        self.check_identity(&file)?;
        Ok(digest.finish())
    }

    fn unchanged(&self) -> bool {
        self.scan().is_ok_and(|rev| rev == self.revision)
    }
}

impl ReadAt for BookFile {
    type Error = io::Error;

    fn size(&self) -> io::Result<u64> {
        self.check()?;
        Ok(self.len)
    }

    fn read_exact_at(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        self.check()?;
        if buf.len() > SECTOR
            || at
                .checked_add(buf.len() as u64)
                .is_none_or(|end| end > self.len)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid EPUB read range.",
            ));
        }
        let mut file = self.file.borrow_mut();
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(buf)
    }
}

struct DesktopSnapshot {
    epub: BookFile,
    book: BookId,
    local: Local,
    had_prior_save: bool,
    expected_saved: Option<ReadingPosition>,
    progress_dirs: ProgressDirs,
}

impl DesktopSnapshot {
    fn open(
        path: &Path,
        progress_dirs: ProgressDirs,
        cancel: Cancellation,
    ) -> Result<Self, String> {
        Self::open_with(path, progress_dirs, cancel, |dirs, book| {
            dirs.open_store()
                .load(book)
                .map_err(|_| "Cannot read local progress.".to_owned())
        })
    }

    fn open_with(
        path: &Path,
        progress_dirs: ProgressDirs,
        cancel: Cancellation,
        load: impl FnOnce(&ProgressDirs, BookId) -> Result<Option<ReadingPosition>, String>,
    ) -> Result<Self, String> {
        let epub = BookFile::open(path, cancel).map_err(|error| {
            if error.kind() == io::ErrorKind::Interrupted {
                "Review cancelled.".to_owned()
            } else if error.kind() == io::ErrorKind::NotFound {
                "EPUB file is missing.".to_owned()
            } else {
                "Cannot read this EPUB.".to_owned()
            }
        })?;
        let cancelled = || epub.cancelled();
        let limits = EpubLimits::default();
        let publication = Publication::with_limits(xpointer::bounded(&epub, &cancelled), limits)
            .map_err(|_| {
                if cancelled() {
                    "Review cancelled.".to_owned()
                } else {
                    "Invalid or unreadable EPUB.".to_owned()
                }
            })?;
        let book = publication.book_id();
        let saved = load(&progress_dirs, book)?.filter(|pos| {
            pos.chapter
                .is_some_and(|ch| (ch as usize) < publication.spine().len())
        });
        let (had_prior_save, position, whole_book_fraction) = match saved {
            Some(pos) => {
                let fraction = location::fraction(&publication, pos)
                    .ok_or_else(|| "Saved local position is invalid for this EPUB.".to_owned())?;
                (true, pos, fraction)
            }
            None => {
                let mut found = None;
                for ch in 0..publication.spine().len() {
                    let candidate = ReadingPosition {
                        chapter: Some(ch as u32),
                        byte_offset: 0,
                    };
                    if let Some(fraction) = location::fraction(&publication, candidate) {
                        found = Some((candidate, fraction));
                        break;
                    }
                }
                let (pos, fraction) =
                    found.ok_or_else(|| "EPUB contains no readable chapters.".to_owned())?;
                (false, pos, fraction)
            }
        };
        drop(publication);
        let document = Document::fingerprint_at(&epub, cancelled).map_err(|error| {
            if error == Error::Transport(TransportError::Cancelled) {
                "Review cancelled.".to_owned()
            } else {
                "Cannot fingerprint EPUB.".to_owned()
            }
        })?;
        Ok(Self {
            epub,
            book,
            local: Local {
                document,
                position,
                whole_book_fraction,
                modified: 0,
            },
            had_prior_save,
            expected_saved: saved,
            progress_dirs,
        })
    }

    fn unchanged(&self) -> bool {
        if self.epub.cancelled() || !self.epub.unchanged() {
            return false;
        }
        let current = self.progress_dirs.open_store().load(self.book).ok();
        current == Some(self.expected_saved)
    }

    fn pin_restored(&mut self, target: ReadingPosition) -> Result<(), String> {
        let saved = self
            .progress_dirs
            .open_store()
            .load(self.book)
            .map_err(|_| "Cannot verify the restored local position.".to_owned())?;
        if saved != Some(target) {
            return Err("Cannot verify the restored local position.".into());
        }
        self.expected_saved = Some(target);
        Ok(())
    }

    fn checked_store(&self, undoing: bool) -> CheckedProgressStore<'_> {
        CheckedProgressStore {
            snapshot: self,
            undoing,
        }
    }
}

struct CheckedProgressStore<'a> {
    snapshot: &'a DesktopSnapshot,
    undoing: bool,
}

impl ProgressStore for CheckedProgressStore<'_> {
    type Error = io::Error;

    fn load(&self, book: BookId) -> io::Result<Option<ReadingPosition>> {
        let found = self.snapshot.progress_dirs.open_store().load(book)?;
        if found.is_none()
            && !self.undoing
            && !self.snapshot.had_prior_save
            && book == self.snapshot.book
        {
            // Synthesize the start position so `sinopia_kosync::Preview::apply_remote_at`
            // can safely restore onto a freshly downloaded EPUB without a prior save.
            return Ok(Some(self.snapshot.local.position));
        }
        Ok(found)
    }

    fn save(&mut self, book: BookId, position: ReadingPosition) -> io::Result<()> {
        if self.snapshot.book != book
            || !self.snapshot.unchanged()
            || self.snapshot.epub.cancelled()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Review cancelled or progress changed.",
            ));
        }
        if self.undoing && !self.snapshot.had_prior_save {
            // Restoring an unopened book back to no saved file leaves no stray record.
            let expected = self
                .snapshot
                .expected_saved
                .ok_or(io::ErrorKind::InvalidData)?;
            return FileProgressStore::new(&self.snapshot.progress_dirs.current)
                .remove_if_unchanged(book, expected);
        }
        self.snapshot.progress_dirs.open_store().save_if_unchanged(
            book,
            self.snapshot.expected_saved,
            position,
        )
    }
}

struct GuardedSender<'a, S> {
    inner: S,
    // Opening a book may race a genuine page turn. During this read-only
    // comparison the document must stay intact. Activation checks the
    // reader's current anchor against the on-disk save before trusting it.
    opening: bool,
    snapshot: &'a DesktopSnapshot,
    cancel: &'a Cancellation,
    baseline: Option<&'a automatic::Baseline>,
}

impl<S: Sender> Sender for GuardedSender<'_, S> {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        if self.cancel.check().is_err()
            || self.baseline.is_some_and(|b| b.check().is_err())
            || (request.method == "PUT" && (self.opening || !self.snapshot.unchanged()))
        {
            return Err(TransportError::Cancelled);
        }
        let check = request.method == "GET" && request.url.contains("/syncs/progress/");
        let response = self.inner.send(request)?;
        if check {
            let valid = if self.opening {
                self.snapshot.epub.unchanged()
            } else {
                self.snapshot.unchanged()
            };
            if !valid || self.cancel.check().is_err() {
                return Err(TransportError::Cancelled);
            }
        }
        Ok(response)
    }
}

fn format_position(
    label: &str,
    fraction: f64,
    pos: Option<ReadingPosition>,
    unopened: bool,
) -> String {
    let percent = fraction * 100.0;
    if unopened {
        return format!("{label} {percent:.2}% · Unopened");
    }
    match pos {
        Some(ReadingPosition {
            chapter: Some(ch), ..
        }) => format!("{label} {percent:.2}% · Ch {}", ch + 1),
        _ => format!("{label} {percent:.2}% · Unmapped"),
    }
}

pub struct WorkerRequest {
    pub origin: String,
    pub service: Service,
    pub credentials: (String, String),
    pub device_id: String,
    pub expected_id: Option<BookId>,
    pub epub_path: PathBuf,
    pub book_title: String,
    pub progress_dirs: ProgressDirs,
    pub cancel: Cancellation,
}

/// Run a complete interactive manual sync review on a background worker thread.
pub fn run_review_worker(
    request: WorkerRequest,
    events: ChannelSender<SyncEvent>,
    commands: Receiver<SyncCommand>,
) {
    let WorkerRequest {
        origin,
        service,
        credentials,
        device_id,
        expected_id,
        epub_path,
        book_title,
        progress_dirs,
        cancel,
    } = request;

    let sender = match kosync::sender(&origin, service, cancel.clone()) {
        Ok(sender) => sender,
        Err(_) => {
            let _ = events.send(SyncEvent::Failed(
                "Check the KOReader sync server address.".into(),
            ));
            return;
        }
    };

    let mut snapshot = match DesktopSnapshot::open(&epub_path, progress_dirs, cancel.clone()) {
        Ok(snapshot) => snapshot,
        Err(msg) => {
            let _ = events.send(SyncEvent::Failed(msg));
            return;
        }
    };
    // A refresh, move, or edit while the picker was open must not turn
    // this request into a review of some other book at the same path.
    if expected_id.is_some_and(|id| id != snapshot.book) {
        let _ = events.send(SyncEvent::Failed(
            "The selected EPUB changed. Rescan the library and choose a copy again.".into(),
        ));
        return;
    }
    if !snapshot.unchanged() {
        let _ = events.send(SyncEvent::Failed(sync_failure(Error::Changed)));
        return;
    }

    let upload = if !snapshot.had_prior_save || device_id.trim().is_empty() {
        Upload::NoDevice
    } else if service == Service::BookOrbit {
        Upload::SetBookOrbitNow
    } else {
        Upload::KoSync
    };

    let mut client = match Client::loopback(
        GuardedSender {
            inner: sender,
            opening: false,
            baseline: None,
            snapshot: &snapshot,
            cancel: &cancel,
        },
        1,
        service,
        &credentials.0,
        &credentials.1,
        "Sinopia",
        if device_id.trim().is_empty() {
            "review"
        } else {
            &device_id
        },
    )
    .and_then(|mut c| {
        c.authorize()?;
        Ok(c)
    }) {
        Ok(client) => client,
        Err(error) => {
            let _ = events.send(SyncEvent::Failed(sync_failure(error)));
            return;
        }
    };

    let cancelled = || cancel.check().is_err();
    let preview = match client.pull_epub_at(
        &snapshot.local,
        &snapshot.epub,
        EpubLimits::default(),
        cancelled,
    ) {
        Ok(preview) => preview,
        Err(error) => {
            let _ = events.send(SyncEvent::Failed(sync_failure(error)));
            return;
        }
    };

    let review = Review::new(
        preview.relation(),
        preview.incoming().map(|p| p.evidence),
        preview.outgoing().map(|p| p.evidence),
        snapshot.local.modified,
        preview.remote().and_then(|r| r.timestamp),
        upload,
    );
    if cancelled() {
        let _ = events.send(SyncEvent::Done("Review cancelled.".into()));
        return;
    }

    if review.status() == Status::Same
        && let Ok(p) = automatic::exact(preview.incoming())
    {
        automatic::remember_review(
            &snapshot,
            &origin,
            service,
            &credentials.0,
            preview.remote(),
            p.position,
        );
    }
    let local_line = format_position(
        "Local",
        snapshot.local.whole_book_fraction,
        Some(snapshot.local.position),
        !snapshot.had_prior_save,
    );
    let remote_line = match preview.remote() {
        Some(record) => format_position(
            "Remote",
            record.percentage,
            preview.incoming().map(|p| p.position),
            false,
        ),
        None => "No remote position.".into(),
    };
    let choices = review.choices().to_vec();
    let status_line = match review.status() {
        Status::Approximate => "Approximate match. Check the passage below.",
        Status::Unmapped => "Review only. Remote position is unmapped.",
        Status::Same => "Both positions match.",
        Status::Empty if choices.len() == 1 && !review.missing_settings() => {
            if snapshot.had_prior_save {
                "Review only. Local position is unmapped."
            } else {
                "No remote position for this unopened book."
            }
        }
        Status::Empty => "Local passage ready to upload.",
        Status::UnknownOrder => "Compare passages and choose a direction.",
        Status::EqualTimes => "Conflict. Equal event times.",
        Status::RemoteOlder => "The remote position is older.",
        Status::RemoteNewer => "The remote position is newer.",
    }
    .to_owned();
    let note = if choices.contains(&Choice::SetNow) {
        Some("Set remote to local now replaces server progress after confirmation.".into())
    } else if review.status() == Status::Approximate {
        Some("Estimated from percentage. Upload disabled.".into())
    } else if !snapshot.had_prior_save && choices.contains(&Choice::UseRemote) {
        Some("Restoring remote progress onto an unopened book.".into())
    } else {
        None
    };

    let summary = ReviewSummary {
        book_title,
        local_line,
        remote_line,
        status_line,
        local_excerpt: preview.outgoing().map(|p| p.text.clone()),
        remote_excerpt: preview.incoming().map(|p| p.text.clone()),
        note,
        choices,
    };

    if events.send(SyncEvent::Ready(summary)).is_err() {
        return;
    }

    let choice = match commands.recv() {
        Ok(SyncCommand::Apply(choice)) => choice,
        _ => {
            let _ = events.send(SyncEvent::Done("Kept both positions unchanged.".into()));
            return;
        }
    };

    let confirmed = match review.confirm(choice, cancelled, || snapshot.unchanged()) {
        Ok(Some(req)) => req,
        Ok(None) => {
            let _ = events.send(SyncEvent::Done("Kept both positions unchanged.".into()));
            return;
        }
        Err(blocked) => {
            let _ = events.send(SyncEvent::Failed(sync_failure(blocked.into())));
            return;
        }
    };

    match confirmed {
        ManualRequest::Push | ManualRequest::PublishNow => {
            let expected_pointer = preview.outgoing().map(|p| p.pointer.clone());
            let outcome = if confirmed == ManualRequest::PublishNow {
                let timestamp = match SystemTime::now().duration_since(UNIX_EPOCH) {
                    Ok(duration) if duration.as_secs() > 0 => duration.as_secs(),
                    _ => {
                        let _ = events.send(SyncEvent::Failed("Check the system clock.".into()));
                        return;
                    }
                };
                preview.publish_now(&snapshot.local, timestamp)
            } else {
                preview.decide(&snapshot.local, Decision::PushLocal)
            };
            match outcome {
                Ok(Outcome::Acknowledged { .. }) => {
                    // Verify read-back via a fresh pull GET after the acknowledged PUT.
                    let verified = client
                        .pull_epub_at(
                            &snapshot.local,
                            &snapshot.epub,
                            EpubLimits::default(),
                            cancelled,
                        )
                        .ok()
                        .is_some_and(|after| {
                            let Ok(p) = automatic::exact(after.incoming()) else {
                                return false;
                            };
                            if Some(&p.pointer) != expected_pointer.as_ref()
                                || p.position != snapshot.local.position
                            {
                                return false;
                            }
                            automatic::remember_review(
                                &snapshot,
                                &origin,
                                service,
                                &credentials.0,
                                after.remote(),
                                p.position,
                            );
                            true
                        });
                    let message = if verified {
                        "Updated remote sync progress (verified).".into()
                    } else {
                        "Sync server acknowledged the update; review again to verify.".into()
                    };
                    let _ = events.send(SyncEvent::Done(message));
                }
                Ok(_) => {
                    let _ = events.send(SyncEvent::Failed(sync_failure(Error::ReviewOnly)));
                }
                Err(error) => {
                    let _ = events.send(SyncEvent::Failed(sync_failure(error)));
                }
            }
        }
        ManualRequest::Restore => {
            let Some(target) = preview.incoming().map(|p| p.position) else {
                let _ = events.send(SyncEvent::Failed(sync_failure(Error::ReviewOnly)));
                return;
            };
            let agreed = automatic::exact(preview.incoming())
                .ok()
                .and_then(|_| preview.remote().map(automatic::copy_revision));
            let previous = snapshot.local.position;
            let undo_token = {
                let mut store = snapshot.checked_store(false);
                preview.apply_remote_at(
                    &snapshot.local,
                    snapshot.book,
                    &snapshot.epub,
                    EpubLimits::default(),
                    cancelled,
                    &mut store,
                )
            };
            let undo = match undo_token {
                Ok(Some(token)) => token,
                Ok(None) => {
                    let _ = events.send(SyncEvent::Done("Kept both positions unchanged.".into()));
                    return;
                }
                Err(RestoreError::Review(error)) => {
                    let _ = events.send(SyncEvent::Failed(sync_failure(error)));
                    return;
                }
                Err(_) => {
                    let _ = events.send(SyncEvent::Failed(
                        "Cannot restore this passage. Check the local save before retrying.".into(),
                    ));
                    return;
                }
            };
            if let Err(msg) = snapshot.pin_restored(target) {
                let _ = events.send(SyncEvent::Failed(msg));
                return;
            }
            if events
                .send(SyncEvent::Applied {
                    book: snapshot.book,
                    position: target,
                })
                .is_err()
            {
                return;
            }
            match commands.recv() {
                Ok(SyncCommand::Undo) if !cancelled() => {
                    if !snapshot.unchanged() {
                        let _ = events.send(SyncEvent::Failed(sync_failure(Error::Changed)));
                        return;
                    }
                    let result = {
                        let mut store = snapshot.checked_store(true);
                        undo.undo_at(
                            target,
                            &snapshot.epub,
                            EpubLimits::default(),
                            cancelled,
                            &mut store,
                        )
                    };
                    match result {
                        Ok(()) => {
                            let _ = events.send(SyncEvent::Undone {
                                book: snapshot.book,
                                position: previous,
                            });
                        }
                        Err(_) => {
                            let _ = events.send(SyncEvent::Failed(
                                "Undo failed. Check the local save.".into(),
                            ));
                        }
                    }
                }
                result => {
                    if matches!(result, Ok(SyncCommand::Keep)) && !cancelled() {
                        automatic::remember_review(
                            &snapshot,
                            &origin,
                            service,
                            &credentials.0,
                            agreed.as_ref(),
                            target,
                        );
                    }
                    let _ =
                        events.send(SyncEvent::Done("Saved the remote position locally.".into()));
                }
            }
        }
    }
}
