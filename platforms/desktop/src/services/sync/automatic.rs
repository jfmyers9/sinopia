//! One opted-in desktop reading session. Workers prepare and finish. Only
//! activation at the still-current reading anchor can change local progress.
//! The same bounded EPUB reader and guarded protocol serve manual reviews.
mod agreement;
mod pending;
pub(super) use agreement::Baseline;
pub(crate) use agreement::confirmed;
pub(crate) use pending::{Edit, Edition, Ledger};

use super::{DesktopSnapshot, GuardedSender, ProgressDirs};
use sinopia::networking::{Cancellation, kosync};
use sinopia_core::{BookId, EpubLimits, ProgressStore, ReadingPosition};
use sinopia_kosync::{
    Client, Decision, Error, Evidence, Outcome, Passage, Remote, Sender, Service, TransportError,
};
use sinopia_reader::sync::{self, Automatic};
use sinopia_storage::record;
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
    time::UNIX_EPOCH,
};

#[derive(Clone)]
pub struct Account {
    pub origin: String,
    pub service: Service,
    pub user: String,
    pub password: String,
    pub device: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Offline,
    Credentials,
    Conflict,
    Unavailable,
}
use Failure::{Conflict, Unavailable};

impl From<Error> for Failure {
    fn from(err: Error) -> Self {
        match err {
            Error::Credentials => Self::Credentials,
            Error::Transport(TransportError::Timeout | TransportError::Offline)
            | Error::Http(500..=599) => Self::Offline,
            Error::Changed
            | Error::ReviewOnly
            | Error::WrongDocument
            | Error::Pending
            | Error::InvalidLocal
            | Error::Transport(TransportError::Cancelled) => Conflict,
            _ => Unavailable,
        }
    }
}

pub struct Session {
    snapshot: DesktopSnapshot,
    baseline: Baseline,
    remote: Option<Remote>,
    action: Automatic,
    active: bool,
    // If a send lost its response, recognize the exact published pointer on
    // a fresh pull. Once acknowledged, never repeat the PUT.
    attempted: Option<String>,
    acknowledged: bool,
    closing: Option<ReadingPosition>,
    device: String,
}

/// A successful manual comparison, verified push or kept restore may
/// establish a new agreement even if the next opening is on another device.
/// Never use estimated positions or modify the result of a manual operation
/// if optional marker storage is unavailable.
pub(super) fn remember_review(
    snapshot: &DesktopSnapshot,
    origin: &str,
    service: Service,
    user: &str,
    remote: Option<&Remote>,
    position: ReadingPosition,
) {
    let Some(remote) = remote else { return };
    let book = snapshot.book;
    if snapshot.expected_saved != Some(position)
        || remote.document != snapshot.local.document.digest()
        || !snapshot.unchanged()
    {
        return;
    }
    if let Ok(scope) = agreement::scope(origin, service, user, book, &snapshot.local.document)
        && let Ok(mut baseline) = Baseline::acquire(&snapshot.progress_dirs.current, book, scope)
        && let Ok(Some((saved, _))) = canonical(&snapshot.progress_dirs, book)
        && saved == position
        && baseline.remember(Some(position), Some(remote)).is_ok()
        && let Ok(ledger) = Ledger::new(&snapshot.progress_dirs.current, origin, service, user)
        && let Ok(entries) = ledger.read()
        && snapshot.unchanged()
    {
        // A verified manual resolution also supersedes a stale file stamp.
        if let Some(edit) = entries.into_iter().find(|e| e.book == book) {
            let _ = ledger.confirm(edit);
        }
        ledger.reviewed(book);
    }
}

pub(super) fn copy_revision(r: &Remote) -> Remote {
    Remote {
        document: r.document.clone(),
        percentage: r.percentage,
        progress: r.progress.clone(),
        device: r.device.clone(),
        device_id: r.device_id.clone(),
        timestamp: r.timestamp,
    }
}

pub(super) fn exact(passage: Option<&Passage>) -> Result<&Passage, Failure> {
    passage
        .filter(|p| matches!(p.evidence, Evidence::EpubDerived | Evidence::ClientVerified))
        .ok_or(Conflict)
}

