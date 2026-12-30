use super::{fbink, touch};

use sinopia_core::PixelFormat;
use sinopia_kindle::{PW5, PW6, filesystem::Library};
use sinopia_reader::Limits;
use std::{
    cell::Cell,
    env, fs,
    io::{self, Error, ErrorKind},
    path::{Path, PathBuf},
    time::Duration,
};

pub fn run() -> io::Result<()> {
    let usage = || {
        Error::new(
            ErrorKind::InvalidInput,
            "expected pw5|pw6 BOOKS STATE FBINK INPUT or --check-pw5|--run-pw5 FBINK",
        )
    };
    let mut args = env::args_os().skip(1);
    let profile = match args.next().as_deref().and_then(|s| s.to_str()) {
        Some(mode @ ("--check-pw5" | "--run-pw5")) => {
            let fbink = PathBuf::from(args.next().ok_or_else(usage)?);
            if !fbink.is_absolute() || args.next().is_some() {
                return Err(usage());
            }
            return super::pw5::run(&fbink, mode == "--check-pw5");
        }
        Some("pw5") => PW5,
        Some("pw6") => PW6,
        _ => return Err(usage()),
    };
    let books = PathBuf::from(args.next().ok_or_else(usage)?);
    let state = PathBuf::from(args.next().ok_or_else(usage)?);
    let fbink = PathBuf::from(args.next().ok_or_else(usage)?);
    let input = PathBuf::from(args.next().ok_or_else(usage)?);
    if args.next().is_some() || !fbink.is_absolute() {
        return Err(usage());
    }

    // No state writes or drawing until both interfaces are available.
    let refreshed = Cell::new(Duration::ZERO);
    let panel = fbink::Panel::open(&fbink, profile, &refreshed, None)?;
    read(
        profile,
        &books,
        &state,
        panel,
        fs::File::open(input)?,
        &refreshed,
    )
}

pub(super) fn read(
    profile: sinopia_kindle::Profile,
    books: &Path,
    state: &Path,
    mut panel: fbink::Panel<'_>,
    input: fs::File,
    refreshed: &Cell<Duration>,
) -> io::Result<()> {
    let mut events = touch::Input::open(input, profile, refreshed, panel.direct())?;
    let limits = Limits {
        format: PixelFormat::Gray8,
        frame_bytes: usize::from(profile.width) * usize::from(profile.height),
        ..Limits::embedded()
    };
    fs::create_dir_all(state)?;
    let mut library = Library::open(books, state)?;
    library.enable_touch_ui();
    #[cfg(feature = "bookorbit")]
    if panel.direct() {
        let private = cfg!(all(target_arch = "arm", target_os = "linux"))
            .then(|| PathBuf::from("/var/local/sinopia"));
        library.enable_bookorbit(books, private, events.notifier());
    }
    #[cfg(all(target_os = "linux", target_arch = "arm"))]
    library.set_shelf_status(status);
    let mut failure = None;
    let gestures = std::iter::from_fn(|| match events.receive() {
        Ok(input) => input,
        Err(e) => {
            failure = Some(e);
            None
        }
    });
    library
        .run_inputs(profile, sinopia_fonts::SERIF, &limits, &mut panel, gestures)
        .map_err(|e| Error::other(format!("Kindle reader failed: {e:?}")))?;
    failure.map_or(Ok(()), Err)
}

// Only sample on shelf redraws. A missing gauge or clock never blocks reading.
#[cfg(all(target_os = "linux", target_arch = "arm"))]
fn status() -> String {
    let time = std::process::Command::new("/bin/date")
        .arg("+%H:%M")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok());
    let charge = ["bd71827_bat", "battery", "bq27541"]
        .iter()
        .find_map(|name| {
            fs::read_to_string(format!("/sys/class/power_supply/{name}/capacity"))
                .ok()?
                .trim()
                .parse::<u8>()
                .ok()
                .filter(|n| *n <= 100)
        });
    let mut label = time.as_deref().unwrap_or("").trim().to_owned();
    if let Some(n) = charge {
        if !label.is_empty() {
            label.push_str("    ·    ");
        }
        label.push_str(&format!("Battery {n}%"));
    }
    label
}
