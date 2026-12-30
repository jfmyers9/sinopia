use sinopia_core::{Display, Frame};
use sinopia_kindle::{PW5, Profile};
use std::{
    cell::Cell,
    fs::{File, OpenOptions},
    io::{self, Error, Read, Seek, SeekFrom, Write},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
};

pub(super) struct Panel<'a> {
    executable: &'a Path,
    direct: Option<Direct>,
    refreshed: &'a Cell<Duration>,
}

struct Direct {
    file: File,
    pitch: u16,
    activity: Option<Instant>,
}

// Reap the CLI even on a broken pipe. A stuck helper must not keep the
// launcher waiting indefinitely or acknowledge a page that didn't appear.
pub(super) fn finish(mut child: Child, name: &str) -> io::Result<()> {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(15) {
        match child.try_wait()? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => return Err(Error::other(format!("{name} failed ({status})"))),
            None => thread::sleep(Duration::from_millis(10)),
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(Error::new(
        io::ErrorKind::TimedOut,
        format!("{name} timed out"),
    ))
}

impl<'a> Panel<'a> {
    pub(super) fn direct(&self) -> bool {
        self.direct.is_some()
    }

    pub(super) fn open(
        executable: &'a Path,
        profile: Profile,
        refreshed: &'a Cell<Duration>,
        framebuffer: Option<&Path>,
    ) -> io::Result<Self> {
        let mut probe = Command::new(executable)
            .arg("-e")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        let output = probe.stdout.take().unwrap();
        let mut buffer = [0; 4096];
        let mut bytes = &mut buffer[..];
        thread::scope(|scope| {
            let read = scope.spawn(|| io::copy(&mut output.take(4096), &mut bytes));
            finish(probe, "FBInk")?;
            read.join().unwrap()
        })?;
        if bytes.is_empty() {
            return Err(Error::other("FBInk probe exceeded 4095 bytes"));
        }
        let len = 4096 - bytes.len();
        let state = std::str::from_utf8(&buffer[..len]).map_err(Error::other)?;
        // Never execute the helper's shell report.
        let matches = |key, expected| number(state, key) == Some(expected);
        if !matches("screenWidth=", profile.width)
            || !matches("screenHeight=", profile.height)
            || !matches("viewWidth=", profile.width)
            || !matches("viewHeight=", profile.height)
        {
            return Err(Error::other(
                "FBInk screen or viewport does not match the portrait profile",
            ));
        }
        let direct = if let Some(path) = framebuffer {
            let pitch = pw5_pitch(state)?;
            let file = OpenOptions::new().write(true).open(path)?;
            eprintln!("PW5 portrait Gray8, stride {pitch}");
            Some(Direct {
                file,
                pitch,
                activity: None,
            })
        } else {
            None
        };
        Ok(Self {
            executable,
            direct,
            refreshed,
        })
    }
}

impl Display for Panel<'_> {
    type Error = io::Error;
    fn suspend(&mut self, cover: Option<&Frame>) -> io::Result<()> {
        let Some(direct) = &mut self.direct else {
            return Ok(());
        };
        // Stream a double-size standby image, preserving the live page and stride.
        let mut image = Frame::new(618, 824, 618 * 824).map_err(Error::other)?;
        image.clear();
        if let Some(c) = cover {
            image.fit_grayscale(c.pixels(), c.width(), c.height());
        } else {
            use sinopia_core::controls::bookshelf::{Labels, landscape};
            landscape(&mut image, 0, 0, 618, 700);
            Labels::new(sinopia_fonts::SANS)
                .map_err(Error::other)?
                .line(&mut image, 26., "Sinopia   ·   Sleeping", 0..618, 760, true);
        }
        let mut row = [0; 1236];
        for (y, pixels) in image.pixels().as_chunks::<618>().0.iter().enumerate() {
            for (pair, value) in row.as_chunks_mut::<2>().0.iter_mut().zip(pixels) {
                pair.fill(*value);
            }
            for j in [2 * y, 2 * y + 1] {
                direct
                    .file
                    .seek(SeekFrom::Start(j as u64 * u64::from(direct.pitch)))?;
                direct.file.write_all(&row)?;
            }
        }
        direct.activity = None;
        finish(
            Command::new(self.executable)
                .args(["-q", "-f", "-w", "-s"])
                .stdin(Stdio::null())
                .spawn()?,
            "FBInk",
        )
    }
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        if let Some(direct) = &mut self.direct {
            // Other processes cannot see touches while we hold EVIOCGRAB.
            // Reset the idle timer on activity, without inhibiting suspend.
            if direct
                .activity
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(60))
            {
                finish(
                    Command::new("lipc-set-prop")
                        .args(["-i", "com.lab126.powerd", "touchScreenSaverTimeout", "1"])
                        .stdin(Stdio::null())
                        .spawn()?,
                    "powerd timer",
                )?;
                direct.activity = Some(Instant::now());
            }
            // KOReader ships an FBInk without an image decoder.
            write_visible(&mut direct.file, direct.pitch, frame)?;
            finish(
                Command::new(self.executable)
                    .args(["-q", "-f", "-w", "-s"])
                    .stdin(Stdio::null())
                    .spawn()?,
                "FBInk",
            )?;
        } else {
            self.stream_image(frame)?;
        }
        self.refreshed.set(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_err(Error::other)?,
        );
        Ok(())
    }
}

