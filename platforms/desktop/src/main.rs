#[cfg(feature = "window")]
mod window;

use reader_core::{Card, Display, Epub, Frame, Input, TextReader, TextStyle, View};
use std::{
    env,
    error::Error,
    fs::{self, File},
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const HELP: &str = "\
Rustle desktop reader
    FILE                                Open a reflowable EPUB or UTF-8 text file
    --epub FILE | --text FILE           Specify the format explicitly
    --chapter N                         Start at EPUB spine chapter N (from 1)
    --font PATH                         Use a custom font (default Liberation Serif)
    --font-size PX                      Em size in panel pixels (default by profile)
    --page N                            Open or export page N, starting at 1
    --profile x4-pro|waveshare|pw5|pw6   Panel geometry (default x4-pro)
    --card cover|resolution             Initial image (default cover)
    --frame-budget BYTES                Maximum Gray8 frame size
    --output PATH                       Export binary PGM (use - for stdout)

Left/right arrows or click either half to turn pages or switch cards. Escape quits.";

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
    let mut card = None;
    let mut book = None;
    let mut epub = None;
    let mut chapter = None;
    let mut font_path = None;
    let mut font_size = None;
    let mut page = None;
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
            Some("--text" | "--epub") => {
                epub = Some(arg == "--epub");
                if book.is_some() {
                    return Err("expected a single book".into());
                }
                book = Some(PathBuf::from(value()?));
            }
            Some("--chapter") => chapter = Some(value()?.to_string_lossy().parse::<usize>()?),
            Some("--font") => font_path = Some(PathBuf::from(value()?)),
            Some("--font-size") => font_size = Some(value()?.to_string_lossy().parse::<u16>()?),
            Some("--page") => page = Some(value()?.to_string_lossy().parse::<usize>()?),
            Some("--card") => {
                card = Some(match value()?.to_str() {
                    Some("cover") => Card::Cover,
                    Some("resolution") => Card::Resolution,
                    _ => return Err("expected --card cover or resolution".into()),
                });
            }
            Some("--frame-budget") => budget = Some(value()?.to_string_lossy().parse::<usize>()?),
            Some("--output") => output = Some(PathBuf::from(value()?)),
            _ if !arg.to_string_lossy().starts_with('-') && book.is_none() => {
                book = Some(PathBuf::from(arg));
            }
            _ => return Err(format!("unknown option {} (see --help)", arg.display()).into()),
        }
    }

    if book.is_some() && card.is_some() {
        return Err("choose either a book or a calibration card".into());
    }
    if chapter.is_some() && page.is_some() {
        return Err("choose either --chapter or --page".into());
    }
    if book.is_none()
        && (chapter.is_some() || font_size.is_some() || font_path.is_some() || page.is_some())
    {
        return Err("reading options require a book".into());
    }

    let (width, height, default_size) = match profile.as_str() {
        "x4-pro" => (480, 800, 24),
        "waveshare" => (800, 480, 24),
        "pw5" => (1236, 1648, 42),
        "pw6" => (1264, 1680, 44),
        _ => return Err(format!("unknown profile {profile} (see --help)").into()),
    };
    let frame = Frame::new(width, height, budget.unwrap_or(usize::MAX))?;
    let show = |view: &mut dyn View, mut frame: Frame| -> Result<()> {
        view.render(&mut frame);
        if let Some(path) = output {
            if path.as_os_str() == "-" {
                Pgm(io::stdout().lock()).present(&frame)?;
            } else {
                Pgm(File::create(path)?).present(&frame)?;
            }
            return Ok(());
        }

        #[cfg(feature = "window")]
        return window::run(profile, view, frame);
        #[cfg(not(feature = "window"))]
        Err("this build requires --output PATH (window feature disabled)".into())
    };
    let Some(path) = book else {
        return show(&mut card.unwrap_or_default(), frame);
    };
    let data = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let epub = epub.unwrap_or_else(|| {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
            || data.starts_with(b"PK\x03\x04")
    });
    let font = font_path
        .map(|path| fs::read(&path).map_err(|e| format!("{}: {e}", path.display())))
        .transpose()?;
    let bytes = font.as_deref().unwrap_or(include_bytes!(
        "../../../assets/fonts/LiberationSerif-Regular.ttf"
    ));
    let style = TextStyle::new(font_size.unwrap_or(default_size));
    let mut reader = if epub {
        let publication = Epub::load(&data).map_err(|e| format!("{}: {e}", path.display()))?;
        drop(data);
        if let Some(n) = chapter
            && !(1..=publication.chapters().len()).contains(&n)
        {
            return Err(format!(
                "chapter must be between 1 and {}",
                publication.chapters().len()
            )
            .into());
        }
        TextReader::from_epub(publication.into(), bytes, &frame, style)?
    } else {
        if chapter.is_some() {
            return Err("--chapter requires an EPUB".into());
        }
        let text = String::from_utf8(data)
            .map_err(|_| format!("{}: expected UTF-8 text or EPUB", path.display()))?;
        TextReader::new(text, bytes, &frame, style)?
    };
    if let Some(n) = chapter {
        while reader.chapter_index() != Some(n - 1) {
            if !reader.handle(Input::Next) {
                return Err("chapter unavailable".into());
            }
        }
    }
    let page = page.unwrap_or(1);
    if page == 0 {
        return Err("page numbers start at 1".into());
    }
    for _ in 1..page {
        if !reader.handle(Input::Next) {
            return Err(format!("page {page} is past the end of the book").into());
        }
    }
    show(&mut reader, frame)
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
