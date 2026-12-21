//! Opt-in BookOrbit sync for one book. Open before starting a single writer.
//! Consume the token only after a successful, flushed close. Dropping it on
//! failure releases the lock without sending anything. No queued retries.
#[path = "automatic/baseline.rs"]
mod baseline;
#[path = "automatic/fresh.rs"]
mod fresh;

use super::{authorize, failure, local, transport};
use baseline::Baseline;
use fresh::Input;
use sinopia::networking::Cancellation;
use sinopia_core::{BookId, ProgressStore, ReadingPosition};
use sinopia_kosync::{
    Decision, Document, Evidence, Outcome, Passage, Remote, Request, Response, Sender, Service,
    TransportError,
};
use sinopia_storage::FileProgressStore;
use std::{
    hash::{DefaultHasher, Hasher},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const LOCAL: &str = "Cannot verify local progress. Check the book and save before syncing.";
const CHANGED: &str = "Book or progress changed. Review progress before syncing.";
const REVIEW: &str = "Review progress. Automatic sync requires an exact, unambiguous passage.";

pub struct Account<'a> {
    pub origin: &'a str,
    pub user: &'a str,
    pub password: &'a str,
    pub device: &'a str,
}

pub struct Session {
    epub: PathBuf,
    state: PathBuf,
    fat: bool,
    book: BookId,
    document: Document,
    content: u64,
    position: ReadingPosition,
    saved: bool,
    remote: Option<Remote>,
    baseline: Baseline,
}

// KOReader samples the EPUB. Also check *all* bytes across this opening,
// without retaining the book during reading. Never persist this process hash.
fn content(bytes: &[u8]) -> u64 {
    let mut hash = DefaultHasher::new();
    hash.write(bytes);
    hash.finish()
}

fn exact(passage: Option<&Passage>) -> Result<&Passage, String> {
    passage
        .filter(|p| matches!(p.evidence, Evidence::EpubDerived | Evidence::ClientVerified))
        .ok_or_else(|| REVIEW.to_owned())
}

fn revision(remote: &Remote) -> Remote {
    Remote {
        document: remote.document.clone(),
        percentage: remote.percentage,
        progress: remote.progress.clone(),
        device: remote.device.clone(),
        device_id: remote.device_id.clone(),
        timestamp: remote.timestamp,
    }
}

fn sender(account: &Account<'_>, cancel: &Cancellation) -> Result<impl Sender + use<>, String> {
    cancel.check().map_err(|_| CHANGED)?;
    if account.device.trim().is_empty() {
        return Err("Set a stable sync device ID.".into());
    }
    transport::sender(account.origin, transport::Network::Standard, cancel.clone())
        .map_err(|_| "Check the BookOrbit server address.".into())
}

pub fn open(
    account: &Account<'_>,
    epub: &Path,
    state: &Path,
    fat: bool,
    cancel: Cancellation,
) -> Result<(Session, String), String> {
    let sender = sender(account, &cancel)?;
    let input = Input::load(epub, state, fat)?;
    let (book, bytes, local) = input.parts();
    let mut client = authorize(
        sender,
        Service::BookOrbit,
        (account.user, account.password),
        account.device,
    )
    .map_err(failure)?;
    let mut baseline = Baseline::acquire(state, account, book, &local.document)?;
    let preview = client.pull_epub(local, bytes).map_err(failure)?;
    let remote = preview.remote().map(revision);
    let incoming = remote
        .as_ref()
        .map(|_| exact(preview.incoming()).map(|p| p.position))
        .transpose()?;
    let saved = matches!(input, Input::Saved(_));
    let restore = match incoming {
        None if baseline.known() => return Err(CHANGED.into()), // remote deleted
        None => false,
        Some(target) if saved && local.position == target => false,
        Some(_) if saved && baseline.matches(local.position) => true,
        Some(_) if !saved && !baseline.known() => true,
        Some(_) => return Err(CHANGED.into()),
    };
    if restore {
        // Check the entire revision, including a same-position timestamp
        // change. Even a fresh install restoring byte zero needs this GET.
        let fresh = client.pull_epub(local, bytes).map_err(failure)?;
        if fresh.remote() != remote.as_ref() || Some(exact(fresh.incoming())?.position) != incoming
        {
            return Err(CHANGED.into());
        }
    }
    if !input.unchanged(epub, state) || !baseline.unchanged() || cancel.check().is_err() {
        return Err(CHANGED.into());
    }
    if let Some(target) = incoming {
        if restore {
            let mut store = if fat {
                FileProgressStore::on_fat(state)
            } else {
                FileProgressStore::new(state)
            };
            if store.load(book).map_err(|_| LOCAL)? != saved.then_some(local.position) {
                return Err(CHANGED.into());
            }
            store.save(book, target).map_err(|_| LOCAL)?;
            if store.load(book).map_err(|_| LOCAL)? != Some(target) {
                return Err(LOCAL.into());
            }
        }
        baseline.remember(target)?;
    }
    let session = Session {
        epub: epub.to_owned(),
        state: state.to_owned(),
        fat,
        book,
        document: local.document.clone(),
        content: content(bytes),
        position: incoming.unwrap_or(local.position),
        saved: saved || restore,
        remote,
        baseline,
    };
    Ok((
        session,
        if restore {
            "Restored BookOrbit progress."
        } else {
            "BookOrbit sync ready."
        }
        .into(),
    ))
}

