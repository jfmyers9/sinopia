//! Opt-in BookOrbit sync around one native desktop reading session.
use super::{HELP, session::automatic, transport};
use sinopia::networking::Cancellation;
use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
};

const BUILD: &str = "Cannot start the desktop reader. Build both programs with cargo build --locked -p sinopia --bin sinopia --example sync";
const REVIEW: &str = "Review progress with sync bookorbit ORIGIN EPUB STATE_DIR before retrying.";

// Cargo places examples in a subdirectory of the profile containing the
// native binary. A packaged pair can also live side by side. Never use PATH.
fn reader_path(sync: &Path) -> Option<PathBuf> {
    let mut dir = sync.parent()?;
    if dir.ends_with("examples") {
        dir = dir.parent()?;
    }
    let reader = dir.join(format!("sinopia{}", env::consts::EXE_SUFFIX));
    reader.is_file().then_some(reader)
}

fn configure(mut reader: Command, epub: &Path, state: &Path) -> Command {
    reader
        .arg("--epub")
        .arg(epub)
        // This command already owns the sync session and its baseline.
        .env("SINOPIA_EXTERNAL_SYNC", "1")
        .env("SINOPIA_PROGRESS_DIR", state);
    for name in [
        "SINOPIA_SYNC_USER",
        "SINOPIA_SYNC_PASSWORD",
        "SINOPIA_SYNC_DEVICE_ID",
        "SINOPIA_SYNC_MODIFIED",
        "SINOPIA_OPDS_USER",
        "SINOPIA_OPDS_PASSWORD",
    ] {
        reader.env_remove(name);
    }
    reader
}

pub(super) fn read(args: &[OsString]) -> Result<(), String> {
    let [service, origin, epub, state] = args else {
        return Err(HELP.into());
    };
    if service != "bookorbit"
        || args
            .iter()
            .any(|arg| arg.is_empty() || arg == "--read" || arg == "--tailscale" || arg == "--fat")
    {
        return Err(HELP.into());
    }
    let origin = origin.to_str().ok_or(HELP)?;
    // Validate before accessing the account, even on an offline launch.
    transport::sender(
        origin,
        transport::Network::Standard,
        Cancellation::default(),
    )
    .map_err(|_| "Use a bare HTTPS origin or a literal loopback HTTP origin with a port.")?;
    let executable = env::current_exe().map_err(|_| BUILD)?;
    let reader = reader_path(&executable).ok_or(BUILD)?;
    let epub = Path::new(epub);
    let state = Path::new(state);
    let user = env::var("SINOPIA_SYNC_USER").unwrap_or_default();
    let password = env::var("SINOPIA_SYNC_PASSWORD").unwrap_or_default();
    let device = env::var("SINOPIA_SYNC_DEVICE_ID").unwrap_or_else(|_| "sinopia-desktop".into());
    let account = automatic::Account {
        origin,
        user: &user,
        password: &password,
        device: &device,
    };
    let opening = if user.is_empty() || password.is_empty() {
        Err("Set SINOPIA_SYNC_USER and SINOPIA_SYNC_PASSWORD for BookOrbit.".into())
    } else {
        automatic::open(&account, epub, state, false, Cancellation::default())
    };
    let command = configure(Command::new(reader), epub, state);
    run_session(command, opening, |session| {
        automatic::close(session, &account, Cancellation::default())
    })
}

fn run_session<T>(
    mut reader: Command,
    opening: Result<(T, String), String>,
    close: impl FnOnce(T) -> Result<String, String>,
) -> Result<(), String> {
    let session = match opening {
        Ok((session, message)) => {
            eprintln!("{message}");
            Some(session)
        }
        Err(message) => {
            eprintln!("{message} Reading locally without upload. {REVIEW}");
            None
        }
    };
    if !reader.status().map_err(|_| BUILD)?.success() {
        return Err("Reader exited unsuccessfully. No progress uploaded.".into());
    }
    if let Some(session) = session {
        let message = close(session).map_err(|message| format!("{message} {REVIEW}"))?;
        eprintln!("{message}");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
