//! BookOrbit review for a stopped, single-writer simulator card.
//! The menu owner confirms each choice. Reviews propagate display failures.
//! Sign-in checks return errors safe for the setup menu.
#[path = "../../sync/session.rs"]
pub(super) mod session;
#[cfg(test)]
mod tests;

use session::{Completion, Failure, Options, Prompts, local::Snapshot, transport::Network};
use sinopia::networking::Cancellation;
use sinopia_core::ReadingPosition;
use sinopia_kosync::{
    Decision, Error, Evidence, Preview, Relation, Sender, Service, TransportError,
};
use std::{
    env,
    io::{self, ErrorKind},
    path::Path,
};

pub type Ask<'a> = dyn FnMut(&[String], &[&str]) -> io::Result<usize> + 'a;

/// Check only the KOReader account. No card, map or progress route is involved.
pub fn check(origin: &str, credentials: (&str, &str), cancel: &Cancellation) -> io::Result<()> {
    let sender =
        session::transport::sender(origin, Network::Standard, cancel.clone()).map_err(|_| {
            io::Error::new(
                ErrorKind::InvalidInput,
                "Check the BookOrbit server address.",
            )
        })?;
    session::authorize(sender, Service::BookOrbit, credentials, "")
        .map(|_| ())
        .map_err(|error| {
            let (kind, message) = match error {
                Error::Credentials => (
                    ErrorKind::PermissionDenied,
                    "Check the KOReader username and password.",
                ),
                Error::Transport(TransportError::Cancelled) => {
                    (ErrorKind::Interrupted, "Sign-in check cancelled.")
                }
                Error::Transport(TransportError::Timeout) => {
                    (ErrorKind::TimedOut, "BookOrbit sign-in timed out.")
                }
                Error::Transport(TransportError::Offline) => (
                    ErrorKind::NotConnected,
                    "Could not reach BookOrbit. Check the server address and connection.",
                ),
                _ => (
                    ErrorKind::InvalidData,
                    "BookOrbit could not confirm the KOReader account.",
                ),
            };
            io::Error::new(kind, message)
        })
}

/// Group automatic and manual reading events from this virtual card without
/// sending the local path. This is a device label, never an access token.
pub(super) fn card_id(state: &Path) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut id = DefaultHasher::new();
    state
        .canonicalize()
        .as_deref()
        .unwrap_or(state)
        .hash(&mut id);
    format!("sinopia-{:016x}", id.finish())
}

/// Never import shell credentials or timestamps into an in-app review.
#[allow(
    clippy::too_many_arguments,
    reason = "Simulator review contract plus explicit account"
)]
pub fn review_account(
    origin: &str,
    epub: &Path,
    state: &Path,
    fat: bool,
    map: Option<&Path>,
    cancel: &Cancellation,
    credentials: (&str, &str),
    ask: &mut Ask<'_>,
) -> io::Result<String> {
    let options = bookorbit(origin, epub, state, fat, map);
    let mut menu = Menu {
        ask,
        has_map: map.is_some(),
        set_now: map.is_none(),
    };
    review_with(options, cancel, &mut menu, |key| match key {
        "SINOPIA_SYNC_USER" => Ok(credentials.0.to_owned()),
        "SINOPIA_SYNC_PASSWORD" => Ok(credentials.1.to_owned()),
        "SINOPIA_SYNC_DEVICE_ID" if map.is_none() => Ok(card_id(state)),
        _ => Err(env::VarError::NotPresent),
    })
}

pub fn review(
    origin: &str,
    epub: &Path,
    state: &Path,
    fat: bool,
    map: Option<&Path>,
    cancel: &Cancellation,
    ask: &mut Ask<'_>,
) -> io::Result<String> {
    let options = bookorbit(origin, epub, state, fat, map);
    run(options, cancel, ask, |key| env::var(key))
}

fn bookorbit<'a>(
    origin: &'a str,
    epub: &'a Path,
    state: &'a Path,
    fat: bool,
    map: Option<&'a Path>,
) -> Options<'a> {
    Options {
        network: Network::Standard,
        service: Service::BookOrbit,
        origin,
        epub,
        state,
        map,
        fat,
    }
}

fn run(
    options: Options<'_>,
    cancel: &Cancellation,
    ask: &mut Ask<'_>,
    var: impl Fn(&str) -> Result<String, env::VarError>,
) -> io::Result<String> {
    let mut menu = Menu {
        ask,
        has_map: options.map.is_some(),
        set_now: false,
    };
    review_with(options, cancel, &mut menu, var)
}

