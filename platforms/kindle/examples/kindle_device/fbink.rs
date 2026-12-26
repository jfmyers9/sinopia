use sinopia_core::{Display, Frame};
use sinopia_kindle::Profile;
use std::{
    cell::Cell,
    io::{self, Error, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
};

pub(super) struct Panel<'a> {
    executable: &'a Path,
    refreshed: &'a Cell<Duration>,
}

// Reap the CLI even on a broken pipe. A stuck helper must not keep the
// launcher waiting indefinitely or acknowledge a page that didn't appear.
fn finish(mut child: Child) -> io::Result<()> {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(15) {
        match child.try_wait()? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => return Err(Error::other(format!("FBInk failed ({status})"))),
            None => thread::sleep(Duration::from_millis(10)),
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(Error::new(io::ErrorKind::TimedOut, "FBInk timed out"))
}

impl<'a> Panel<'a> {
    pub(super) fn open(
        executable: &'a Path,
        profile: Profile,
        refreshed: &'a Cell<Duration>,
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
            finish(probe)?;
            read.join().unwrap()
        })?;
        if bytes.is_empty() {
            return Err(Error::other("FBInk probe exceeded 4095 bytes"));
        }
        let len = 4096 - bytes.len();
        let state = std::str::from_utf8(&buffer[..len]).map_err(Error::other)?;
        // Parse just the geometry. Never execute the helper's shell report.
        let matches = |key: &str, expected: u16| {
            let mut fields = state.split(';').filter_map(|s| s.trim().strip_prefix(key));
            fields.next().and_then(|s| s.parse().ok()) == Some(expected) && fields.next().is_none()
        };
        if !matches("screenWidth=", profile.width)
            || !matches("screenHeight=", profile.height)
            || !matches("viewWidth=", profile.width)
            || !matches("viewHeight=", profile.height)
        {
            return Err(Error::other(
                "FBInk screen or viewport does not match the portrait profile",
            ));
        }
        Ok(Self {
            executable,
            refreshed,
        })
    }
}

impl Display for Panel<'_> {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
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
            finish(child)?;
            sent.join().unwrap()
        })?;
        self.refreshed.set(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_err(Error::other)?,
        );
        Ok(())
    }
}
