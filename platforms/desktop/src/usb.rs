//! One explicit USB installation. No probing by opening candidate ports.
use std::{
    ffi::OsString,
    hash::{BuildHasher, RandomState},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

mod font;
mod protocol;
mod serial;
#[cfg(test)]
mod tests;

const USAGE: &str = "usage: sinopia (install-font|install-sleep-image) FILE [--port DEVICE]";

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
    let device = match device {
        Some(path) => path.to_owned(),
        None => serial::discover()?,
    };
    // A fresh tag filters stale console replies. It is not authentication.
    let tag = RandomState::new().hash_one(Instant::now());
    static STOP: AtomicBool = AtomicBool::new(false);
    #[cfg(feature = "networking")]
    ctrlc::set_handler(|| STOP.store(true, Ordering::Relaxed))
        .map_err(|_| "Cannot install the interrupt handler.")?;

    let mut port = serial::Port::open(&device)?;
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
