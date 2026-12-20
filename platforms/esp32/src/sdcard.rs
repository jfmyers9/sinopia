//! Reading session on a mounted card. The board owns the mount and the display.
//! Only the active book and a directory cursor are needed, even on a large card.
use crate::{FONT, sample_reader, waveshare::turn_page};
use alloc::{boxed::Box, rc::Rc, string::String};
use sinopia_core::{
    Display, EpubLimits, Frame, Input, ProgressStore, Publication, TextReader, TextStyle, View,
};
use sinopia_storage::{FileProgressStore, ReadSeekReader};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    println,
};

type Result<T> = core::result::Result<T, Box<dyn core::error::Error>>;

pub struct Session<'a> {
    reader: TextReader<'a>,
    card: Option<CardBook<'a>>,
}

struct CardBook<'a> {
    root: &'a Path,
    path: PathBuf,
    progress: FileProgressStore,
}

impl<'a> Session<'a> {
    /// Pass None for the flash-only diagnostic or when the slot is unavailable.
    pub fn open(
        root: Option<&'a Path>,
        frame: &Frame,
        mut checkpoint: impl FnMut(&str),
    ) -> Result<Self> {
        if let Some(root) = root {
            match Self::discover(root, None, frame) {
                Ok(Some(session)) => {
                    checkpoint("restored");
                    return Ok(session);
                }
                Ok(None) => println!("SD no readable EPUB"),
                Err(error) => println!("SD scan failed {error}"),
            }
        }
        println!("BOOK bundled sample");
        Ok(Self {
            reader: sample_reader(frame, checkpoint)?,
            card: None,
        })
    }

    pub fn reader(&self) -> &TextReader<'a> {
        &self.reader
    }

    pub fn path(&self) -> Option<&Path> {
        self.card.as_ref().map(|card| card.path.as_path())
    }

    /// Use the directory's native order. Scan past the current book and
    /// wrap once. Never treat a path from the last-book hint as trusted.
    fn discover(root: &'a Path, current: Option<&Path>, frame: &Frame) -> io::Result<Option<Self>> {
        let books = root.join("Books");
        let dir = if books.is_dir() {
            books.as_path()
        } else {
            root
        };
        let mut entries = fs::read_dir(dir)?;
        if let Some(current) = current {
            for entry in entries.by_ref() {
                if entry?.path() == current {
                    break;
                }
            }
        } else if let Ok(last) = last_name(root) {
            for entry in entries.by_ref() {
                let entry = entry?;
                if entry.file_name() == last.as_str() {
                    if let Some(book) = Self::candidate(root, entry, frame) {
                        return Ok(Some(book));
                    }
                    break;
                }
            }
            entries = fs::read_dir(dir)?;
        }
        for entry in entries {
            if let Some(book) = Self::candidate(root, entry?, frame) {
                return Ok(Some(book));
            }
        }
        if let Some(current) = current {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                if entry.path() == current {
                    break;
                }
                if let Some(book) = Self::candidate(root, entry, frame) {
                    return Ok(Some(book));
                }
            }
        }
        Ok(None)
    }

    fn candidate(root: &'a Path, entry: fs::DirEntry, frame: &Frame) -> Option<Self> {
        let path = entry.path();
        if !path.extension()?.eq_ignore_ascii_case("epub")
            || entry.file_name().as_encoded_bytes().starts_with(b".")
            || !entry.file_type().ok()?.is_file()
        {
            return None;
        }
        let progress = FileProgressStore::on_fat(root.join("Sinopia"));
        match open_epub(&path, frame, &progress) {
            Ok(reader) => {
                println!("BOOK {} id={}", path.display(), reader.book_id());
                Some(Self {
                    reader,
                    card: Some(CardBook {
                        root,
                        path,
                        progress,
                    }),
                })
            }
            Err(error) => {
                println!("SD skipping {} {error}", path.display());
                None
            }
        }
    }

    /// Remember only a successfully displayed selection. A read-only card
    /// can still be used for the entire session.
    pub fn remember_book(&self) {
        let Some(card) = &self.card else { return };
        let name = card.path.file_name().unwrap().to_string_lossy();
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

    pub fn next_book<D: Display>(&mut self, frame: &mut Frame, display: &mut D) -> Result<bool>
    where
        D::Error: core::error::Error + 'static,
    {
        let Some(card) = &self.card else {
            return Ok(false);
        };
        let next = match Self::discover(card.root, Some(&card.path), frame) {
            Ok(Some(next)) => next,
            Ok(None) => return Ok(false),
            Err(error) => {
                println!("SD scan failed {error}");
                return Ok(false);
            }
        };
        next.reader.render(frame);
        display.present(frame)?;
        next.remember_book();
        *self = next;
        Ok(true)
    }

    pub fn turn<D: Display>(
        &mut self,
        frame: &mut Frame,
        display: &mut D,
        input: Input,
    ) -> Result<bool>
    where
        D::Error: core::error::Error + 'static,
    {
        if !turn_page(&mut self.reader, frame, display, input)? {
            return Ok(false);
        }
        if let Some(card) = &mut self.card
            && let Err(error) = card
                .progress
                .save(self.reader.book_id(), self.reader.position())
        {
            println!("SD progress save failed {error}");
        }
        Ok(true)
    }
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
    progress: &FileProgressStore,
) -> Result<TextReader<'static>> {
    let source = ReadSeekReader::new(File::open(path)?);
    let book = Rc::new(Publication::with_limits(source, EpubLimits::embedded())?);
    let open = |chapter| {
        TextReader::from_publication(book.clone(), chapter, FONT, frame, TextStyle::new(24))
    };
    // Start at the saved spine item without paginating preceding chapters.
    match progress.load(book.book_id()) {
        Ok(Some(pos)) => {
            if let Some(index) = pos.chapter
                && let Ok(mut reader) = open(index as usize)
                && reader.chapter_index() == Some(index as usize)
                && reader.try_restore_position(pos).unwrap_or(false)
            {
                return Ok(reader);
            }
            println!("SD stale position, opening first page");
        }
        Err(error) => println!("SD progress load failed {error}"),
        Ok(None) => {}
    }
    Ok(open(0)?)
}
