//! Reading session on a mounted card. The board owns the mount and the display.
//! Keep the active book while browsing a bounded window of EPUB metadata.
mod library;
mod tools;
mod touch;
use crate::{
    DEFAULT_SIZE, FONT, sample_screen,
    waveshare::{Button, SIZES, dispatch, render_screen},
};
use alloc::{
    boxed::Box,
    format,
    rc::Rc,
    string::{String, ToString},
};
use library::Browser;
pub use library::{Shelf, ShelfLabels};
use sinopia_core::{
    BookId, Display, EpubError, Frame, ProgressStore, Publication, ReadingPosition, TextReader,
    TextStyle,
    controls::{Change, ReaderScreen, TypeLabels, TypeSettings},
};
use sinopia_device::{
    Tools,
    typography::{self, Fonts},
};
use sinopia_reader::{Effects, Limits, Refresh, Session as ReaderSession};
use sinopia_storage::{FileProgressStore, ReadSeekReader, fat, library::EpubFiles};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    println,
};

type Result<T> = core::result::Result<T, Box<dyn core::error::Error>>;

// The FAT adapter replaces extensions for temporary files. Keep a separate
// directory so a size record cannot share staging or backup with progress.
const SIZE_DIR: &str = "Sinopia/sizes";
const LAST_ID: &str = "Sinopia/last.id";
static FONTS: Fonts<'static> = Fonts(FONT);

pub struct Session<'a> {
    policy: ReaderSession,
    tools: Tools,
    displayed: Option<ReadingPosition>,
    screen: ReaderScreen<'static>,
    path: Option<PathBuf>,
    card: Option<Card<'a>>,
    browser: Option<Browser>,
    button_labels: fn() -> TypeLabels<'static>,
}

fn three_button_labels() -> TypeLabels<'static> {
    TypeLabels {
        smaller: "↑−",
        larger: "↓+",
        apply: "Hold Up+Down for row",
        cancel: "Mid · tap set / hold cancel",
    }
}

struct Card<'a> {
    root: &'a Path,
    progress: FileProgressStore,
}

fn card_tools(root: &Path) -> Tools {
    Tools::new(Some(&root.join("Sinopia")))
}

impl<'a> Card<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            progress: FileProgressStore::on_fat(root.join("Sinopia")),
        }
    }

    fn size_path(&self, book: BookId) -> PathBuf {
        self.root.join(SIZE_DIR).join(format!("{book}.txt"))
    }

    fn load_size(&self, book: BookId) -> u16 {
        let load = |path: PathBuf| match fat::load(&path, decode_size) {
            Ok(size) => size,
            Err(error) => {
                println!("SD size load failed {} {error}", path.display());
                None
            }
        };
        load(self.size_path(book))
            .or_else(|| load(self.root.join("Sinopia/size.txt")))
            .unwrap_or(DEFAULT_SIZE)
    }

    fn save_settings(&self, book: BookId, settings: TypeSettings) -> io::Result<()> {
        let path = self.size_path(book);
        fs::create_dir_all(self.root.join(SIZE_DIR))?;
        fat::save(&path, &settings.style.font_size.to_string(), decode_size)?;
        typography::save(&self.root.join("Sinopia"), book, settings)
    }
}

impl<'a> Session<'a> {
    /// Pass None for the flash-only diagnostic or when the slot is unavailable.
    pub fn open(
        root: Option<&'a Path>,
        frame: &Frame,
        mut checkpoint: impl FnMut(&str),
    ) -> Result<Self> {
        let card = if let Some(root) = root {
            let storage = Card::new(root);
            match discover(&storage, frame, Fallback::FirstReadable) {
                Ok(Some((screen, path))) => {
                    checkpoint("restored");
                    return Ok(Self::reading(storage, path, screen));
                }
                Ok(None) => println!("SD no readable EPUB"),
                Err(error) => println!("SD scan failed {error}"),
            }
            Some(storage)
        } else {
            None
        };
        println!("BOOK bundled sample");
        Ok(Self::unselected(card, sample_screen(frame, checkpoint)?))
    }