// A GET can take seconds. Guard the actual dispatch as well as the preview.
// The service has no conditional PUT, so a final cross-host race remains.
struct Guard<'a, S> {
    sender: S,
    snapshot: &'a local::Snapshot,
    baseline: &'a Baseline,
}

impl<S: Sender> Sender for Guard<'_, S> {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        if request.method == "PUT" && (!self.snapshot.unchanged() || !self.baseline.unchanged()) {
            return Err(TransportError::Cancelled);
        }
        self.sender.send(request)
    }
}

pub fn close(
    session: Session,
    account: &Account<'_>,
    cancel: Cancellation,
) -> Result<String, String> {
    // Capture the successful close event before any I/O. This time belongs
    // only to a position changed during this opening, never to an old save.
    finish(session, account, cancel, SystemTime::now())
}

fn finish(
    mut session: Session,
    account: &Account<'_>,
    cancel: Cancellation,
    closed: SystemTime,
) -> Result<String, String> {
    session
        .baseline
        .check_account(account, session.book, &session.document)?;
    let input = Input::load(&session.epub, &session.state, session.fat)?;
    let (book, bytes, local) = input.parts();
    if book != session.book
        || local.document != session.document
        || content(bytes) != session.content
        || (session.saved && !matches!(input, Input::Saved(_)))
    {
        return Err(CHANGED.into());
    }
    if local.position == session.position {
        return Ok("Progress unchanged.".into());
    }
    let Input::Saved(mut snapshot) = input else {
        return Err(CHANGED.into());
    };
    snapshot.local.modified = closed
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
        .filter(|t| *t > 0)
        .ok_or(REVIEW)?;
    let guard = Guard {
        sender: sender(account, &cancel)?,
        snapshot: &snapshot,
        baseline: &session.baseline,
    };
    let mut client = authorize(
        guard,
        Service::BookOrbit,
        (account.user, account.password),
        account.device,
    )
    .map_err(failure)?;
    let local = &snapshot.local;
    let preview = client.pull_epub(local, &snapshot.epub).map_err(failure)?;
    if preview.remote() != session.remote.as_ref() {
        return Err(CHANGED.into());
    }
    if preview.remote().is_some() {
        exact(preview.incoming())?;
    }
    let pointer = exact(preview.outgoing())?.pointer.clone();
    // decide performs a second fresh GET and compares all fields before PUT.
    if !matches!(
        preview
            .decide(local, Decision::PushLocal)
            .map_err(failure)?,
        Outcome::Acknowledged { .. }
    ) {
        return Err(REVIEW.into());
    }
    let verified = client.pull_epub(local, &snapshot.epub).map_err(failure)?;
    if verified.remote().and_then(|r| r.progress.as_deref()) != Some(&pointer)
        || exact(verified.incoming())?.position != local.position
        || !snapshot.unchanged()
        || cancel.check().is_err()
    {
        return Err(CHANGED.into());
    }
    session.baseline.remember(local.position)?;
    Ok("BookOrbit progress synced.".into())
}

#[cfg(test)]
#[path = "automatic/tests.rs"]
mod tests;
