//! One guarded transaction shared by the terminal and device simulator.
use sinopia::networking::Cancellation;
use sinopia_kosync::{
    Client, Decision, Error, Local, Outcome, Preview, Request, Response, RestoreError, Sender,
    Service, TransportError,
};
use sinopia_reader::sync::manual::{Choice, Request as Change, Review, Upload};
use std::{
    env::VarError,
    io,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[path = "automatic.rs"]
#[allow(dead_code)]
pub mod automatic;
#[path = "local.rs"]
pub mod local;
#[path = "transport.rs"]
pub mod transport;

pub struct Options<'a> {
    pub network: transport::Network,
    pub service: Service,
    pub origin: &'a str,
    pub epub: &'a Path,
    pub state: &'a Path,
    pub map: Option<&'a Path>,
    pub fat: bool,
}

pub enum Completion {
    Kept,
    Pushed(u64),
    Saved,
    Undone,
}

pub enum Failure {
    Message(String),
    MissingCredentials,
    Load(io::Error),
    Display(io::Error),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::Message(message)
    }
}

pub trait Prompts {
    /// Only an interactive surface offering a separate, confirmed "set now"
    /// action can create a new reading event from an untimed local save.
    fn set_now(&self) -> bool {
        false
    }

    fn choose(
        &mut self,
        snapshot: &local::Manual,
        preview: &Preview<'_, impl Sender>,
        review: &Review,
    ) -> io::Result<Choice>;
    fn undo(&mut self) -> io::Result<bool>;
}

// Translate the host-owned snapshot once. The same portable review drives
// both prompts and validates their response before protocol confirmation.
pub fn manual(local: &Local, preview: &Preview<'_, impl Sender>, upload: Upload) -> Review {
    Review::new(
        preview.relation(),
        preview.incoming().map(|p| p.evidence),
        preview.outgoing().map(|p| p.evidence),
        local.modified,
        preview.remote().and_then(|r| r.timestamp),
        upload,
    )
}

// A confirmation GET can take seconds. Check the local files again after
// receipt and immediately before dispatching a PUT. As with the protocol's
// GET/PUT pair, the host must still serialize other writers.
struct Guarded<'a, S> {
    inner: S,
    snapshot: &'a local::Manual,
    cancel: &'a Cancellation,
}

impl<S: Sender> Sender for Guarded<'_, S> {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        if self.cancel.check().is_err() || request.method == "PUT" && !self.snapshot.unchanged() {
            return Err(TransportError::Cancelled);
        }
        let check = request.method == "GET" && request.url.contains("/syncs/progress/");
        let response = self.inner.send(request)?;
        if check && (!self.snapshot.unchanged() || self.cancel.check().is_err()) {
            return Err(TransportError::Cancelled);
        }
        Ok(response)
    }
}

