//! Drive a directory-backed reader from stdin. The latest frame is screen.pgm.
#[cfg(not(feature = "filesystem"))]
fn main() {
    eprintln!("Enable --features filesystem to run the Kindle library.");
}

#[cfg(feature = "filesystem")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use sinopia_core::{Display, Frame, PixelFormat, controls::Command};
    use sinopia_kindle::{Event, PW5, PW6, filesystem::Library};
    use sinopia_reader::Limits;
    use std::{
        env, fs,
        io::{self, BufRead, Seek, Write},
        path::PathBuf,
    };

    struct Screen(fs::File);
    impl Display for Screen {
        type Error = io::Error;

        fn present(&mut self, frame: &Frame) -> io::Result<()> {
            self.0.rewind()?;
            write!(self.0, "P5\n{} {}\n255\n", frame.width(), frame.height())?;
            self.0.write_all(frame.pixels())?;
            self.0.flush()
        }
    }

    const FONT: &[u8] = sinopia_fonts::SERIF;
    const USAGE: &str = "expected pw5|pw6 BOOKS_DIRECTORY STATE_DIRECTORY";
    let mut args = env::args_os().skip(1);
    let profile = match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("pw5") => PW5,
        Some("pw6") => PW6,
        _ => return Err(USAGE.into()),
    };
    let books = PathBuf::from(args.next().ok_or(USAGE)?);
    let state = PathBuf::from(args.next().ok_or(USAGE)?);
    if args.next().is_some() {
        return Err(USAGE.into());
    }
    let limits = Limits {
        format: PixelFormat::Gray8,
        frame_bytes: usize::from(profile.width) * usize::from(profile.height),
        ..Limits::embedded()
    };

    let mut library = Library::open(&books, &state)?;
    library.on_event(|book, anchor, cause| {
        println!("{book} {cause:?} {anchor:?}");
    });
    fs::create_dir_all(&state)?;
    let path = state.join("screen.pgm");
    let mut display = Screen(fs::File::create(&path)?);
    println!("Display at {}", path.display());
    println!("Enter one command per line (up, down, left, right, select, menu, back).");
    println!("Use sleep to pause and wake to redisplay. Other input during sleep is ignored.");
    println!("On the shelf, menu opens book actions. Use up/down, select and back.");
    println!(
        "For All books, press menu on the shelf, down six times, then select. Select continues a scan."
    );
    println!("For Sync info, press menu on the shelf, down seven times, then select.");
    println!("On a page, up opens reading tools and menu opens Aa. Back dismisses either.");
    println!("In Dictionary, up/down move, select looks up a word or returns to it, back closes.");
    println!("In Aa, up/down choose a row, left/right adjust, select applies, back cancels.");
    let mut input_error = None;
    let commands = io::stdin().lock().lines().map_while(|line| {
        let result = line.and_then(|line| match line.trim() {
            "sleep" => Ok(Event::Sleep),
            "wake" => Ok(Event::Wake),
            "up" => Ok(Event::Command(Command::Up)),
            "down" => Ok(Event::Command(Command::Down)),
            "left" => Ok(Event::Command(Command::Left)),
            "right" => Ok(Event::Command(Command::Right)),
            "menu" => Ok(Event::Command(Command::Menu)),
            "select" => Ok(Event::Command(Command::Select)),
            "back" => Ok(Event::Command(Command::Back)),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unknown command",
            )),
        });
        match result {
            Ok(command) => Some(command),
            Err(error) => {
                input_error = Some(error);
                None
            }
        }
    });
    let last = library
        .run_inputs(profile, FONT, &limits, &mut display, commands)
        .map_err(|error| format!("Kindle simulator failed: {error:?}"))?;
    if let Some(error) = input_error {
        return Err(error.into());
    }
    if let Some(anchor) = last {
        println!("Last passage {anchor:?}");
    }
    Ok(())
}
