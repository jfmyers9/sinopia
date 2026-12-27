//! One explicit USB transfer. No probing by opening candidate ports.
use std::{
    ffi::OsString,
    fs,
    hash::{BuildHasher, RandomState},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

mod font;
mod protocol;
mod serial;
#[cfg(test)]
mod tests;

const USAGE: &str =
    "usage: sinopia (install-font|install-sleep-image|export-diagnostics) FILE [--port DEVICE]";

fn arguments(args: &[OsString]) -> Result<(&Path, Option<&Path>), &'static str> {
    let (file, port) = match args {
        [file] => (file, None),
        [file, flag, port] if flag == "--port" && !port.is_empty() => (file, Some(Path::new(port))),
        _ => return Err(USAGE),
    };
    if file.is_empty() || file.as_encoded_bytes().starts_with(b"-") {
        return Err(USAGE);
    }
    Ok((Path::new(file), port))
}

pub(super) fn run(args: Vec<OsString>, image: bool) -> super::Result<()> {
    let (path, device) = arguments(&args)?;
    let (name, bytes) = if image {
        #[cfg(feature = "window")]
        {
            ("sleep.mono", crate::library::artwork::sleep_image(path)?)
        }
        #[cfg(not(feature = "window"))]
        return Err("Sleep image conversion requires the window feature.".into());
    } else {
        (font::filename(path)?, font::read(path)?)
    };
    let (mut port, tag) = connection(device)?;
    protocol::install(&mut port, tag, name, &bytes, &|| {
        STOP.load(Ordering::Relaxed)
    })
    .map_err(|error| error.message())?;
    drop(port);
    if image {
        println!("Sleep image installed. Choose “Use for sleep” on the reader.");
    } else {
        println!("Font installed. Check the preview on your reader.");
    }
    Ok(())
}

static STOP: AtomicBool = AtomicBool::new(false);

fn connection(device: Option<&Path>) -> super::Result<(serial::Port, u64)> {
    let device = match device {
        Some(path) => path.to_owned(),
        None => serial::discover()?,
    };
    // A fresh tag filters stale console replies. It is not authentication.
    let tag = RandomState::new().hash_one(Instant::now());
    #[cfg(feature = "networking")]
    ctrlc::set_handler(|| STOP.store(true, Ordering::Relaxed))
        .map_err(|_| "Cannot install the interrupt handler.")?;

    Ok((serial::Port::open(&device)?, tag))
}

pub(super) fn export(args: Vec<OsString>) -> super::Result<()> {
    let (path, device) = arguments(&args)?;
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(_) => return Err("Cannot inspect diagnostics destination.".into()),
        Ok(_) => return Err("Choose a new file for diagnostics.".into()),
    }
    let (mut port, tag) = connection(device)?;
    let csv =
        protocol::export(&mut port, tag, &|| STOP.load(Ordering::Relaxed)).map_err(|error| {
            match error {
                protocol::Error::Protocol | protocol::Error::Timeout => {
                    "Open Diagnostics → Export via USB on the reader, then try again."
                }
                _ => error.message(),
            }
        })?;
    drop(port);
    if STOP.load(Ordering::Relaxed) {
        return Err("USB transfer cancelled.".into());
    }
    publish(path, &csv)
        .map_err(|_| "Cannot save diagnostics. Choose a new file in a writable folder.")?;
    println!("Diagnostics saved.");
    Ok(())
}

/// Write only after the snapshot and the final USB receipt validate.
/// Publish with a link so even a racing file or dangling symlink wins.
fn publish(path: &Path, csv: &[u8]) -> io::Result<()> {
    let nonce = RandomState::new().hash_one(Instant::now());
    let temp = path.with_file_name(format!(".sinopia-{nonce:016x}.tmp"));
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let result = file
        .write_all(csv)
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::hard_link(&temp, path));
    drop(file);
    let _ = fs::remove_file(temp);
    result
}
