#[cfg(feature = "window")]
mod window;

use reader_core::{Card, Display, Frame, View};
use std::{
    env,
    error::Error,
    fs::File,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const HELP: &str = "\
Rustle display simulator
    --profile x4-pro|waveshare|pw5|pw6   Panel geometry (default x4-pro)
    --card cover|resolution             Initial image (default cover)
    --frame-budget BYTES                Maximum Gray8 frame size
    --output PATH                       Export binary PGM (use - for stdout)

Left/right arrows or click either half to change cards. Escape quits.";

struct Pgm<W>(W);

impl<W: Write> Display for Pgm<W> {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        write!(self.0, "P5\n{} {}\n255\n", frame.width(), frame.height())?;
        self.0.write_all(frame.pixels())
    }
}

fn run() -> Result<()> {
    let mut profile = "x4-pro".to_owned();
    let mut card = Card::default();
    let mut budget = None;
    let mut output = None;
    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .ok_or_else(|| format!("missing value for {}", arg.display()))
        };
        match arg.to_str() {
            Some("-h" | "--help") => {
                println!("{HELP}");
                return Ok(());
            }
            Some("--profile") => profile = value()?.into_string().map_err(|_| "invalid profile")?,
            Some("--card") => {
                card = match value()?.to_str() {
                    Some("cover") => Card::Cover,
                    Some("resolution") => Card::Resolution,
                    _ => return Err("expected --card cover or resolution".into()),
                }
            }
            Some("--frame-budget") => budget = Some(value()?.to_string_lossy().parse::<usize>()?),
            Some("--output") => output = Some(PathBuf::from(value()?)),
            _ => return Err(format!("unknown option {} (see --help)", arg.display()).into()),
        }
    }

    let (width, height) = match profile.as_str() {
        "x4-pro" => (480, 800),
        "waveshare" => (800, 480),
        "pw5" => (1236, 1648),
        "pw6" => (1264, 1680),
        _ => return Err(format!("unknown profile {profile} (see --help)").into()),
    };
    let mut frame = Frame::new(width, height, budget.unwrap_or(usize::MAX))?;
    card.render(&mut frame);
    if let Some(path) = output {
        if path.as_os_str() == "-" {
            Pgm(io::stdout().lock()).present(&frame)?;
        } else {
            Pgm(File::create(path)?).present(&frame)?;
        }
        return Ok(());
    }

    #[cfg(feature = "window")]
    return window::run(profile, card, frame);
    #[cfg(not(feature = "window"))]
    Err("this build requires --output PATH (window feature disabled)".into())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("rustle: {error}");
            ExitCode::FAILURE
        }
    }
}
