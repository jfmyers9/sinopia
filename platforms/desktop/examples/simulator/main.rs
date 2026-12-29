//! Run the filesystem adapters with a host display and a virtual card.
mod card;
#[cfg(feature = "networking")]
mod connected;
mod kindle;
mod replay;
mod sd;
mod window;

use sinopia_core::Display;
use std::{io, path::Path};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Device {
    X4Pro,
    X4Daily,
    Waveshare,
    Pw5,
    Pw6,
}

impl Device {
    pub fn name(self) -> &'static str {
        match self {
            Self::X4Pro => "x4-pro",
            Self::X4Daily => "x4-daily",
            Self::Waveshare => "waveshare",
            Self::Pw5 => "pw5",
            Self::Pw6 => "pw6",
        }
    }

    pub fn dimensions(self) -> (u16, u16) {
        match self {
            Self::X4Pro | Self::X4Daily => (480, 800),
            Self::Waveshare => (800, 480),
            Self::Pw5 => (1236, 1648),
            Self::Pw6 => (1264, 1680),
        }
    }

    pub fn is_kindle(self) -> bool {
        matches!(self, Self::Pw5 | Self::Pw6)
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Select,
    Back,
    Home,
    HoldHome,
    Idle,
    Power,
    Menu,
    Sleep,
    Wake,
    Connect,
    Touch(sinopia_core::touch::Gesture),
    Drag((u16, u16), (u16, u16)),
    Text(char),
    Erase,
}

// A keyboard event may carry part of an account password.
impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Up => "Up",
            Self::Down => "Down",
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Select => "Select",
            Self::Home => "Home",
            Self::HoldHome => "HoldHome",
            Self::Idle => "Idle",
            Self::Power => "Power",
            Self::Back => "Back",
            Self::Menu => "Menu",
            Self::Sleep => "Sleep",
            Self::Wake => "Wake",
            Self::Touch(_) => "Touch",
            Self::Drag(..) => "Drag",
            Self::Connect => "Connect",
            Self::Text(_) => "Text(redacted)",
            Self::Erase => "Erase",
        })
    }
}

#[cfg(feature = "networking")]
pub static EDITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn run(
    device: Device,
    root: &Path,
    display: &mut impl Display<Error = io::Error>,
    keys: impl Iterator<Item = Key>,
) -> io::Result<()> {
    if device == Device::X4Daily {
        return sd::x4::daily(root, display, keys);
    }
    #[cfg(feature = "networking")]
    return connected::run(device, root, display, keys);

    #[cfg(not(feature = "networking"))]
    if device.is_kindle() {
        kindle::run(device, root, display, keys)
    } else {
        sd::run(device, root, display, keys)
    }
}

const HELP: &str = "Sinopia device simulator

cargo run --locked -p sinopia --example simulator -- [OPTIONS]

  --device x4-pro|x4-daily|waveshare|pw5|pw6    Default x4-pro
  x4-daily opens Home or the saved book. Tap page center for the menu.
  Use Home for the bottom pad and P for Power (script keys home, hold-home, idle and power).
  --mock-sync same                     Offline x4-daily sync fixture. Use dummy logins only.
  M opens light settings. S sleeps and W reopens the card from disk.
  --root DIR                           Virtual card, default target/simulator/<device>
  --book FILE.epub                     Import a copy of a local book
  --delay-ms N                         Simulate refresh latency in the window (0–5000)
  --demo 'KEYS'                        Replay in the window and quit (default 400 ms delay)
  --script 'KEYS'                      Run without a window, e.g. 'down select down select'
  --frames DIR                         Write script frames as PGM files in a new directory
  --fail-frame N                       Reject script presentation N (1 = initial frame)

Standard build: click BookOrbit or press C to set up a server and sign in.
For automation, use the connect script key and optional launch settings.
  --bookorbit ORIGIN                   Trusted BookOrbit HTTPS origin
  --passages FILE.tsv                  Optional client-verified passage map

