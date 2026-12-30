//! No-framework KMC host. Keep device access separate from the file-driven reader.
use sinopia_kindle::PW5;
use std::{
    fs::File,
    io::{self, Error},
    path::Path,
};

#[cfg(all(target_os = "linux", target_arch = "arm"))]
fn touchscreen(grab: bool) -> io::Result<File> {
    use evdev::{AbsoluteAxisCode as Axis, raw_stream::RawDevice};
    use std::os::fd::AsFd;

    // evdev node numbers may change across boots. Require one type B panel
    // reporting portrait pixels. Never grab a power key or guess among matches.
    let mut panel = None;
    for n in 0..32 {
        let path = format!("/dev/input/event{n}");
        let Ok(file) = File::open(&path) else {
            continue;
        };
        let Ok(device) = RawDevice::from_fd(file.into()) else {
            continue;
        };
        let Some(axes) = device.supported_absolute_axes() else {
            continue;
        };
        if ![
            Axis::ABS_MT_SLOT,
            Axis::ABS_MT_TRACKING_ID,
            Axis::ABS_MT_POSITION_X,
            Axis::ABS_MT_POSITION_Y,
        ]
        .into_iter()
        .all(|axis| axes.contains(axis))
        {
            continue;
        }
        let info = device.get_abs_state()?;
        let fits = |axis: Axis, size: u16| {
            let range = &info[axis.0 as usize];
            range.minimum == 0 && (i32::from(size) - 1..=i32::from(size)).contains(&range.maximum)
        };
        if !fits(Axis::ABS_MT_POSITION_X, PW5.width) || !fits(Axis::ABS_MT_POSITION_Y, PW5.height) {
            let x = &info[Axis::ABS_MT_POSITION_X.0 as usize];
            let y = &info[Axis::ABS_MT_POSITION_Y.0 as usize];
            return Err(Error::other(format!(
                "Unsupported {path} touch ranges X {}..{} Y {}..{}",
                x.minimum, x.maximum, y.minimum, y.maximum
            )));
        }
        eprintln!("PW5 type B touch on {path}");
        if panel.replace(device).is_some() {
            return Err(Error::other("Multiple matching touchscreens"));
        }
    }
    let mut device = panel.ok_or_else(|| Error::other("No PW5 type B touchscreen"))?;
    if grab {
        device.grab()?;
    }
    // The duplicate shares the same open file description (including
    // EVIOCGRAB). The kernel releases it on final close, even on process exit.
    Ok(device.as_fd().try_clone_to_owned()?.into())
}

pub(super) fn run(fbink: &Path, check: bool) -> io::Result<()> {
    let refreshed = std::cell::Cell::default();
    #[cfg(all(target_os = "linux", target_arch = "arm"))]
    let (panel, input) = {
        let panel = super::fbink::Panel::open(fbink, PW5, &refreshed, Some(Path::new("/dev/fb0")))?;
        (panel, touchscreen(!check)?)
    };
    // The host verifier exercises the identical staged command against
    // ordinary files. This path is absent from the ARM executable.
    #[cfg(not(all(target_os = "linux", target_arch = "arm")))]
    let (panel, input) = {
        let root = std::env::var_os("SINOPIA_PW5_FIXTURES")
            .ok_or_else(|| Error::other("PW5 device access requires ARM Linux"))?;
        let fb = Path::new(&root).join("fb0");
        let events = Path::new(&root).join("events");
        if !fb.is_file() || !events.is_file() {
            return Err(Error::other("Expected regular PW5 fixture files"));
        }
        (
            super::fbink::Panel::open(fbink, PW5, &refreshed, Some(&fb))?,
            File::open(events)?,
        )
    };
    if check {
        return Ok(());
    }
    super::reader::read(
        PW5,
        Path::new("books"),
        Path::new("state"),
        panel,
        input,
        &refreshed,
    )
}