// Automatic restores also require a canonical EPUB encoding and reject
// a leftover FAT backup or staging file when the main record is missing.
fn canonical(dirs: &ProgressDirs, book: BookId) -> Result<Option<(ReadingPosition, u64)>, Failure> {
    for root in std::iter::once(&dirs.current).chain(dirs.previous.iter()) {
        let path = root.join(format!("{book}.position"));
        let meta = match path.symlink_metadata() {
            Ok(m) if m.is_file() && m.len() <= 33 => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                for ext in ["bak", "new"] {
                    if !path
                        .with_extension(ext)
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
                    {
                        return Err(Conflict);
                    }
                }
                continue;
            }
            _ => return Err(Conflict),
        };
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
            return Err(Conflict);
        }
        let mut text = String::new();
        File::open(path)
            .map_err(|_| Unavailable)?
            .take(34)
            .read_to_string(&mut text)
            .map_err(|_| Conflict)?;
        let saved = record::decode(&text)
            .filter(|p| p.chapter.is_some() && record::encode(*p) == text)
            .ok_or(Conflict)?;
        let time = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |t| t.as_secs());
        return Ok(Some((saved, time)));
    }
    Ok(None)
}

fn connect<'a, S: Sender>(
    sender: S,
    account: &Account,
    snapshot: &'a DesktopSnapshot,
    baseline: &'a Baseline,
    cancel: &'a Cancellation,
    opening: bool,
) -> Result<Client<impl Sender + use<'a, S>>, Failure> {
    let guard = GuardedSender {
        inner: sender,
        opening,
        snapshot,
        cancel,
        baseline: Some(baseline),
    };
    let mut client = Client::loopback(
        guard,
        1,
        account.service,
        &account.user,
        &account.password,
        "Sinopia",
        &account.device,
    )?;
    client.authorize()?;
    Ok(client)
}

fn sender(account: &Account, cancel: &Cancellation) -> Result<impl Sender + use<>, Failure> {
    kosync::sender(&account.origin, account.service, cancel.clone()).map_err(|_| Unavailable)
}

fn pull<'a, S: Sender>(
    client: &'a mut Client<S>,
    snapshot: &DesktopSnapshot,
) -> Result<sinopia_kosync::Preview<'a, S>, Failure> {
    Ok(client.pull_epub_at(
        &snapshot.local,
        &snapshot.epub,
        EpubLimits::default(),
        || snapshot.epub.cancelled(),
    )?)
}

/// Capture only the bounded position record before the reader can turn.
/// Worker startup and retries can otherwise see a later save as the opening.
pub fn opening_save(dirs: &ProgressDirs, book: BookId) -> Result<Option<ReadingPosition>, Failure> {
    Ok(canonical(dirs, book)?.map(|(at, _)| at))
}

pub fn prepare(
    account: &Account,
    path: &Path,
    dirs: &ProgressDirs,
    book: BookId,
    saved: Option<ReadingPosition>,
    cancel: &Cancellation,
) -> Result<Session, Failure> {
    prepare_with(
        account,
        path,
        dirs,
        book,
        saved,
        cancel,
        sender(account, cancel)?,
    )
}

fn prepare_with(
    account: &Account,
    path: &Path,
    dirs: &ProgressDirs,
    book: BookId,
    saved: Option<ReadingPosition>,
    cancel: &Cancellation,
    sender: impl Sender,
) -> Result<Session, Failure> {
    prepare_checked(account, path, dirs, book, (saved, None), cancel, sender)
}

pub(crate) fn prepare_pending(
    account: &Account,
    path: &Path,
    dirs: &ProgressDirs,
    edit: Edit,
    cancel: &Cancellation,
) -> Result<Session, Failure> {
    prepare_checked(
        account,
        path,
        dirs,
        edit.book,
        (Some(edit.at), Some(edit)),
        cancel,
        sender(account, cancel)?,
    )
}

