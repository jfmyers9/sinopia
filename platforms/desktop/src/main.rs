#[cfg(all(feature = "window", unix, any(target_os = "macos", test)))]
mod backup;
#[cfg(all(feature = "window", feature = "networking"))]
mod handoff;
#[cfg(feature = "window")]
mod launcher;
#[cfg(feature = "window")]
mod library;
#[cfg(feature = "window")]
mod notebook;
#[cfg(all(feature = "window", any(target_os = "macos", test)))]
mod notebook_export;
#[cfg(feature = "window")]
mod progress;
#[cfg(all(test, feature = "window"))]
mod reading_flow;
#[cfg(all(feature = "window", any(target_os = "macos", test)))]
mod resources;
#[cfg(all(feature = "window", feature = "networking"))]
mod services;
mod typography;
#[cfg(unix)]
mod usb;
#[cfg(feature = "window")]
mod window;

use sinopia_core::{
    Card, Display, EpubLimits, Frame, Input, PixelFormat, Publication, TextReader, View,
};
use sinopia_storage::{FileCache, FileReader};
use std::{
    env,
    error::Error,
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::ExitCode,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const DEFAULT_FONT: &[u8] = sinopia_fonts::SERIF;

const HELP: &str = "\
Sinopia desktop reader
    install-sleep-image FILE [--port DEVICE]   Send a PNG or JPEG to an X4 Pro (macOS/Linux, window feature)
    export-diagnostics FILE [--port DEVICE]   Save X4 Pro diagnostics to a new CSV (macOS/Linux)
    install-font FILE [--port DEVICE]   Send one TTF to an X4 Pro over USB (macOS/Linux)
    FILE                                Open a reflowable EPUB or UTF-8 text file
    DIRECTORY                           Browse EPUB and TXT books in a window
    --opds URL DIRECTORY                Browse and import EPUBs (networking feature)
    --opds-device URL DIRECTORY         Check embedded limits before import (networking feature)
    --tailscale-opds URL DIRECTORY      Browse one Tailscale HTTPS origin (networking feature)
    --tailscale-device URL DIRECTORY    Stage a device EPUB from that origin (networking feature)
    --epub FILE | --text FILE           Specify the format explicitly
    --embedded-limits                   Apply embedded EPUB memory limits
    --chapter-limit BYTES               Expanded XHTML limit per chapter (default 8 MiB)
    --chapter N                         Start at linear XHTML spine item N (from 1)
    --typeface serif|sans               Choose a bundled face (default Liberation Serif)
    --font PATH                         Use a custom font file instead of a bundled face
    --font-size PX                      Em size in panel pixels (default by profile)
    --book-settings                     Save and load typography separately per book
    --margin PX                         Set all four page margins
    --margin-left PX / --margin-right PX    Override individual margins
    --margin-top PX / --margin-bottom PX
    --paragraph-gap PX / --indent PX    Space paragraphs and indent first lines
    --bold / --hyphenate / --justify    Enable heavier text, hyphens or justification
    --line-gap PX                       Extra pixels between lines
    --page N                            Open or export whole-book page N (from 1)
    --profile x4-pro|waveshare|pw5|pw6   Lock panel geometry (default fluid window, x4-pro for exports)
    --card cover|resolution             Initial image (default cover)
    --pixel-format gray8|mono1          Frame encoding (default gray8)
    --frame-budget BYTES                Maximum frame size in bytes
    --output PATH                       Export binary PGM (use - for stdout)

Windowed reading resumes locally unless --chapter or --page is supplied.
Launching without a path normally opens your remembered library or the welcome screen.
On macOS you can enable reopening the last book in Settings.
Use --card to open calibration cards directly. Drop a folder or EPUB/TXT onto the window
to switch libraries or open a book; switching via the UI remembers the folder in library-v1.
Exports ignore saved progress and typography. Set SINOPIA_PROGRESS_DIR to choose the local directory.
Set SINOPIA_CACHE_DIR for the EPUB cache, or set it to an empty string to disable caching.
Left/right arrows, scroll wheel/trackpad, or click either half to turn pages or switch cards.
Cmd/Ctrl + +/= or - adjusts reading font size by 2 px and Cmd/Ctrl + 0 resets to default.
Library: arrows select, Page Up/Down or scroll changes pages, Enter opens, Tab sorts and R rescans.
In a fluid window, 1/2 selects grid/list, I opens details, J collections and U Continue Reading.
Use the top-right … for library options, or tap the heading or footer on a fixed panel.
/ searches title, author and filename. Enter returns to results. Esc clears search.
F toggles a favourite and X toggles Finished. V and C filter by those marks.
Escape returns from a book to its library, or exits from the list.
A or Enter opens Aa. Up/down moves focus, left/right changes the selected value.
Enter applies the settings or selects Cancel. Escape cancels Aa or quits reading.
Set SINOPIA_SETTINGS_DIR to choose the settings directory. Put .ttf or .otf files
in its fonts subdirectory for Aa. Explicit type options override saved values until
you apply in Aa, which saves all four settings.
Set SINOPIA_STATISTICS_DIR for reading history, or leave it empty for memory only.
While reading, / finds text and G goes to the next match. J jumps to a whole-book
page or percentage (12 or 72%). Use [ and ] for previous and next locations.
D looks up the selected word or opens the word picker.
Set SINOPIA_DICTIONARY to an uncompressed StarDict .ifo file
or SINOPIA_DICTIONARIES to an ordered path list of up to eight .ifo files.
Shift+Left/Right extends a selection across pages within a chapter. N annotates
a selection or bookmark. In Saved Passages (M), N edits the focused passage.
From the library N opens the notebook. On macOS Shift+Cmd+E exports Markdown.
T opens the table of contents. P lists illustrations and links in the EPUB chapter.
Use arrows to navigate, Enter to open or Escape to close. Click a link to follow it.
[ returns to the previous passage and ] goes forward. In an illustration, click
to enlarge, pan with the arrows and use Cmd/Ctrl + 0 to fit the image.
S in a folder shows saved statistics across all books. S while reading shows this book.
Down shows this session and Up returns to book totals. S, Enter or Escape dismisses statistics.
O opens OPDS catalog (networking feature) to browse, search and download EPUBs from any
OPDS 1 feed into your library (feed URL saved in SINOPIA_SETTINGS_DIR/opds.url).
K opens KOReader sync (networking feature) to review manual reading progress sync with
Standard KOSync or BookOrbit servers (saved in SINOPIA_SETTINGS_DIR/koreader-sync.conf).
OPDS and KOReader logins stay in memory only.";

fn local_cache(export: bool) -> Option<FileCache> {
    let override_dir = env::var_os("SINOPIA_CACHE_DIR").or_else(|| env::var_os("RUSTLE_CACHE_DIR"));
    let directory = match override_dir {
        Some(value) if value.is_empty() => return None,
        Some(value) => PathBuf::from(value),
        None if export => return None,
        None => {
            let root = env::var_os("XDG_CACHE_HOME")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    env::home_dir().map(|home| {
                        home.join(if cfg!(target_os = "macos") {
                            "Library/Caches"
                        } else {
                            ".cache"
                        })
                    })
                })?;
            root.join("sinopia")
        }
    };
    FileCache::open(directory).ok()
}

