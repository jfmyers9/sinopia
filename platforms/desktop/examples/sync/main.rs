//! Manual KOSync review or opt-in BookOrbit desktop reading. See docs/sync.md.
mod desktop;
mod review;
mod session;

use session::{Completion, Failure, Options, local, transport};
use sinopia::networking::Cancellation;
use sinopia_kosync::{Preview, Sender, Service};
use sinopia_reader::sync::manual::{Choice, Review};
use std::{
    env,
    ffi::OsString,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "\
Usage: sync --read bookorbit ORIGIN EPUB STATE_DIR
       sync [--tailscale] (kosync|bookorbit) ORIGIN EPUB STATE_DIR [MAP.tsv] [--fat]

Use a bare HTTPS origin. Set SINOPIA_SYNC_USER and SINOPIA_SYNC_PASSWORD
in the environment. Close other readers using this save before starting.

--read checks BookOrbit before launching the desktop reader and syncs
changed progress after a clean exit. Offline reading keeps progress local.
Set SINOPIA_SYNC_DEVICE_ID to distinguish desktops (default sinopia-desktop).
Build both programs with cargo build --locked -p sinopia --bin sinopia --example sync

Omit --read to review an existing .position file and resolve conflicts.
An optional client-verified TSV supplies passage mappings. Use --fat for a
mounted ESP32 card. Manual push requires SINOPIA_SYNC_DEVICE_ID and, for
BookOrbit, SINOPIA_SYNC_MODIFIED (reading event time in Unix seconds).
With --tailscale use https://machine.tailnet.ts.net[:port] without a trailing slash.
See docs/sync.md.";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn options(args: &[OsString]) -> Result<Options<'_>, &'static str> {
    let (network, args) = match args {
        [flag, rest @ ..] if flag == "--tailscale" => (transport::Network::Tailscale, rest),
        _ => (transport::Network::Standard, args),
    };
    // Never mistake a misplaced opt-in for a filename and use ordinary HTTP.
    if args
        .iter()
        .any(|arg| arg == "--tailscale" || arg == "--read")
    {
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
    if let [flag, rest @ ..] = args.as_slice()
        && flag == "--read"
    {
        return desktop::read(rest);
    }
    let result = session::run(
        options(&args)?,
        Cancellation::default(),
        |key| env::var(key),
        &mut Terminal,
    );
    match result {
        Ok(Completion::Kept | Completion::Saved) => (),
        Ok(Completion::Pushed(timestamp)) => println!(
            "Server acknowledged the push at {timestamp}. Review again to verify the saved position."
        ),
        Ok(Completion::Undone) => println!("Restored your previous position."),
        Err(Failure::MissingCredentials) => return Err(HELP.into()),
        Err(Failure::Load(e)) => {
            return Err(format!(
                "Cannot load EPUB or canonical save ({e}). Check STATE_DIR and Sync info."
            ));
        }
        Err(Failure::Message(message)) => return Err(message),
        Err(Failure::Display(error)) => return Err(error.to_string()),
    }
    Ok(())
}

struct Terminal;

impl session::Prompts for Terminal {
    fn choose(
        &mut self,
        snapshot: &local::Snapshot,
        preview: &Preview<'_, impl Sender>,
        review: &Review,
    ) -> io::Result<Choice> {
        let mut out = io::stdout().lock();
        writeln!(out, "Book {}", snapshot.book)
            .map_err(|_| io::Error::other("Cannot display this review."))?;
        review::choose(
            &snapshot.local,
            preview,
            review,
            &mut io::stdin().lock(),
            &mut out,
        )
        .map_err(|_| io::Error::other("Review cancelled. No changes made."))
    }

    fn undo(&mut self) -> io::Result<bool> {
        let mut out = io::stdout().lock();
        writeln!(out, "Saved the remote position locally.")
            .map_err(|_| io::Error::other("Position saved."))?;
        review::undo(&mut io::stdin().lock(), &mut out)
            .map_err(|_| io::Error::other("Position saved. No undo performed."))
    }
}

#[test]
fn flag_is_opt_in_and_only_allowed_before_the_service() {
    use transport::Network;
    let args = ["kosync", "https://sync.example.org", "book.epub", "state"].map(OsString::from);
    let plain = options(&args).unwrap();
    assert_eq!(plain.network, Network::Standard);
    assert!(!plain.fat && plain.map.is_none());
    for args in [
        "kosync --tailscale https://a.b.ts.net book.epub state",
        "kosync https://a.b.ts.net book.epub state --tailscale",
        "--tailscale --tailscale kosync https://a.b.ts.net book.epub state",
        "--tailscale bookorbit https://a.b.ts.net book.epub state --tailscale --fat",
        "--tailscale unknown https://a.b.ts.net book.epub state",
    ] {
        let args: Vec<_> = args.split_whitespace().map(OsString::from).collect();
        assert!(options(&args).is_err());
    }
    let origin = "https://sync.example.ts.net:8443";
    for (name, service) in [
        ("kosync", Service::KoSync),
        ("bookorbit", Service::BookOrbit),
    ] {
        let args = [
            "--tailscale",
            name,
            origin,
            "book.epub",
            "state",
            "map.tsv",
            "--fat",
        ]
        .map(OsString::from);
        let args = options(&args).unwrap();
        assert_eq!(args.network, Network::Tailscale);
        assert!(args.fat);
        assert_eq!(args.map, Some(Path::new("map.tsv")));
        assert_eq!(args.origin, origin);
        assert!(args.service == service);
    }
}