fn prepare_checked(
    account: &Account,
    path: &Path,
    dirs: &ProgressDirs,
    book: BookId,
    (saved, pending): (Option<ReadingPosition>, Option<Edit>),
    cancel: &Cancellation,
    sender: impl Sender,
) -> Result<Session, Failure> {
    cancel.check().map_err(|_| Unavailable)?;
    let snapshot = DesktopSnapshot::open_with(path, dirs.clone(), cancel.clone(), |_, _| Ok(saved))
        .map_err(|_| Unavailable)?;
    if snapshot.book != book || snapshot.expected_saved != saved || !snapshot.epub.unchanged() {
        return Err(Conflict);
    }
    let mut baseline = Baseline::acquire(
        &dirs.current,
        book,
        account.scope(book, &snapshot.local.document)?,
    )?;
    let ledger = Ledger::for_account(&dirs.current, account)?;
    if ledger.dismissed(book, saved)? {
        return Err(Conflict);
    }
    if let Some(edit) = pending {
        if Edition::from_stamp(&snapshot.epub.stamp) != edit.edition
            || opening_save(dirs, book)? != saved
            || crate::progress::recovery_pending(&dirs.current, book)
        {
            return Err(Conflict);
        }
        baseline.retry = Some((ledger, edit));
    }
    let mut client = connect(sender, account, &snapshot, &baseline, cancel, true)?;
    let preview = pull(&mut client, &snapshot)?;
    let remote = preview.remote().map(copy_revision);
    let incoming = match &remote {
        None => sync::Remote::Empty,
        Some(r) => {
            let p = exact(preview.incoming())?;
            sync::Remote::Mapped {
                position: p.position,
                modified: r.timestamp,
                evidence: p.evidence,
            }
        }
    };
    let action = sync::automatic_open(saved, incoming, baseline.compare(saved, remote.as_ref()))
        .map_err(|_| Conflict)?;
    if let Automatic::Restore(target) = action {
        // Re-read the entire revision. The synthesized fresh-book anchor can
        // coincide with a real remote record at byte zero.
        let confirmed = pull(&mut client, &snapshot)?;
        if confirmed.remote() != remote.as_ref() || exact(confirmed.incoming())?.position != target
        {
            return Err(Conflict);
        }
    }
    drop(client);
    baseline.check()?;
    if !snapshot.epub.unchanged() {
        return Err(Conflict);
    }
    Ok(Session {
        snapshot,
        baseline,
        remote,
        action,
        active: false,
        attempted: None,
        acknowledged: false,
        closing: None,
        device: account.device.clone(),
    })
}

impl Session {
    /// A delayed worker must compare the actual file with the one shown
    /// when the turn was made. A matching BookId alone is insufficient.
    pub(crate) fn edition(&self) -> Edition {
        Edition::from_stamp(&self.snapshot.epub.stamp)
    }

    /// A pending turn can predate the very first comparison. Require a
    /// matching edition, save and account and the regular agreement checks.
    /// For a server with no record, finish() also rechecks absence before PUT.
    pub(crate) fn resume_edit(&mut self, edit: Edit) -> Result<(), Failure> {
        if self.snapshot.book != edit.book
            || self.edition() != edit.edition
            || self.opening_position() != Some(edit.at)
            || self.restore_target().is_some()
        {
            return Err(Conflict);
        }
        if self.remote.is_none() && self.action == Automatic::Ready {
            self.action = Automatic::Retry;
        }
        Ok(())
    }

    pub fn check_account(&self, account: &Account) -> Result<(), Failure> {
        let scope = account.scope(self.snapshot.book, &self.snapshot.local.document)?;
        if self.device != account.device || !self.baseline.matches(&scope) {
            return Err(Conflict);
        }
        Ok(())
    }
    pub fn opening_position(&self) -> Option<ReadingPosition> {
        self.snapshot.expected_saved
    }
    /// Allow the active window to check its own layout limits before
    /// committing a remote passage to the local progress store.
    pub fn restore_target(&self) -> Option<ReadingPosition> {
        match self.action {
            Automatic::Restore(target) => Some(target),
            _ => None,
        }
    }
    pub fn pending(&self) -> bool {
        self.action == Automatic::Retry
    }
    pub fn expect_close(&mut self, position: ReadingPosition) {
        self.closing = Some(position);
    }

    /// UI thread. Recheck file identities and bounded records, never decode
    /// the EPUB here. The caller also checks its own window generation.
    pub fn activate(&mut self) -> Result<Option<ReadingPosition>, Failure> {
        self.activate_at(self.opening_position())
    }

    /// A late comparison may establish an agreement for a guarded close,
    /// never restore over a turn. A saved passage at opening must match the
    /// initial view, and the final passage must be persisted at activation.
    pub fn moved(
        &mut self,
        opened: ReadingPosition,
        current: ReadingPosition,
    ) -> Result<(), Failure> {
        if self.restore_target().is_some() || self.opening_position().is_some_and(|at| at != opened)
        {
            return Err(Conflict);
        }
        self.activate_at(Some(current))?;
        Ok(())
    }