    fn unselected(card: Option<Card<'a>>, screen: ReaderScreen<'static>) -> Self {
        Self {
            policy: ReaderSession::default(),
            tools: Tools::new(None),
            displayed: None,
            screen,
            path: None,
            card,
            browser: None,
            button_labels: three_button_labels,
        }
    }

    /// Resume a remembered selection only. A root shelf needs no open EPUB
    /// or reading history until the user selects a book and presentation succeeds.
    pub(crate) fn mounted(
        root: &'a Path,
        frame: &Frame,
        button_labels: fn() -> TypeLabels<'static>,
    ) -> Result<Self> {
        let card = Card::new(root);
        let mut session = match discover(&card, frame, Fallback::Shelf) {
            Ok(Some((screen, path))) => Self::reading(card, path, screen),
            missing => {
                if let Err(error) = missing {
                    println!("SD scan failed {error}");
                }
                // Session always owns a screen. Keep it empty and unreachable
                // from Back on the root shelf, even on a card without books.
                let reader = TextReader::new("", FONT, frame, TextStyle::new(DEFAULT_SIZE))?;
                Self::unselected(Some(card), ReaderScreen::new(reader, FONT, DEFAULT_SIZE))
            }
        };
        session.button_labels = button_labels;
        Ok(session)
    }

    fn reading(card: Card<'a>, path: PathBuf, screen: ReaderScreen<'static>) -> Self {
        Self {
            policy: ReaderSession::default(),
            tools: card_tools(card.root),
            displayed: None,
            screen,
            path: Some(path),
            card: Some(card),
            browser: None,
            button_labels: three_button_labels,
        }
    }

    /// Open one published file on a single-writer virtual card. Never fall
    /// back to another book. Call presented() only after the first refresh.
    #[cfg(not(target_os = "espidf"))]
    pub fn open_book(root: &'a Path, book: &Path, frame: &Frame) -> Result<Self> {
        let books = root.join("Books");
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "Expected a card EPUB");
        let name = book.file_name().ok_or_else(invalid)?;
        let parent = book.parent().ok_or_else(invalid)?;
        // The importer returns an absolute path. Keep the same spelling as
        // the shelf cursor so it can highlight the file on a later window.
        if name.as_encoded_bytes().starts_with(b".")
            || !book
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
            || !root.symlink_metadata()?.is_dir()
            || !books.symlink_metadata()?.is_dir()
            || (parent != books && parent != books.canonicalize()?)
        {
            return Err(invalid().into());
        }
        let meta = book.symlink_metadata()?;
        if !meta.is_file() {
            return Err(invalid().into());
        }
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
            return Err(invalid().into());
        }
        let path = books.join(name);
        let card = Card::new(root);
        let screen = open_epub(&path, frame, &card, |_| true)?.ok_or_else(invalid)?;
        Ok(Self::reading(card, path, screen))
    }

    pub fn reader(&self) -> &TextReader<'static> {
        self.screen.reader()
    }

    pub fn screen(&self) -> &ReaderScreen<'static> {
        &self.screen
    }

    /// The last acknowledged anchor, even if the pending frame was rejected.
    pub fn displayed(&self) -> Option<ReadingPosition> {
        self.displayed
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Remember only a successfully displayed selection. A read-only card
    /// can still be used for the entire session.
    pub fn remember_book(&self) {
        let (Some(card), Some(path)) = (&self.card, &self.path) else {
            return;
        };
        let name = path.file_name().unwrap().to_string_lossy();
        let write = || -> io::Result<()> {
            let id = self.reader().book_id().to_string();
            let path = card.root.join(LAST_ID);
            // Publish identity first. A reset before the filename update
            // leaves a stale hint, which discovery verifies against the ID.
            if fat::load(&path, decode_id)?.as_ref() != Some(&id) {
                fs::create_dir_all(card.root.join("Sinopia"))?;
                fat::save(&path, &id, decode_id)?;
            }
            if last_name(card.root).is_ok_and(|last| last == name) {
                return Ok(());
            }
            let mut file = File::create(card.root.join("Sinopia/last.txt"))?;
            file.write_all(name.as_bytes())?;
            file.sync_all()
        };
        if let Err(error) = write() {
            println!("SD cannot remember selection {error}");
        }
    }

    /// Only persist changes after the panel has acknowledged the new frame.
    pub fn press<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        button: Button,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        self.press_with_shelf_labels(frame, display, button, &ShelfLabels::BUTTONS)
    }

    /// Use host-specific shelf hints without changing dispatch or persistence.
    pub fn press_with_shelf_labels<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        button: Button,
        labels: &ShelfLabels,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        if !self.policy.accepts_input() {
            return Ok(Change::None);
        }
        if self.library_open() {
            return self.browse(frame, display, button, labels);
        }
        let previous = self.screen.anchor();
        let (change, effects) = if button == Button::Tools && self.screen.menu_open() {
            let change = self.screen.cycle_type_field();
            (change, self.policy.changed(change))
        } else if self.tools.active() || button == Button::Tools {
            return self.press_tools(frame, display, button);
        } else {
            let command = button.command(self.screen.menu_open());
            dispatch(&mut self.policy, &mut self.screen, frame, command)?
        };
        if change == Change::Exit {
            return self.browse(frame, display, button, labels);
        }
        let labels = (self.button_labels)();
        self.show_reader(frame, display, previous, change, effects, labels)
    }

    fn show_reader<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        previous: ReadingPosition,
        change: Change,
        effects: Effects,
        labels: TypeLabels<'_>,
    ) -> Result<Change>
    where
        D::Error: core::error::Error + 'static,
    {
        if effects.refresh == Refresh::None {
            return Ok(change);
        }
        if self.path.is_some() && self.screen.menu_open() {
            self.screen.render_with_labels(frame, FONT, labels)?;
        } else {
            render_screen(&self.screen, frame)?;
        }
        display.present(frame)?;
        self.acknowledge(previous, effects);
        let (Some(card), Some(_)) = (&mut self.card, &self.path) else {
            return Ok(change);
        };
        let book = self.screen.reader().book_id();
        if effects.save_position
            && let Err(error) = card.progress.save(book, self.screen.anchor())
        {
            println!("SD position save failed after {change:?}: {error}");
        }
        if effects.save_settings
            && let Err(error) = card.save_settings(book, self.screen.settings())
        {
            println!("SD typography save failed after {change:?}: {error}");
        }
        Ok(change)
    }
}