fn review_with(
    options: Options<'_>,
    cancel: &Cancellation,
    menu: &mut Menu<'_, '_>,
    var: impl Fn(&str) -> Result<String, env::VarError>,
) -> io::Result<String> {
    let message = match session::run(options, cancel.clone(), var, menu) {
        Ok(Completion::Kept) => "Kept both positions unchanged.".into(),
        Ok(Completion::Saved) => "Saved the remote position locally.".into(),
        Ok(Completion::Undone) => "Restored the previous local position.".into(),
        Ok(Completion::Pushed(time)) => {
            format!("BookOrbit acknowledged the push at {time}. Review again to verify.")
        }
        Err(Failure::Message(message)) => message,
        Err(Failure::Load(error)) => match error.kind() {
            io::ErrorKind::NotFound => "The EPUB or its saved position is missing.".into(),
            _ => "Cannot read this EPUB or its saved position.".into(),
        },
        Err(Failure::MissingCredentials) => {
            "Set SINOPIA_SYNC_USER and SINOPIA_SYNC_PASSWORD.".into()
        }
        Err(Failure::Display(error)) => return Err(error),
    };
    Ok(message)
}

struct Menu<'a, 'b> {
    ask: &'a mut Ask<'b>,
    has_map: bool,
    set_now: bool,
}

// Only show validated numbers and excerpts taken from the local EPUB.
// The server's opaque location and account fields never reach the panel.
fn position(label: &str, fraction: f64, position: Option<ReadingPosition>) -> String {
    let percent = fraction * 100.0;
    match position {
        Some(ReadingPosition {
            chapter: Some(ch), ..
        }) => format!("{label} {percent:.2}%  ·  Chapter {}", ch + 1),
        _ => format!("{label} {percent:.2}%  Unmapped"),
    }
}

impl Prompts for Menu<'_, '_> {
    fn set_now(&self) -> bool {
        self.set_now
    }

    fn choose(
        &mut self,
        snapshot: &Snapshot,
        preview: &Preview<'_, impl Sender>,
        push_ready: bool,
    ) -> io::Result<Decision> {
        let local = &snapshot.local;
        let mut details = vec![
            position("Local", local.whole_book_fraction, Some(local.position)),
            match preview.remote() {
                Some(record) => position(
                    "Remote",
                    record.percentage,
                    preview.incoming().map(|p| p.position),
                ),
                None => "No remote position.".into(),
            },
        ];
        let mapped = session::mapped(preview);
        let approximate = preview
            .incoming()
            .is_some_and(|p| p.evidence == Evidence::Approximate);
        let mut actions = vec![("Keep", Decision::KeepLocal)];
        if mapped.receive {
            let label = if approximate {
                "Jump near this % locally"
            } else {
                "Use remote"
            };
            actions.push((label, Decision::UseRemote));
        }
        if mapped.send && push_ready {
            let label = if self.set_now {
                "Set BookOrbit to local now"
            } else {
                "Push local"
            };
            actions.push((label, Decision::PushLocal));
        }

        let status = match preview.relation() {
            _ if approximate => "Approximate. Check the passage below.",
            Relation::Unmapped => "Review only. Remote is unmapped.",
            Relation::Same => "Both positions match.",
            Relation::Empty if !mapped.send => "Review only. Local is unmapped.",
            Relation::Empty => "Local passage ready.",
            _ if local.modified == 0
                || preview.remote().and_then(|r| r.timestamp).unwrap_or(0) == 0 =>
            {
                "Conflict. Event order unknown."
            }
            Relation::Conflict => "Conflict. Equal event times.",
            Relation::RemoteOlder => "The remote position is older.",
            Relation::RemoteNewer => "The remote position is newer.",
        };
        details.push(status.into());
        if !self.has_map {
            if let Some(outgoing) = preview.outgoing() {
                details.push(format!("Local · {}", outgoing.text));
            }
            if let Some(incoming) = preview.incoming() {
                details.push(format!("Remote · {}", incoming.text));
            }
        }
        if mapped.send && self.set_now {
            details.push("Set now replaces server progress with a new event.".into());
        } else if approximate {
            details.push("Estimated from percentage. Upload disabled.".into());
        } else if mapped.send && !push_ready {
            details.push("Push needs device ID and time.".into());
        } else if mapped.receive && !mapped.send {
            details.push("Cannot send this local passage.".into());
        }
        let labels: Vec<_> = actions.iter().map(|(label, _)| *label).collect();
        let selected = (self.ask)(&details, &labels)?;
        Ok(actions
            .get(selected)
            .map_or(Decision::KeepLocal, |&(_, decision)| decision))
    }

    fn undo(&mut self) -> io::Result<bool> {
        let details = [
            "Remote position saved locally.".into(),
            "Undo restores the previous save.".into(),
        ];
        Ok((self.ask)(&details, &["Keep", "Undo"])? == 1)
    }
}