    fn activate_at(
        &mut self,
        expected: Option<ReadingPosition>,
    ) -> Result<Option<ReadingPosition>, Failure> {
        let s = &self.snapshot;
        self.baseline.check()?;
        if self.active
            || s.epub.check_identity(&s.epub.file.borrow()).is_err()
            || canonical(&s.progress_dirs, s.book)?.map(|(p, _)| p) != expected
        {
            return Err(Conflict);
        }
        let target = match self.action {
            Automatic::Restore(target) => {
                let mut store = s.progress_dirs.open_store();
                store
                    .save_if_unchanged(s.book, expected, target)
                    .map_err(|error| match error.kind() {
                        std::io::ErrorKind::AlreadyExists => Conflict,
                        _ => Unavailable,
                    })?;
                if store.load(s.book).map_err(|_| Unavailable)? != Some(target) {
                    return Err(Conflict);
                }
                Some(target)
            }
            _ => None,
        };
        // A pending send retains the old agreement until confirmed on the
        // server. Never lose the signal by recording the local edit as synced.
        if !self.pending() {
            let result = self
                .baseline
                .remember(target.or(self.opening_position()), self.remote.as_ref());
            // Once a restore was committed, the UI must show its passage even
            // if a secondary marker write failed. The next pull re-establishes it.
            if target.is_none() {
                result?;
            }
        }
        self.active = true;
        Ok(target)
    }

    pub fn finish(&mut self, account: &Account, cancel: &Cancellation) -> Result<(), Failure> {
        self.finish_with(account, cancel, sender(account, cancel)?)
    }

    fn finish_with(
        &mut self,
        account: &Account,
        cancel: &Cancellation,
        sender: impl Sender,
    ) -> Result<(), Failure> {
        let opened = &self.snapshot;
        let book = opened.book;
        if !self.active || cancel.check().is_err() {
            return Err(Conflict);
        }
        self.check_account(account)?;
        self.baseline.check()?;
        let start = match self.action {
            Automatic::Restore(p) => Some(p),
            _ => self.opening_position(),
        };
        let current = canonical(&opened.progress_dirs, book)?;
        let position = current.map(|(p, _)| p);
        if let Some(expected) = self.closing
            && Some(expected) != position
            && !(position.is_none() && start.is_none() && expected == opened.local.position)
        {
            return Err(Conflict);
        }
        if !self.pending() && position == start {
            return Ok(());
        }
        let (saved, modified) = current.ok_or(Conflict)?;
        if modified == 0 && account.service == Service::BookOrbit {
            return Err(Unavailable);
        }
        // Reopen the same immutable book with the close worker's cancellation
        // token. Check all bytes in addition to the sparse KOReader digest.
        self.snapshot.epub.cancel = cancel.clone();
        let opened = &self.snapshot;
        if !opened.epub.unchanged() {
            return Err(Conflict);
        }
        let mut snapshot = DesktopSnapshot::open(
            &opened.epub.path,
            opened.progress_dirs.clone(),
            cancel.clone(),
        )
        .map_err(|_| Unavailable)?;
        if snapshot.book != book
            || snapshot.epub.stamp != opened.epub.stamp
            || snapshot.local.document != opened.local.document
            || snapshot.expected_saved != Some(saved)
        {
            return Err(Conflict);
        }
        // An offline retry must retain the reading event time, not "now".
        snapshot.local.modified = modified;
        let mut client = connect(sender, account, &snapshot, &self.baseline, cancel, false)?;
        let preview = pull(&mut client, &snapshot)?;
        if preview.remote() != self.remote.as_ref() {
            if let Some(pointer) = &self.attempted
                && preview.remote().is_some_and(|remote| {
                    remote.progress.as_ref() == Some(pointer)
                        && remote.device_id.as_ref() == Some(&self.device)
                })
                && exact(preview.incoming())?.position == saved
                && snapshot.unchanged()
            {
                let remote = preview.remote().map(copy_revision);
                drop(client);
                return self.baseline.remember(Some(saved), remote.as_ref());
            }
            return Err(Conflict);
        }
        if self.acknowledged {
            return Err(Conflict);
        }
        if preview.remote().is_some() {
            let incoming = exact(preview.incoming())?;
            if incoming.position == saved {
                drop(client);
                return self.baseline.remember(Some(saved), self.remote.as_ref());
            }
        }
        self.attempted = Some(exact(preview.outgoing())?.pointer.clone());
        if !matches!(
            preview.decide(&snapshot.local, Decision::PushLocal)?,
            Outcome::Acknowledged { .. }
        ) {
            return Err(Conflict);
        }
        self.acknowledged = true;
        let verified = pull(&mut client, &snapshot)?;
        if verified.remote().and_then(|r| r.progress.as_ref()) != self.attempted.as_ref()
            || exact(verified.incoming())?.position != saved
            || !snapshot.unchanged()
        {
            return Err(Conflict);
        }
        let remote = verified.remote().map(copy_revision);
        drop(client);
        self.baseline.remember(Some(saved), remote.as_ref())
    }
}

#[cfg(test)]
mod tests;