impl Panel<'_> {
    fn stream_image(&self, frame: &Frame) -> io::Result<()> {
        let mut child = Command::new(self.executable)
            .args(["-q", "-f", "-w", "-i", "-"])
            .stdin(Stdio::piped())
            .spawn()?;
        let mut pipe = child.stdin.take().unwrap();
        // Stream directly from the retained frame. No page images on user storage.
        thread::scope(|scope| {
            let sent = scope.spawn(move || {
                write!(pipe, "P5\n{} {}\n255\n", frame.width(), frame.height())?;
                pipe.write_all(frame.pixels())
            });
            finish(child, "FBInk")?;
            sent.join().unwrap()
        })?;
        Ok(())
    }
}

fn field<'a>(state: &'a str, key: &str) -> Option<&'a str> {
    let mut fields = state.split(';').filter_map(|s| s.trim().strip_prefix(key));
    let value = fields.next()?;
    fields.next().is_none().then_some(value)
}

fn number(state: &str, key: &str) -> Option<u16> {
    field(state, key)?.parse().ok()
}

fn pw5_pitch(state: &str) -> io::Result<u16> {
    if field(state, "deviceName=") == Some("'PaperWhite 5'")
        && number(state, "BPP=") == Some(8)
        && number(state, "invertedGrayscale=") == Some(0)
        && let Some(pitch) = number(state, "lineLength=")
        && (PW5.width..=1280).contains(&pitch)
    {
        return Ok(pitch);
    }
    Err(Error::other(format!(
        "Unsupported PW5 framebuffer (bpp {:?}, inverted {:?}, stride {:?})",
        number(state, "BPP="),
        number(state, "invertedGrayscale="),
        number(state, "lineLength=")
    )))
}

// Never overwrite right-side padding or the second (offscreen) buffer.
fn write_visible(file: &mut (impl Write + Seek), pitch: u16, frame: &Frame) -> io::Result<()> {
    if frame.width() != usize::from(PW5.width)
        || frame.height() != usize::from(PW5.height)
        || frame.format() != sinopia_core::PixelFormat::Gray8
    {
        return Err(Error::other("Invalid PW5 frame"));
    }
    for (y, row) in frame.pixels().chunks_exact(frame.width()).enumerate() {
        file.seek(SeekFrom::Start(y as u64 * u64::from(pitch)))?;
        file.write_all(row)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn require_unambiguous_pw5_layout() {
        let state = "deviceName='PaperWhite 5';BPP=8;lineLength=1248;invertedGrayscale=0;";
        assert_eq!(pw5_pitch(state).unwrap(), 1248);
        for invalid in [
            state.replace("5'", "6'"),
            state.replace("8;", "32;"),
            state.replace("=0;", "=1;"),
            state.replace("1248", "1200"),
            state.replace("1248", "65535"),
            format!("{state}lineLength=1248;"),
        ] {
            assert!(pw5_pitch(&invalid).is_err());
        }
    }

    #[test]
    fn only_update_visible_pixels_under_one_frame_budget() {
        let budget = 2_036_928;
        assert!(Frame::new(PW5.width, PW5.height, budget - 1).is_err());
        let mut frame = Frame::new(PW5.width, PW5.height, budget).unwrap();
        for (n, row) in frame.rows_mut().enumerate() {
            row.fill(n as u8);
        }
        let mut buffer = Cursor::new(vec![77; 1248 * 1648 * 2]);
        write_visible(&mut buffer, 1248, &frame).unwrap();
        let (visible, hidden) = buffer.get_ref().split_at(1248 * 1648);
        for (n, row) in visible.chunks_exact(1248).enumerate() {
            assert!(row[..1236].iter().all(|&v| v == n as u8));
            assert_eq!(&row[1236..], &[77; 12]);
        }
        assert!(hidden.iter().all(|&v| v == 77));
    }
}