struct Pgm<W>(W);

impl<W: Write> Display for Pgm<W> {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        write!(self.0, "P5\n{} {}\n255\n", frame.width(), frame.height())?;
        if frame.format() == PixelFormat::Gray8 {
            return self.0.write_all(frame.pixels());
        }
        // PGM always stores one byte per pixel. Expand only the current row.
        let mut row = vec![0; frame.width()];
        for y in 0..frame.height() {
            for (x, pixel) in row.iter_mut().enumerate() {
                *pixel = frame.gray_at(x, y);
            }
            self.0.write_all(&row)?;
        }
        Ok(())
    }
}

fn seek_page(reader: &mut TextReader<'_>, page: usize) -> Result<()> {
    if page == 0 {
        return Err("page numbers start at 1".into());
    }
    // A global page can span several chapter-local indexes. Reuse any
    // cached checkpoints and only extend the index through the target.
    let mut target = page;
    while target > 1 {
        reader.try_index_more(target.saturating_sub(reader.indexed_pages()))?;
        let count = reader.indexed_pages();
        reader.try_go_to_page(target.min(count))?;
        if target <= count {
            break;
        }
        target -= count;
        if !reader.try_turn(Input::Next)? {
            return Err(format!("page {page} is past the end of the book").into());
        }
    }
    Ok(())
}

#[cfg(feature = "window")]
fn open_screen<'a>(
    mut reader: TextReader<'a>,
    typography: &'a typography::Typography,
    page: Option<usize>,
) -> Result<sinopia_core::controls::ReaderScreen<'a>> {
    let Some(page) = page else {
        return Ok(typography.screen(reader));
    };
    // Page numbers depend on the book's saved font and geometry. Resolve
    // them once, before creating the screen that captures the new anchor.
    let settings = typography.prepare(&mut reader);
    seek_page(&mut reader, page)?;
    Ok(sinopia_core::controls::ReaderScreen::with_typography(
        reader, typography, settings,
    ))
}

