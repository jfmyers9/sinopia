//! Optional host filesystem adapter. No device paths or platform services.
use super::{Context, End, Error, Host, Profile, tools::ReadingTools};
use alloc::{boxed::Box, format, string::ToString};
use sinopia_core::{
    BookId, Display, EpubError, Frame, Input, ProgressStore, Publication, ReadingPosition,
    TextError,
    controls::{Cause, Change, Command, LibraryRow, TypeSettings, draw_library},
};
use sinopia_device::{shelf::Actions, typography};
use sinopia_reader::Limits;
use sinopia_storage::{FileProgressStore, FileReader, fat, library::EpubShelf};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

/// Single-writer state. Keep size staging and backups separate from positions.
pub struct FileHost {
    positions: FileProgressStore,
    sizes: PathBuf,
}

impl FileHost {
    pub fn new(state: &Path) -> Self {
        Self {
            positions: FileProgressStore::new(state),
            sizes: state.join("sizes"),
        }
    }

    fn size_path(&self, id: BookId) -> PathBuf {
        self.sizes.join(format!("{id}.txt"))
    }
}

impl ProgressStore for FileHost {
    type Error = io::Error;

    fn load(&self, book: BookId) -> io::Result<Option<ReadingPosition>> {
        self.positions.load(book)
    }

    fn save(&mut self, book: BookId, position: ReadingPosition) -> io::Result<()> {
        self.positions.save(book, position)
    }
}

fn decode_size(value: &str) -> Option<u16> {
    value.parse().ok().filter(|&size| size != 0)
}

impl Host for FileHost {
    fn load_size(&self, book: BookId) -> io::Result<Option<u16>> {
        fat::load(&self.size_path(book), decode_size)
    }

    fn save_size(&mut self, book: BookId, size: u16) -> io::Result<()> {
        fs::create_dir_all(&self.sizes)?;
        fat::save(&self.size_path(book), &size.to_string(), decode_size)
    }
}

// The common reader loop keeps the caller's store error type, including
// for hosts with no filesystem support.
pub(super) struct LibraryContext<'a, E> {
    pub tools: &'a mut ReadingTools,
    pub shelf: &'a EpubShelf<5>,
    pub save_typography: fn(&Path, BookId, TypeSettings) -> Result<(), E>,
}

pub struct Library {
    shelf: EpubShelf<5>,
    host: FileHost,
    tools: ReadingTools,
}

impl Library {
    /// Promote recent publications at startup, then browse in directory order.
    pub fn open(books: &Path, state: &Path) -> io::Result<Self> {
        Ok(Self {
            shelf: EpubShelf::open_recent(books, state)?,
            host: FileHost::new(state),
            tools: ReadingTools::new(state),
        })
    }

    /// Observe acknowledged reading events in the order delivered to the tools.
    pub fn on_event(&mut self, observer: impl FnMut(BookId, ReadingPosition, Cause) + 'static) {
        self.tools.observer = Some(Box::new(observer));
    }

    pub fn shelf(&self) -> &EpubShelf<5> {
        &self.shelf
    }

    // Read progress when the window changes or a reader returns, never on paint.
    fn statuses(&self) -> [&'static str; 5] {
        core::array::from_fn(
            |i| match self.shelf.books().get(i).and_then(|book| book.id) {
                None => "Unavailable",
                Some(id) if matches!(self.host.load(id), Ok(Some(_))) => "Saved",
                _ => "",
            },
        )
    }

