//! Nonblocking USB tty. The file owns the advisory lock through restoration.
//! Never assert modem lines, send a break, or flush another program's data.
use super::protocol::Link;
use nix::{
    fcntl::OFlag,
    poll::{PollFd, PollFlags, poll},
    sys::termios::{self, BaudRate, ControlFlags, InputFlags, SetArg, Termios},
};
use std::{
    fs::{self, File},
    io::{self, IsTerminal, Read, Write},
    os::{
        fd::AsFd,
        unix::fs::{FileTypeExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};

pub(super) fn discover() -> Result<PathBuf, &'static str> {
    let entries = fs::read_dir("/dev").map_err(|_| "Cannot list USB ports. Use --port DEVICE.")?;
    select(entries.map(|entry| entry.map(|e| e.path())))
}

pub(super) fn select(
    entries: impl Iterator<Item = io::Result<PathBuf>>,
) -> Result<PathBuf, &'static str> {
    let mut found = None;
    for entry in entries {
        let path = entry.map_err(|_| "Cannot list USB ports. Use --port DEVICE.")?;
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.starts_with("cu.usbmodem") || name.starts_with("ttyACM") {
            if found.is_some() {
                return Err("Multiple USB ports found. Select one with --port DEVICE.");
            }
            found = Some(path);
        }
    }
    found.ok_or("No USB reader found. Check the connection or use --port DEVICE.")
}

pub(super) struct Port {
    file: File,
    original: Termios,
}

pub(super) fn lock(file: &File) -> Result<(), &'static str> {
    file.try_lock()
        .map_err(|_| "USB port busy or cannot be locked. Close other serial tools.")
}

// Avoid opening unrelated character devices, including virtual consoles.
// Accept explicit USB aliases after canonicalization and test PTYs.
pub(super) fn tty_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    match path.parent() {
        Some(dir) if dir == Path::new("/dev/pts") => digits(name),
        Some(dir) if dir == Path::new("/dev") => {
            name.starts_with("cu.") || name.strip_prefix("tty").is_some_and(|id| !digits(id))
        }
        _ => false,
    }
}

impl Port {
    pub(super) fn open(path: &Path) -> Result<Self, &'static str> {
        const INVALID: &str = "Select a USB serial tty with --port DEVICE.";
        // Check the node before opening it, then validate the actual
        // descriptor before changing any terminal settings or transmitting.
        let path = path.canonicalize().map_err(|_| INVALID)?;
        if !tty_path(&path)
            || !path
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_char_device())
        {
            return Err(INVALID);
        }
        let file = File::options()
            .read(true)
            .write(true)
            .custom_flags((OFlag::O_NONBLOCK | OFlag::O_NOCTTY | OFlag::O_NOFOLLOW).bits())
            .open(path)
            .map_err(
                |_| "Cannot open the USB port. Check permissions and close other serial tools.",
            )?;
        lock(&file)?;
        let mut original = termios::tcgetattr(&file).map_err(|_| INVALID)?;
        // Restoring hang-up-on-close could drop DTR as we release the port.
        original.control_flags.remove(ControlFlags::HUPCL);
        let mut raw = original.clone();
        termios::cfmakeraw(&mut raw);
        raw.input_flags
            .remove(InputFlags::IXON | InputFlags::IXOFF | InputFlags::IXANY);
        raw.control_flags.remove(
            ControlFlags::CSIZE
                | ControlFlags::CSTOPB
                | ControlFlags::PARENB
                | ControlFlags::PARODD
                | ControlFlags::CRTSCTS,
        );
        #[cfg(target_os = "macos")]
        raw.control_flags.remove(ControlFlags::MDMBUF);
        raw.control_flags
            .insert(ControlFlags::CLOCAL | ControlFlags::CREAD | ControlFlags::CS8);
        termios::cfsetspeed(&mut raw, BaudRate::B115200)
            .map_err(|_| "USB port does not support 115200 baud.")?;
        let port = Self { file, original };
        termios::tcsetattr(&port.file, SetArg::TCSANOW, &raw)
            .map_err(|_| "Cannot configure the USB port.")?;
        Ok(port)
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        let _ = termios::tcsetattr(&self.file, SetArg::TCSANOW, &self.original);
    }
}

impl Read for Port {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        self.file.read(data)
    }
}
impl Write for Port {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.file.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
impl Link for Port {
    fn progress(&self, percent: usize) {
        let mut stderr = io::stderr().lock();
        if stderr.is_terminal() {
            let _ = write!(stderr, "\rSending font  {percent}%");
            if percent == 100 {
                let _ = writeln!(stderr);
            }
        }
    }

    fn wait(&mut self, writing: bool, timeout: Duration) -> io::Result<()> {
        let event = if writing {
            PollFlags::POLLOUT
        } else {
            PollFlags::POLLIN
        };
        let mut fds = [PollFd::new(self.file.as_fd(), event)];
        let millis = timeout.as_millis().clamp(1, u16::MAX as u128) as u16;
        if poll(&mut fds[..], millis)? == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        // Consume any readable final OK even when POLLHUP arrives with it.
        if fds[0].revents().is_some_and(|flags| flags.contains(event)) {
            Ok(())
        } else {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }
}
