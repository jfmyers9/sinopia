//! Manual, single-writer KOSync review. See docs/sync.md.
mod local;
mod review;
mod transport;

use sinopia::networking::Cancellation;
use sinopia_kosync::{
    Client, Decision, Error, Evidence, Outcome, Passages, Request, Response, RestoreError, Sender,
    Service, TransportError, verified_passages,
};
use sinopia_storage::FileProgressStore;
use std::{
    env,
    ffi::OsString,
    fs::File,
    io::{self, Write},
    path::Path,
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

const HELP: &str =
    "Usage: sync [--tailscale] (kosync|bookorbit) ORIGIN EPUB STATE_DIR [MAP.tsv] [--fat]
With --tailscale use https://machine.tailnet.ts.net[:port] without a trailing slash.
Close the reader first. STATE_DIR must contain the book's .position file.
Use --fat on a mounted ESP32 card. Without a client-verified map, review only.
Set SINOPIA_SYNC_USER and SINOPIA_SYNC_PASSWORD in the environment.
Push also requires SINOPIA_SYNC_DEVICE_ID and, for BookOrbit,
SINOPIA_SYNC_MODIFIED (reading event time in Unix seconds). See docs/sync.md.";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

// A confirmation GET can take seconds. Check the local files again after
// receipt and immediately before dispatching a PUT. As with the protocol's
// GET/PUT pair, the host must still serialize other writers.
struct Guarded<'a, S> {
    inner: S,
    snapshot: &'a local::Snapshot,
}

impl<S: Sender> Sender for Guarded<'_, S> {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        if request.method == "PUT" && !self.snapshot.unchanged() {
            return Err(TransportError::Cancelled);
        }
        let check = request.method == "GET" && request.url.contains("/syncs/progress/");
        let response = self.inner.send(request)?;
        if check && !self.snapshot.unchanged() {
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
        Error::ReviewOnly => "No verified mapping for that action.".into(),
        Error::Http(status) => {
            format!("Sync returned HTTP {status}. Check progress before retrying.")
        }
        other => format!("Sync failed ({other:?}). Check progress before retrying."),
    }
}

fn event_time() -> Result<u64, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    match env::var("SINOPIA_SYNC_MODIFIED") {
        Err(env::VarError::NotPresent) => Ok(0),
        value => value
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|t| (1..=now).contains(t))
            .ok_or_else(|| {
                "Use a past reading event in Unix seconds for SINOPIA_SYNC_MODIFIED.".into()
            }),
    }
}

fn passages(path: Option<&Path>, snapshot: &local::Snapshot) -> Result<Passages, String> {
    let Some(path) = path else {
        return Ok(Passages {
            document: snapshot.local.document.clone(),
            entries: Vec::new(),
        });
    };
    if !path.is_file() {
        return Err("Expected a regular passage map file.".into());
    }
    let file = File::open(path).map_err(|_| "Cannot open the passage map.")?;
    verified_passages(file, &snapshot.epub).map_err(|e| format!("Invalid passage map ({e})."))
}

struct Options<'a> {
    network: transport::Network,
    service: Service,
    origin: &'a str,
    epub: &'a Path,
    state: &'a Path,
    map: Option<&'a Path>,
    fat: bool,
}

fn options(args: &[OsString]) -> Result<Options<'_>, &'static str> {
    let (network, args) = match args {
        [flag, rest @ ..] if flag == "--tailscale" => (transport::Network::Tailscale, rest),
        _ => (transport::Network::Standard, args),
    };
    // Never mistake a misplaced opt-in for a filename and use ordinary HTTP.
    if args.iter().any(|arg| arg == "--tailscale") {
        return Err(HELP);
    }
    let (fat, args) = match args {
        [rest @ .., flag] if flag == "--fat" => (true, rest),
        _ => (false, args),
    };
    let [name, origin, epub, state, rest @ ..] = args else {
        return Err(HELP);
    };
    let service = match name.to_str() {
        Some("kosync") => Service::KoSync,
        Some("bookorbit") => Service::BookOrbit,
        _ => return Err(HELP),
    };
    let map = match rest {
        [] => None,
        [path] => Some(Path::new(path)),
        _ => return Err(HELP),
    };
    Ok(Options {
        network,
        service,
        origin: origin.to_str().ok_or(HELP)?,
        epub: Path::new(epub),
        state: Path::new(state),
        map,
        fat,
    })
}