    fn draw(
        &self,
        frame: &mut Frame,
        font: &[u8],
        message: Option<&str>,
        actions: &Actions,
        statuses: &[&'static str; 5],
    ) -> Result<(), TextError> {
        let books = self.shelf.books();
        if books.is_empty() {
            let row = LibraryRow {
                title: "No EPUBs found",
                detail: "Add books and reopen the library.",
                status: "",
            };
            return draw_library(frame, font, &[row], None, "", "Back to exit");
        }
        let mut rows = [const {
            LibraryRow {
                title: "",
                detail: "",
                status: "",
            }
        }; 5];
        for (i, (row, book)) in rows.iter_mut().zip(books).enumerate() {
            row.title = &book.title;
            row.detail = &book.author;
            row.status = actions.status(i, statuses[i]);
        }
        let page = format!(
            "Page {}{}",
            self.shelf.page_number(),
            if self.shelf.has_next_page() {
                " ↓"
            } else {
                ""
            }
        );
        draw_library(
            frame,
            font,
            &rows[..books.len()],
            Some(self.shelf.focus()),
            &page,
            message.unwrap_or("↑↓ Move   Menu Actions   Select Open   Back Exit"),
        )?;
        if actions.active() {
            actions.draw(frame, font)?;
        }
        Ok(())
    }

    // The directory can change after enumeration. Only hand the reader a
    // checked publication, trying another copy if this one disappeared.
    fn selected(&self, limits: &Limits) -> Option<Publication<'static>> {
        let row = self.shelf.selected()?;
        let id = row.id?;
        row.locations.iter().find_map(|path| {
            if !path.symlink_metadata().ok()?.is_file() {
                return None;
            }
            let file = FileReader::from(File::open(path).ok()?);
            let book = Publication::with_limits(file, limits.epub).ok()?;
            (book.book_id() == id).then_some(book)
        })
    }

    /// Start at the shelf and return the last displayed reading anchor, if any.
    /// Back from reading returns to the selected row. EOF keeps the last frame.
    pub fn run<D: Display>(
        &mut self,
        profile: Profile,
        font: &[u8],
        limits: &Limits,
        display: &mut D,
        commands: impl IntoIterator<Item = Command>,
    ) -> Result<Option<ReadingPosition>, Error<D::Error, io::Error>> {
        let result = self.browse(profile, font, limits, display, commands.into_iter());
        // Includes EOF and errors. Close only the last acknowledged passage.
        self.tools.close();
        result
    }

    fn browse<D: Display>(
        &mut self,
        profile: Profile,
        font: &[u8],
        limits: &Limits,
        display: &mut D,
        mut commands: impl Iterator<Item = Command>,
    ) -> Result<Option<ReadingPosition>, Error<D::Error, io::Error>> {
        let mut frame = limits
            .frame(profile.width, profile.height)
            .map_err(Error::Frame)?;
        // A new run starts at the shelf even after EOF or a failed modal refresh.
        let mut actions = Actions::new(self.tools.root());
        actions.refresh(&self.shelf);
        let mut statuses = self.statuses();
        let mut last = None;
        let mut message = None;
        let mut redraw = true;
        loop {
            if redraw {
                self.draw(&mut frame, font, message.take(), &actions, &statuses)
                    .map_err(|e| Error::Book(EpubError::Layout(e)))?;
                display.present(&frame).map_err(Error::Display)?;
                self.tools.visibility(true);
            }
            let Some(key) = commands.next() else { break };
            let page = self.shelf.page_number();
            // Shelf actions never enter the reading session or consume a book turn.
            redraw = match key {
                key if actions.active() => matches!(
                    actions.command(key, &mut self.shelf),
                    Change::Opened | Change::Closed | Change::Redraw
                ),
                Command::Menu => actions.open(&self.shelf) == Change::Opened,
                Command::Back => break,
                Command::Select => {
                    if self.shelf.selected().is_none() {
                        false
                    } else if let Some(book) = self.selected(limits) {
                        let (anchor, end) = profile.read(
                            book,
                            font,
                            &mut frame,
                            display,
                            Context {
                                host: &mut self.host,
                                library: Some(LibraryContext {
                                    tools: &mut self.tools,
                                    shelf: &self.shelf,
                                    save_typography: typography::save,
                                }),
                            },
                            &mut commands,
                        )?;
                        last = Some(anchor);
                        if matches!(end, End::InputEnded) {
                            break;
                        }
                        statuses = self.statuses();
                        true
                    } else {
                        message = Some("Cannot open book. Check files and restart.");
                        true
                    }
                }
                Command::Up | Command::Left => {
                    self.shelf.step(Input::Previous).map_err(Error::Store)?
                }
                Command::Down | Command::Right => {
                    self.shelf.step(Input::Next).map_err(Error::Store)?
                }
                Command::Turn(input) => self.shelf.step(input).map_err(Error::Store)?,
            };
            // Both ordinary navigation and an action can move the shelf cursor.
            if self.shelf.page_number() != page {
                actions.refresh(&self.shelf);
                statuses = self.statuses();
            }
        }
        Ok(last)
    }
}