fn failure(error: Error) -> String {
    match error {
        Error::Credentials => "Check the sync username and password.".into(),
        Error::Transport(TransportError::Cancelled) | Error::Changed => {
            "Review cancelled or progress changed. Start a fresh review.".into()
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

fn event_time(value: Result<String, VarError>) -> Result<u64, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    match value {
        Err(VarError::NotPresent) => Ok(0),
        value => value
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|t| (1..=now).contains(t))
            .ok_or_else(|| {
                "Use a past reading event in Unix seconds for SINOPIA_SYNC_MODIFIED.".into()
            }),
    }
}

/// Only the pinned transport chooses the destination. The wire client builds
/// fixed routes against an internal origin. Sign-in alone never reads progress.
pub fn authorize<S: Sender>(
    sender: S,
    service: Service,
    (user, password): (&str, &str),
    device: &str,
) -> Result<Client<S>, Error> {
    let mut client = Client::loopback(
        sender,
        1,
        service,
        user,
        password,
        "Sinopia",
        if device.is_empty() { "review" } else { device },
    )?;
    client.authorize()?;
    Ok(client)
}

pub fn run(
    options: Options<'_>,
    cancel: Cancellation,
    var: impl Fn(&str) -> Result<String, VarError>,
    prompts: &mut impl Prompts,
) -> Result<Completion, Failure> {
    let Options {
        network,
        service,
        origin,
        epub,
        state,
        map,
        fat,
    } = options;
    // Reject the raw origin and any client setup failure before reading
    // credentials, opening the EPUB or inspecting reader state.
    let sender = transport::sender(origin, network, cancel.clone())
        .map_err(|_| match network {
            transport::Network::Tailscale => "Cannot configure Tailscale sync. Use https://machine.tailnet.ts.net[:port] without a path.",
            transport::Network::Standard => "Use a bare HTTPS origin or a literal loopback HTTP origin with a port.",
        }.to_owned())?;
    let modified = event_time(var("SINOPIA_SYNC_MODIFIED"))?;
    let device = var("SINOPIA_SYNC_DEVICE_ID").unwrap_or_default();
    let cancelled = || cancel.check().is_err();
    let cancellation = || Failure::Message(failure(Error::Transport(TransportError::Cancelled)));
    let mut snapshot =
        local::Manual::open(epub, state, fat, modified, cancel.clone()).map_err(|e| {
            if cancelled() {
                cancellation()
            } else {
                Failure::Load(e)
            }
        })?;
    let passages = snapshot.passages(map).map_err(|e| {
        if cancelled() {
            cancellation()
        } else {
            e.into()
        }
    })?;
    if !snapshot.unchanged() {
        return Err(failure(Error::Changed).into());
    }
    let upload = match service {
        _ if device.trim().is_empty() => Upload::NoDevice,
        Service::KoSync => Upload::KoSync,
        Service::BookOrbit if prompts.set_now() && map.is_none() => Upload::SetBookOrbitNow,
        Service::BookOrbit => Upload::BookOrbit,
    };

    let mut client = authorize(
        Guarded {
            inner: sender,
            snapshot: &snapshot,
            cancel: &cancel,
        },
        service,
        (
            &var("SINOPIA_SYNC_USER").map_err(|_| Failure::MissingCredentials)?,
            &var("SINOPIA_SYNC_PASSWORD").map_err(|_| Failure::MissingCredentials)?,
        ),
        &device,
    )
    .map_err(failure)?;
    let preview = if map.is_some() {
        client.pull(&snapshot.local, &passages)
    } else {
        client.pull_epub_at(
            &snapshot.local,
            &snapshot.epub,
            snapshot.limits(),
            cancelled,
        )
    }
    .map_err(failure)?;
    let review = manual(&snapshot.local, &preview, upload);
    if cancelled() {
        return Ok(Completion::Kept);
    }
    let choice = prompts
        .choose(&snapshot, &preview, &review)
        .map_err(Failure::Display)?;
    let Some(change) = review
        .confirm(choice, cancelled, || snapshot.unchanged())
        .map_err(|blocked| failure(blocked.into()))?
    else {
        return Ok(Completion::Kept);
    };
    if matches!(change, Change::Push | Change::PublishNow) {
        let outcome = if change == Change::PublishNow {
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| Failure::Message("Check the device clock.".into()))?
                .as_secs();
            preview.publish_now(&snapshot.local, timestamp)
        } else {
            preview.decide(&snapshot.local, Decision::PushLocal)
        };
        return match outcome.map_err(failure)? {
            Outcome::Acknowledged { timestamp } => Ok(Completion::Pushed(timestamp)),
            _ => Err(failure(Error::ReviewOnly).into()),
        };
    }

    let target = preview
        .incoming()
        .ok_or(Error::ReviewOnly)
        .map_err(failure)?
        .position;
    let undo = preview
        .apply_remote_at(
            &snapshot.local,
            snapshot.book,
            &snapshot.epub,
            snapshot.limits(),
            cancelled,
            &mut snapshot.progress(),
        )
        .map_err(|error| match error {
            RestoreError::Review(error) => failure(error),
            _ => "Cannot restore this passage. Check the local save before retrying.".into(),
        })?;
    let Some(token) = undo else {
        return Ok(Completion::Kept);
    };
    snapshot
        .pin_restored(target)
        .map_err(|_| "Cannot verify the new position. Undo cancelled.".to_owned())?;
    if cancelled() || !prompts.undo().map_err(Failure::Display)? || cancelled() {
        return Ok(Completion::Saved);
    }
    if !snapshot.unchanged() {
        return Err(failure(Error::Changed).into());
    }
    token
        .undo_at(
            target,
            &snapshot.epub,
            snapshot.limits(),
            cancelled,
            &mut snapshot.progress(),
        )
        .map_err(|_| "Undo failed. Check the local save.".to_owned())?;
    Ok(Completion::Undone)
}