Use a dedicated local directory. The simulator keeps Books and Sinopia state there.
Script keys are up, down, left, right, select, back and menu.
X4 Pro reader: S suspends and W wakes (script: sleep, wake).
SD uses Up/Down for pages, Enter for Middle, Esc for hold, M for tools.
Kindle starts on the shelf. Enter opens, Left/Right turn pages, Up opens tools.
Tap either side or swipe horizontally to turn. Tap the middle for Aa,
upper middle for tools or lower middle for the shelf. Hold a word for lookup.
On x4-daily, hold a word to select and drag either handle (drag:x,y,x,y).
Replay panel pixels with tap:240,400 hold:60,44 swipe:left (or right/up/down).
Press Q to quit.";

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn main() -> io::Result<()> {
    use std::{env, path::PathBuf, time::Duration};
    let mut args = env::args_os().skip(1);
    let mut device = Device::X4Pro;
    #[cfg(feature = "networking")]
    let (mut endpoint, mut passages) = (None, None);
    let mut demo = None;
    let mut mock_sync = false;
    let (mut root, mut book, mut script, mut frames, mut failure, mut delay) =
        (None, None, None, None, None, None);
    let mut seen = std::collections::HashSet::new();
    while let Some(flag) = args.next() {
        let flag = flag.to_str().ok_or_else(|| invalid(HELP))?;
        if matches!(flag, "-h" | "--help") {
            println!("{HELP}");
            return Ok(());
        }
        if !seen.insert(flag.to_owned()) {
            return Err(invalid(format!("Repeated option {flag}")));
        }
        let value = args.next().ok_or_else(|| invalid(HELP))?;
        let string = || value.to_str().ok_or_else(|| invalid(HELP));
        let number = || string()?.parse::<u64>().map_err(|_| invalid(HELP));
        match flag {
            "--mock-sync" if value == "same" => mock_sync = true,
            "--device" => {
                device = match string()? {
                    "x4-pro" => Device::X4Pro,
                    "x4-daily" => Device::X4Daily,
                    "waveshare" => Device::Waveshare,
                    "pw5" => Device::Pw5,
                    "pw6" => Device::Pw6,
                    _ => return Err(invalid(HELP)),
                }
            }
            "--root" if !value.is_empty() => root = Some(PathBuf::from(value)),
            "--book" if !value.is_empty() => book = Some(PathBuf::from(value)),
            #[cfg(feature = "networking")]
            "--bookorbit" => endpoint = Some(string()?.to_owned()),
            #[cfg(feature = "networking")]
            "--passages" if !value.is_empty() => passages = Some(PathBuf::from(value)),
            #[cfg(not(feature = "networking"))]
            "--bookorbit" | "--passages" => {
                return Err(invalid("Build the simulator with --features networking"));
            }
            "--delay-ms" => delay = Some(number()?),
            "--demo" => demo = Some(replay::parse(string()?)?),
            "--script" => script = Some(replay::parse(string()?)?),
            "--frames" if !value.is_empty() => frames = Some(PathBuf::from(value)),
            "--fail-frame" => failure = Some(number()?),
            _ => return Err(invalid(HELP)),
        }
    }
    if delay.is_some_and(|ms| ms > 5000 || script.is_some())
        || (demo.is_some() && script.is_some())
        || failure == Some(0)
        || (script.is_none() && (frames.is_some() || failure.is_some()))
    {
        return Err(invalid(HELP));
    }
    #[cfg(feature = "networking")]
    if device == Device::X4Daily {
        if endpoint.is_some() || passages.is_some() {
            return Err(invalid("x4-daily is offline. Use x4-pro for BookOrbit."));
        }
    } else {
        connected::configure(endpoint, passages)?;
    }
    if mock_sync {
        if device != Device::X4Daily || root.is_none() {
            return Err(invalid(
                "Use --mock-sync only with x4-daily and a disposable --root",
            ));
        }
        eprintln!("Offline sync fixture: dummy credentials only. No server is contacted.");
        sd::x4::enable_mock_sync();
    }
    let root = root.unwrap_or_else(|| PathBuf::from("target/simulator").join(device.name()));
    card::prepare(&root, book.as_deref())?;
    eprintln!("Sinopia {} · {}", device.name(), root.display());
    match script {
        Some(keys) => replay::play(device, &root, keys, frames.as_deref(), failure),
        None => {
            let ms = delay.unwrap_or(if demo.is_some() { 400 } else { 0 });
            window::open(device, root, Duration::from_millis(ms), demo)
        }
    }
}