fn run() -> Result<()> {
    let mut args = env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|arg| {
        arg == "install-font" || arg == "install-sleep-image" || arg == "export-diagnostics"
    }) {
        let command = args.next().unwrap();
        #[cfg(unix)]
        return if command == "export-diagnostics" {
            usb::export(args.collect())
        } else {
            usb::run(args.collect(), command == "install-sleep-image")
        };
        #[cfg(not(unix))]
        return Err(format!("{} requires macOS or Linux", command.to_string_lossy()).into());
    }
    if let Some(mode @ ("--opds" | "--opds-device" | "--tailscale-opds" | "--tailscale-device")) =
        args.peek().and_then(|arg| arg.to_str())
    {
        #[cfg(not(feature = "networking"))]
        return Err(format!("{mode} requires a build with --features networking").into());
        #[cfg(feature = "networking")]
        {
            use sinopia::networking::{Cancellation, opds::ImportTarget, run_catalog};
            let target = match mode {
                "--opds-device" | "--tailscale-device" => ImportTarget::Device,
                _ => ImportTarget::Desktop,
            };
            let tailscale = mode.starts_with("--tailscale-");
            args.next();
            let (Some(endpoint), Some(directory), None) = (args.next(), args.next(), args.next())
            else {
                return Err("usage: sinopia (--opds | --opds-device | --tailscale-opds | --tailscale-device) URL DIRECTORY".into());
            };
            let directory = PathBuf::from(directory);
            if !directory.is_dir() {
                return Err("choose an existing library directory".into());
            }
            let endpoint = endpoint.to_str().ok_or("invalid catalog URL")?;
            let cancel = Cancellation::default();
            let signal = cancel.clone();
            ctrlc::set_handler(move || signal.cancel())?;
            return run_catalog(endpoint, &directory, &cancel, target, tailscale);
        }
    }
    let mut profile = None;
    let mut card = None;
    let mut book = None;
    let mut epub = None;
    let mut chapter = None;
    let mut limits = EpubLimits::default();
    let mut chapter_limit = None;
    let mut types = typography::Overrides::default();
    let mut page = None;
    let mut format = PixelFormat::Gray8;
    let mut budget = None;
    let mut output = None;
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
            Some("--profile") => {
                profile = Some(value()?.into_string().map_err(|_| "invalid profile")?)
            }
            Some("--text" | "--epub") => {
                epub = Some(arg == "--epub");
                if book.is_some() {
                    return Err("expected a single book".into());
                }
                book = Some(PathBuf::from(value()?));
            }
            Some("--embedded-limits") => limits = sinopia_reader::Limits::embedded().epub,
            Some("--chapter-limit") => chapter_limit = Some(value()?.to_string_lossy().parse()?),
            Some("--chapter") => chapter = Some(value()?.to_string_lossy().parse::<usize>()?),
            Some("--font") => types.font = Some(PathBuf::from(value()?)),
            Some("--typeface") => {
                types.builtin = Some(match value()?.to_str() {
                    Some("serif") => 0,
                    Some("sans") => 1,
                    _ => return Err("expected --typeface serif or sans".into()),
                });
            }
            Some("--book-settings") => types.per_book = true,
            Some("--font-size") => types.size = Some(value()?.to_string_lossy().parse::<u16>()?),
            Some("--margin") => types.margin = Some(value()?.to_string_lossy().parse()?),
            Some("--margin-left") => types.layout.left = Some(value()?.to_string_lossy().parse()?),
            Some("--margin-right") => {
                types.layout.right = Some(value()?.to_string_lossy().parse()?)
            }
            Some("--margin-top") => types.layout.top = Some(value()?.to_string_lossy().parse()?),
            Some("--margin-bottom") => {
                types.layout.bottom = Some(value()?.to_string_lossy().parse()?)
            }
            Some("--paragraph-gap") => {
                types.paragraph_gap_set = true;
                types.layout.paragraph_gap = value()?.to_string_lossy().parse()?
            }
            Some("--indent") => {
                types.indent_set = true;
                types.layout.indent = value()?.to_string_lossy().parse()?
            }
            Some("--bold") => types.layout.bold = true,
            Some("--hyphenate") => types.layout.hyphenate = true,
            Some("--justify") => types.justify = true,
            Some("--line-gap") => types.line_gap = Some(value()?.to_string_lossy().parse()?),
            Some("--page") => page = Some(value()?.to_string_lossy().parse::<usize>()?),
            Some("--card") => {
                card = Some(match value()?.to_str() {
                    Some("cover") => Card::Cover,
                    Some("resolution") => Card::Resolution,
                    _ => return Err("expected --card cover or resolution".into()),
                });
            }
            Some("--pixel-format") => {
                format = match value()?.to_str() {
                    Some("gray8") => PixelFormat::Gray8,
                    Some("mono1") => PixelFormat::Mono1,
                    _ => return Err("expected pixel format gray8 or mono1".into()),
                };
            }
            Some("--frame-budget") => budget = Some(value()?.to_string_lossy().parse::<usize>()?),
            Some("--output") => output = Some(PathBuf::from(value()?)),
            _ if !arg.to_string_lossy().starts_with('-') && book.is_none() => {
                book = Some(PathBuf::from(arg));
            }
            _ => return Err(format!("unknown option {} (see --help)", arg.display()).into()),
        }
    }

    if types.font.is_some() && types.builtin.is_some() {
        return Err("choose either --font or --typeface".into());
    }
    if let Some(bytes) = chapter_limit {
        limits.chapter_bytes = bytes;
    }
    if book.is_some() && card.is_some() {
        return Err("choose either a book or a calibration card".into());
    }
    if chapter.is_some() && page.is_some() {
        return Err("choose either --chapter or --page".into());
    }
    if book.is_none() && (chapter.is_some() || types.any() || page.is_some()) {
        return Err("reading options require a book".into());
    }

    #[cfg(feature = "window")]
    let mode = if output.is_none() && card.is_none() && profile.is_none() && budget.is_none() {
        window::WindowMode::Fluid
    } else {
        window::WindowMode::Fixed
    };
    #[cfg(feature = "window")]
    let fluid = mode == window::WindowMode::Fluid;
    #[cfg(not(feature = "window"))]
    let fluid = false;

    #[cfg(feature = "window")]
    let diagrams = profile.is_none() && card.is_none() && budget.is_none();
    let (_profile_label, width, height, default_size, default_budget) = if fluid {
        #[cfg(feature = "window")]
        {
            (
                "desktop".to_owned(),
                window::FLUID_INITIAL_WIDTH,
                window::FLUID_INITIAL_HEIGHT,
                24,
                window::MAX_FLUID_FRAME_BYTES,
            )
        }
        #[cfg(not(feature = "window"))]
        unreachable!()
    } else {
        let name = profile.unwrap_or_else(|| "x4-pro".to_owned());
        let (width, height, default_size) = match name.as_str() {
            "x4-pro" => (480, 800, 24),
            "waveshare" => (800, 480, 24),
            "pw5" => (1236, 1648, 42),
            "pw6" => (1264, 1680, 44),
            _ => return Err(format!("unknown profile {name} (see --help)").into()),
        };
        (name, width, height, default_size, usize::MAX)
    };
    let frame = Frame::with_format(width, height, format, budget.unwrap_or(default_budget))?;
    #[cfg(feature = "window")]
    let mut store = output.is_none().then(progress::local_store).flatten();
    #[cfg(feature = "window")]
    let explicit_start = page.is_some() || chapter.is_some();
    let export =
        |view: &dyn View, mut frame: Frame, _reader: Option<&TextReader<'_>>| -> Result<()> {
            let Some(path) = &output else {
                return Err("this build requires --output PATH (window feature disabled)".into());
            };
            view.render(&mut frame);
            #[cfg(feature = "window")]
            if let Some(reader) = _reader {
                progress::draw_figures(reader, &mut frame);
            }
            if path.as_os_str() == "-" {
                Pgm(io::stdout().lock()).present(&frame)?;
            } else {
                Pgm(File::create(path)?).present(&frame)?;
            }
            Ok(())
        };
    let Some(path) = book else {
        #[cfg(feature = "window")]
        if output.is_none() {
            if let Some(mut card) = card {
                return window::run(_profile_label, mode, &mut card, frame);
            }
            let settings = typography::settings_dir();
            let typography =
                typography::Typography::load(&frame, default_size, types, settings.clone())?;
            let options = library::reader::Options {
                typography: &typography,
                limits,
            };
            let open = |file: &std::path::Path, panel: &Frame, scale: u16, expected| {
                options.open_edition(
                    (file, expected),
                    panel,
                    scale,
                    progress::local_store(),
                    || local_cache(false),
                    progress::statistics::Statistics::local(),
                )
            };
            #[cfg(not(target_os = "macos"))]
            if let Some(dir) = settings
                .as_deref()
                .and_then(library::state::load_library_dir)
            {
                let mut browser =
                    library::Browser::new(dir, |file, frame, scale| open(file, frame, scale, None));
                return window::run(_profile_label, mode, &mut browser, frame);
            }
            let mut launcher = launcher::Launcher::welcome(settings, open);
            #[cfg(target_os = "macos")]
            launcher.launch_session();
            return window::run(_profile_label, mode, &mut launcher, frame);
        }
        return export(&card.unwrap_or_default(), frame, None);
    };
    let settings = output.is_none().then(typography::settings_dir).flatten();
    let typography = typography::Typography::load(&frame, default_size, types, settings.clone())?;
    if path.is_dir() {
        if output.is_some() || epub.is_some() || chapter.is_some() || page.is_some() {
            return Err("directory mode requires a window and no file-specific options".into());
        }
        #[cfg(feature = "window")]
        {
            let options = library::reader::Options {
                typography: &typography,
                limits,
            };
            let mut browser = library::Browser::new(path, |file, panel, scale| {
                options.open_scaled(
                    file,
                    panel,
                    scale,
                    progress::local_store(),
                    || local_cache(false),
                    progress::statistics::Statistics::local(),
                )
            });
            return window::run(_profile_label, mode, &mut browser, frame);
        }
        #[cfg(not(feature = "window"))]
        return Err("directory mode requires the window feature".into());
    }
    let mut file =
        BufReader::new(File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?);
    let epub = match epub {
        Some(format) => format,
        None => {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
                || file.fill_buf()?.starts_with(b"PK\x03\x04")
        }
    };
    let (bytes, style) = typography.layout();
    #[cfg(feature = "window")]
    let mut resume = None;
    let reader = if epub {
        let publication = Publication::with_limits(FileReader::from(file.into_inner()), limits)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        #[cfg(feature = "window")]
        let publication = if diagrams {
            publication.with_illustrations()
        } else {
            publication
        };
        let publication = match local_cache(output.is_some()) {
            Some(cache) => publication.with_cache(cache),
            None => publication,
        };
        if let Some(n) = chapter
            && !(1..=publication.spine().len()).contains(&n)
        {
            return Err(format!(
                "chapter must be between 1 and {}",
                publication.spine().len()
            )
            .into());
        }
        #[cfg(feature = "window")]
        if !explicit_start && let Some(store) = store.as_mut() {
            resume = progress::resume_epub(&publication, store);
        }
        let index = chapter.unwrap_or(1) - 1;
        #[cfg(feature = "window")]
        let index = resume
            .and_then(|p| p.chapter)
            .map(|i| i as usize)
            .unwrap_or(index);
        TextReader::from_publication(publication.into(), index, bytes, &frame, style)?
    } else {
        if chapter.is_some() {
            return Err("--chapter requires an EPUB".into());
        }
        let mut text = String::new();
        file.read_to_string(&mut text)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        TextReader::new(text, bytes, &frame, style)?
    };
    let mut reader = typography.configure(reader)?;
    #[cfg(feature = "window")]
    if output.is_none() {
        let book_id = reader.book_id();
        let screen = open_screen(reader, &typography, page)?;
        let view = progress::ReadingView::new(
            screen,
            store,
            explicit_start,
            resume,
            progress::statistics::Statistics::local(),
        )?
        .with_typography(&typography)
        .with_progress_path(&path);
        let options = library::reader::Options {
            typography: &typography,
            limits,
        };
        if !explicit_start {
            library::remember_open(library::state::directory().as_deref(), &path, book_id);
        }
        let mut launcher = launcher::Launcher::single_book(
            Box::new(view),
            Some(path),
            Some(book_id),
            settings,
            move |file, panel, scale| {
                options.open_scaled(
                    file,
                    panel,
                    scale,
                    progress::local_store(),
                    || local_cache(false),
                    progress::statistics::Statistics::local(),
                )
            },
        );
        return window::run(_profile_label, mode, &mut launcher, frame);
    }
    seek_page(&mut reader, page.unwrap_or(1))?;
    export(&reader, frame, Some(&reader))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("sinopia: {error}");
            ExitCode::FAILURE
        }
    }
}
