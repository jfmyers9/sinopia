//! Reading session on a mounted card. The board owns the mount and the display.
//! Keep the active book while browsing a bounded window of EPUB metadata.
mod library;
use crate::{
    DEFAULT_SIZE, FONT, sample_screen,
    waveshare::{Button, SIZES, dispatch},
};
use alloc::{
    boxed::Box,
    format,
    rc::Rc,
    string::{String, ToString},
};
use library::Browser;
pub use library::Shelf;
use sinopia_core::{
    BookId, Display, Frame, ProgressStore, Publication, TextReader, TextStyle,
    controls::{Change, ReaderScreen},
};
use sinopia_reader::{Limits, Session as ReaderSession};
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

pub struct Session<'a> {
    policy: ReaderSession,
    screen: ReaderScreen<'static>,
    path: Option<PathBuf>,
    card: Option<Card<'a>>,
    browser: Option<Browser>,
}

struct Card<'a> {
    root: &'a Path,
    progress: FileProgressStore,
}

impl Card<'_> {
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

    fn save_size(&self, book: BookId, size: u16) -> io::Result<()> {
        let path = self.size_path(book);
        fs::create_dir_all(self.root.join(SIZE_DIR))?;
        fat::save(&path, &size.to_string(), decode_size)
    }
}

impl<'a> Session<'a> {
    /// Pass None for the flash-only diagnostic or when the slot is unavailable.
    pub fn open(
        root: Option<&'a Path>,
        frame: &Frame,
        mut checkpoint: impl FnMut(&str),
    ) -> Result<Self> {
        let card = root.map(|root| Card {
            root,
            progress: FileProgressStore::on_fat(root.join("Sinopia")),
        });
        if let Some(storage) = &card {
            match discover(storage, frame) {
                Ok(Some((screen, path))) => {
                    checkpoint("restored");
                    return Ok(Self {
                        policy: ReaderSession::default(),
                        screen,
                        path: Some(path),
                        card,
                        browser: None,
                    });
                }
                Ok(None) => println!("SD no readable EPUB"),
                Err(error) => println!("SD scan failed {error}"),
            }
        }
        println!("BOOK bundled sample");
        Ok(Self {
            policy: ReaderSession::default(),
            screen: sample_screen(frame, checkpoint)?,
            path: None,
            card,
            browser: None,
        })
    }

    pub fn reader(&self) -> &TextReader<'static> {
        self.screen.reader()
    }

    pub fn screen(&self) -> &ReaderScreen<'static> {
        &self.screen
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
        if last_name(card.root).is_ok_and(|last| last == name) {
            return;
        }
        let write = || -> io::Result<()> {
            fs::create_dir_all(card.root.join("Sinopia"))?;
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
        if self.library_open() {
            return self.browse(frame, display, button);
        }
        let command = button.command(self.screen.menu_open());
        let (change, effects) =
            dispatch(&mut self.policy, &mut self.screen, frame, display, command)?;
        if change == Change::Exit {
            return self.browse(frame, display, button);
        }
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
            && let Err(error) = card.save_size(book, self.screen.size())
        {
            println!("SD size save failed after {change:?}: {error}");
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

// Resume without constructing a catalog or trusting the saved name as a path.
fn discover(
    card: &Card<'_>,
    frame: &Frame,
) -> io::Result<Option<(ReaderScreen<'static>, PathBuf)>> {
    let directory = book_dir(card.root);
    let candidate = |path: PathBuf| match open_epub(&path, frame, card) {
        Ok(screen) => {
            println!("BOOK {} id={}", path.display(), screen.reader().book_id());
            Some((screen, path))
        }
        Err(error) => {
            println!("SD skipping {} {error}", path.display());
            None
        }
    };
    if let Ok(last) = last_name(card.root) {
        for entry in EpubFiles::open(&directory)? {
            let path = entry?;
            if path.file_name().is_some_and(|name| name == last.as_str()) {
                if let Some(book) = candidate(path) {
                    return Ok(Some(book));
                }
                break;
            }
        }
    }
    for entry in EpubFiles::open(&directory)? {
        if let Some(book) = candidate(entry?) {
            return Ok(Some(book));
        }
    }
    Ok(None)
}

fn decode_size(text: &str) -> Option<u16> {
    text.trim().parse().ok().filter(|size| SIZES.contains(size))
}

fn last_name(root: &Path) -> io::Result<String> {
    let mut name = String::new();
    File::open(root.join("Sinopia/last.txt"))?
        .take(1024)
        .read_to_string(&mut name)?;
    Ok(name)
}

fn open_epub(path: &Path, frame: &Frame, card: &Card<'_>) -> Result<ReaderScreen<'static>> {
    let source = ReadSeekReader::new(File::open(path)?);
    let book = Rc::new(Publication::with_limits(source, Limits::embedded().epub)?);
    let id = book.book_id();
    let size = card.load_size(id);
    let open = |chapter| {
        TextReader::from_publication(book.clone(), chapter, FONT, frame, TextStyle::new(size))
            .map(|reader| ReaderScreen::new(reader, FONT, size))
    };
    // Start at the saved spine item without paginating preceding chapters.
    match card.progress.load(id) {
        Ok(Some(pos)) => {
            if let Some(index) = pos.chapter
                && let Ok(mut screen) = open(index as usize)
                && screen.reader().chapter_index() == Some(index as usize)
                && screen.restore(pos).unwrap_or(false)
            {
                return Ok(screen);
            }
            println!("SD stale position, opening first page");
        }
        Err(error) => println!("SD progress load failed {error}"),
        Ok(None) => {}
    }
    Ok(open(0)?)
}