fn book_dir(root: &Path) -> PathBuf {
    let books = root.join("Books");
    if books.is_dir() {
        books
    } else {
        root.to_path_buf()
    }
}

enum Fallback {
    FirstReadable,
    Shelf,
}

// Resume without constructing a catalog or trusting the saved name as a path.
fn discover(
    card: &Card<'_>,
    frame: &Frame,
    fallback: Fallback,
) -> io::Result<Option<(ReaderScreen<'static>, PathBuf)>> {
    let directory = book_dir(card.root);
    let candidate =
        |path: PathBuf, expected: Option<&str>| match open_epub(&path, frame, card, |id| {
            expected.is_none_or(|saved| id.to_string() == saved)
        }) {
            Ok(Some(screen)) => {
                println!("BOOK {} id={}", path.display(), screen.reader().book_id());
                Some((screen, path))
            }
            Ok(None) => None,
            Err(error) => {
                println!("SD skipping {} {error}", path.display());
                None
            }
        };
    let id = fat::load(&card.root.join(LAST_ID), decode_id).unwrap_or_else(|error| {
        println!("SD selection load failed {error}");
        None
    });
    let hint = last_name(card.root).ok();
    let hinted = |path: &Path| {
        hint.as_deref()
            .is_some_and(|name| path.file_name().is_some_and(|file| file == name))
    };
    if hint.is_some() {
        for entry in EpubFiles::open(&directory)? {
            let path = entry?;
            if hinted(&path) {
                if let Some(book) = candidate(path, id.as_deref()) {
                    return Ok(Some(book));
                }
                break;
            }
        }
    }
    // A different publication may now occupy the old name. Check other
    // packages one at a time before falling back to directory order.
    if let Some(id) = id {
        for entry in EpubFiles::open(&directory)? {
            let path = entry?;
            if !hinted(&path)
                && let Some(book) = candidate(path, Some(&id))
            {
                return Ok(Some(book));
            }
        }
    }
    if matches!(fallback, Fallback::FirstReadable) {
        for entry in EpubFiles::open(&directory)? {
            if let Some(book) = candidate(entry?, None) {
                return Ok(Some(book));
            }
        }
    }
    Ok(None)
}