fn run() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let Options {
        network,
        service,
        origin,
        epub,
        state,
        map,
        fat,
    } = options(&args)?;
    // Reject the raw origin and any client setup failure before reading
    // credentials, opening the EPUB or inspecting reader state.
    let sender = transport::sender(origin, network, Cancellation::default())
        .map_err(|_| match network {
            transport::Network::Tailscale => "Cannot configure Tailscale sync. Use https://machine.tailnet.ts.net[:port] without a path.",
            transport::Network::Standard => "Use a bare HTTPS origin or a literal loopback HTTP origin with a port.",
        })?;
    let modified = event_time()?;
    let device = env::var("SINOPIA_SYNC_DEVICE_ID").unwrap_or_default();
    let snapshot = local::load(epub, state, fat, modified).map_err(|e| {
        format!("Cannot load EPUB or canonical save ({e}). Check STATE_DIR and Sync info.")
    })?;
    let passages = passages(map, &snapshot)?;
    let push_ready = !device.trim().is_empty() && (service != Service::BookOrbit || modified != 0);

    // The wire client builds fixed routes against this internal origin.
    // Only transport::sender chooses the actual destination.
    let mut client = Client::loopback(
        Guarded {
            inner: sender,
            snapshot: &snapshot,
        },
        1,
        service,
        &env::var("SINOPIA_SYNC_USER").map_err(|_| HELP)?,
        &env::var("SINOPIA_SYNC_PASSWORD").map_err(|_| HELP)?,
        "Sinopia",
        if device.is_empty() { "review" } else { &device },
    )
    .map_err(failure)?;
    client.authorize().map_err(failure)?;
    let preview = client.pull(&snapshot.local, &passages).map_err(failure)?;
    let mut input = io::stdin().lock();
    let mut out = io::stdout().lock();
    writeln!(out, "Book {}", snapshot.book).map_err(|_| "Cannot display this review.")?;
    let decision = review::choose(&snapshot.local, &preview, push_ready, &mut input, &mut out)
        .map_err(|_| "Review cancelled. No changes made.")?;
    if decision == Decision::KeepLocal {
        return Ok(());
    }
    if !snapshot.unchanged() {
        return Err(failure(Error::Changed));
    }
    if decision == Decision::PushLocal {
        if !push_ready {
            return Err("Push requires SINOPIA_SYNC_DEVICE_ID and BookOrbit also needs SINOPIA_SYNC_MODIFIED. No changes made.".into());
        }
        if !preview
            .outgoing()
            .is_some_and(|p| p.evidence == Evidence::ClientVerified)
        {
            return Err(failure(Error::ReviewOnly));
        }
        if let Outcome::Acknowledged { timestamp } =
            preview.decide(&snapshot.local, decision).map_err(failure)?
        {
            println!(
                "Server acknowledged the push at {timestamp}. Review again to verify the saved position."
            );
        }
        return Ok(());
    }

    let mut store = if fat {
        FileProgressStore::on_fat(state)
    } else {
        FileProgressStore::new(state)
    };
    let undo = preview
        .apply_remote(&snapshot.local, snapshot.book, &snapshot.epub, &mut store)
        .map_err(|error| match error {
            RestoreError::Review(error) => failure(error),
            _ => "Cannot restore this passage. Check the local save before retrying.".into(),
        })?;
    if let Some(token) = undo {
        writeln!(out, "Saved the remote position locally.").map_err(|_| "Position saved.")?;
        if review::undo(&mut input, &mut out).map_err(|_| "Position saved. No undo performed.")? {
            let current = local::load(epub, state, fat, modified)
                .map_err(|_| "Cannot verify the new position. Undo cancelled.")?;
            if current.epub != snapshot.epub || !current.unchanged() {
                return Err(failure(Error::Changed));
            }
            token
                .undo(current.local.position, &current.epub, &mut store)
                .map_err(|_| "Undo failed. Check the local save.")?;
            println!("Restored your previous position.");
        }
    }
    Ok(())
}