fn decode_size(text: &str) -> Option<u16> {
    text.trim().parse().ok().filter(|size| SIZES.contains(size))
}

fn decode_id(text: &str) -> Option<String> {
    (text.len() == 16 && text.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| text.to_ascii_lowercase())
}

fn last_name(root: &Path) -> io::Result<String> {
    let mut name = String::new();
    File::open(root.join("Sinopia/last.txt"))?
        .take(1024)
        .read_to_string(&mut name)?;
    Ok(name)
}

fn open_epub(
    path: &Path,
    frame: &Frame,
    card: &Card<'_>,
    matches: impl FnOnce(BookId) -> bool,
) -> Result<Option<ReaderScreen<'static>>> {
    let source = ReadSeekReader::new(File::open(path)?);
    let book = Publication::with_limits(source, Limits::embedded().epub)?;
    let id = book.book_id();
    // Mismatches need no progress lookup, chapter decompression or layout.
    if !matches(id) {
        return Ok(None);
    }
    let book = Rc::new(book);
    let size = card.load_size(id);
    let settings = typography::load(&card.root.join("Sinopia"), id, size);
    let open = |chapter| open_chapter(&book, frame, chapter, settings, size);
    // Start at the saved spine item without paginating preceding chapters.
    match card.progress.load(id) {
        Ok(Some(pos)) => {
            if let Some(index) = pos.chapter
                && let Ok(mut screen) = open(index as usize)
                && screen.reader().chapter_index() == Some(index as usize)
                && screen.restore(pos).unwrap_or(false)
            {
                return Ok(Some(screen));
            }
            println!("SD stale position, opening first page");
        }
        Err(error) => println!("SD progress load failed {error}"),
        Ok(None) => {}
    }
    Ok(Some(open(0)?))
}

fn open_chapter(
    book: &Rc<Publication<'static>>,
    frame: &Frame,
    chapter: usize,
    settings: TypeSettings,
    legacy_size: u16,
) -> core::result::Result<ReaderScreen<'static>, EpubError> {
    let settings = if SIZES.contains(&settings.style.font_size) {
        settings
    } else {
        TypeSettings {
            font: 0,
            style: TextStyle::new(legacy_size),
        }
    };
    FONTS.open(book, chapter, frame, settings, DEFAULT_SIZE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BOOK, checksum};

    #[test]
    fn opening_a_saved_chapter_uses_the_selected_face_or_a_safe_legacy_layout() {
        let mut frame = crate::waveshare::framebuffer().unwrap();
        let book = Rc::new(Publication::with_limits(BOOK, Limits::embedded().epub).unwrap());
        let legacy = TypeSettings {
            font: 0,
            style: TextStyle::new(28),
        };
        let original = open_chapter(&book, &frame, 1, legacy, 28).unwrap();
        let anchor = original.anchor();
        render_screen(&original, &mut frame).unwrap();
        let serif = checksum(&frame);
        drop(original);

        let sans = TypeSettings { font: 1, ..legacy };
        let screen = open_chapter(&book, &frame, 1, sans, 28).unwrap();
        assert_eq!(screen.settings(), sans);
        render_screen(&screen, &mut frame).unwrap();
        assert_ne!(checksum(&frame), serif);
        drop(screen);

        for invalid in [
            TypeSettings {
                font: usize::MAX,
                ..legacy
            },
            TypeSettings {
                style: TextStyle::new(65),
                ..sans
            },
            TypeSettings {
                style: TextStyle {
                    margin: 240,
                    ..legacy.style
                },
                ..sans
            },
        ] {
            let screen = open_chapter(&book, &frame, 1, invalid, 28).unwrap();
            assert_eq!(screen.settings(), legacy);
            assert_eq!(screen.anchor(), anchor);
            render_screen(&screen, &mut frame).unwrap();
            assert_eq!(checksum(&frame), serif);
        }
    }
}
