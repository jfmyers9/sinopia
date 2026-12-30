//! Optional host filesystem adapter. No device paths or platform services.
mod startup;
pub(crate) mod touch_ui;
use touch_ui::{Press, Ui};

use super::{Context, End, Error, Event, Host, Profile, tools::ReadingTools};
use alloc::{boxed::Box, format, string::ToString};
use sinopia_core::{
    BookId, Display, EpubError, Frame, Input, ProgressStore, ReadingPosition, TextError,
    controls::{Cause, Change, Command, LibraryRow, draw_library, type_draft::TypeDraft},
    touch::{self, Direction, Gesture},
};
use sinopia_device::{shelf::Actions, typography};
use sinopia_reader::{
    Limits,
    app::{Intent, Return, Route, Surface, navigate},
};
use sinopia_storage::{FileProgressStore, fat, library::EpubShelf};
use std::{
    fs, io,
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
    pub save_typography: fn(&Path, BookId, TypeDraft) -> Result<(), E>,
}

/// Optional host keyboard hints. These labels do not register input handlers.
pub struct ShelfHints {
    pub shortcut: &'static str,
    pub navigation: &'static str,
    pub actions: &'static str,
    pub empty_detail: &'static str,
    pub empty_footer: &'static str,
}

pub struct Library {
    shelf: EpubShelf<5>,
    host: FileHost,
    tools: ReadingTools,
    ui: Option<Ui>,
    initial: Option<PathBuf>,
    hints: Option<&'static ShelfHints>,
}

// The shelf retains focus and history, but Profile::read drops its reader.
// Even reopening the same row must recheck the EPUB and load its current save.
const SHELF: Surface = Surface::Library(Return::Exit);

enum Repaint {
    Shelf,
    MenuFocus,
}

impl Library {
    /// Promote recent publications at startup, then browse in directory order.
    pub fn open(books: &Path, state: &Path) -> io::Result<Self> {
        Ok(Self {
            shelf: EpubShelf::open_recent(books, state)?,
            host: FileHost::new(state),
            tools: ReadingTools::new(state),
            initial: None,
            ui: None,
            hints: None,
        })
    }

    /// Start the next run directly in one visible EPUB under `books`. The
    /// importer may return an absolute path even for a relative library.
    /// Keep the recent-aware shelf cursor so Back returns to this exact row.
    /// After resolving recents, finding the path can scan the directory once
    /// more, one five-file window at a time. Input resumes after presentation.
    pub fn open_book(books: &Path, state: &Path, book: &Path) -> io::Result<Self> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "Expected a local EPUB");
        let name = book.file_name().ok_or_else(invalid)?;
        let parent = book.parent().ok_or_else(invalid)?;
        if !books.symlink_metadata()?.is_dir()
            || (parent != books && parent != books.canonicalize()?)
            || name.as_encoded_bytes().starts_with(b".")
            || !book
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
        {
            return Err(invalid());
        }
        let metadata = book.symlink_metadata()?;
        if !metadata.is_file() {
            return Err(invalid());
        }
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&metadata) != 1 {
            return Err(invalid());
        }

        let path = books.join(name);
        let mut library = Self::open(books, state)?;
        // A row can group multiple copies. Match the path, never just the ID.
        while let Some(row) = library.shelf.selected() {
            if row.locations.contains(&path) {
                library.initial = Some(path);
                return Ok(library);
            }
            if !library.shelf.step(Input::Next)? {
                break;
            }
        }
        Err(io::ErrorKind::NotFound.into())
    }

    /// Observe acknowledged reading events in the order delivered to the tools.
    pub fn on_event(&mut self, observer: impl FnMut(BookId, ReadingPosition, Cause) + 'static) {
        self.tools.observer = Some(Box::new(observer));
    }

    #[cfg(feature = "bookorbit")]
    pub fn enable_bookorbit(
        &mut self,
        books: &Path,
        private: Option<PathBuf>,
        notify: impl Fn() + Send + Sync + 'static,
    ) {
        if let Some(ui) = &mut self.ui {
            ui.connected = true;
            self.tools.orbit = Some(crate::bookorbit::Orbit::new(
                books.into(),
                private,
                alloc::sync::Arc::new(notify),
            ));
        }
    }

    pub fn shelf(&self) -> &EpubShelf<5> {
        &self.shelf
    }

    /// Use the same portrait touch surfaces on hardware and the simulator.
    pub fn enable_touch_ui(&mut self) {
        self.ui = Some(Ui::new(self.tools.root(), &self.shelf));
    }

    /// The native host may supply a local time and battery label on shelf redraw.
    pub fn set_shelf_status(&mut self, status: fn() -> alloc::string::String) {
        if let Some(ui) = &mut self.ui {
            ui.status = Some(status);
        }
    }

    pub fn set_shelf_hints(&mut self, hints: &'static ShelfHints) {
        self.hints = Some(hints);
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
        if let Some(ui) = &self.ui {
            #[cfg(feature = "bookorbit")]
            if let Some(orbit) = &self.tools.orbit
                && orbit.active()
            {
                return orbit.draw(frame, font);
            }
            return ui.draw(frame, font, &self.shelf, actions, statuses, message);
        }
        let books = self.shelf.books();
        if books.is_empty() {
            let (shortcut, detail, footer) = match self.hints {
                Some(hints) => (hints.shortcut, hints.empty_detail, hints.empty_footer),
                None => ("", "Add books and reopen the library.", "Back to exit"),
            };
            let row = LibraryRow {
                title: "No EPUBs found",
                detail,
                status: "",
            };
            return draw_library(frame, font, &[row], None, shortcut, footer);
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
        let number = self.shelf.page_number();
        let more = if self.shelf.has_next_page() {
            " ↓"
        } else {
            ""
        };
        let page = match self.hints {
            // The header has half a frame for both labels. Keep the next-page
            // arrow visible when the page number grows.
            Some(hints) if number >= 10 => format!("{} · p. {number}{more}", hints.shortcut),
            Some(hints) => format!("{}  ·  Page {number}{more}", hints.shortcut),
            None => format!("Page {number}{more}"),
        };
        let footer = match self.hints {
            Some(hints) if actions.active() => hints.actions,
            Some(hints) => hints.navigation,
            None => "↑↓ Move   Menu Actions   Select Open   Back Exit",
        };
        draw_library(
            frame,
            font,
            &rows[..books.len()],
            Some(self.shelf.focus()),
            &page,
            message.unwrap_or(footer),
        )?;
        if actions.active() {
            actions.draw(frame, font)?;
        }
        Ok(())
    }

    /// Start at the shelf or the book requested by `open_book`.
    /// Return the last displayed reading anchor, if any.
    /// Back retraces explicit links, then returns to the shelf.
    /// EOF keeps the last frame.
    pub fn run<D: Display>(
        &mut self,
        profile: Profile,
        font: &[u8],
        limits: &Limits,
        display: &mut D,
        commands: impl IntoIterator<Item = Command>,
    ) -> Result<Option<ReadingPosition>, Error<D::Error, io::Error>> {
        self.run_inputs(
            profile,
            font,
            limits,
            display,
            commands.into_iter().map(Event::Command),
        )
    }

    /// Like `run`, accepting commands, framebuffer gestures and sleep/wake.
    pub fn run_inputs<D: Display>(
        &mut self,
        profile: Profile,
        font: &[u8],
        limits: &Limits,
        display: &mut D,
        inputs: impl IntoIterator<Item = Event>,
    ) -> Result<Option<ReadingPosition>, Error<D::Error, io::Error>> {
        let result = self.browse(profile, font, limits, display, inputs.into_iter());
        // Includes EOF and errors. Close only the last acknowledged passage.
        self.tools.close();
        result
    }

    fn shelf_command(&mut self, frame: &Frame, event: Event) -> Option<Command> {
        Some(match event {
            Event::Command(key) => key,
            Event::Touch(Gesture::Swipe(Direction::Left | Direction::Up)) => Command::Down,
            Event::Touch(Gesture::Swipe(Direction::Right | Direction::Down)) => Command::Up,
            Event::Touch(gesture @ (Gesture::Tap(x, y) | Gesture::Hold(x, y))) => {
                let row = touch::library_row(frame, self.shelf.books().len(), x, y)?;
                self.shelf.focus_row(row);
                if matches!(gesture, Gesture::Hold(..)) {
                    Command::Menu
                } else {
                    Command::Select
                }
            }
            _ => return None,
        })
    }

    fn browse<D: Display>(
        &mut self,
        profile: Profile,
        font: &[u8],
        limits: &Limits,
        display: &mut D,
        mut inputs: impl Iterator<Item = Event>,
    ) -> Result<Option<ReadingPosition>, Error<D::Error, io::Error>> {
        let mut frame = limits
            .frame(profile.width, profile.height)
            .map_err(Error::Frame)?;
        if let Some(ui) = &mut self.ui {
            if frame.width() < 960
                || frame.height() < frame.width()
                || frame.format() != sinopia_core::PixelFormat::Gray8
            {
                return Err(Error::Store(io::ErrorKind::InvalidInput.into()));
            }
            ui.refresh(&self.shelf, &self.host, limits);
        }
        let startup = startup::Startup {
            fonts: typography::Fonts(font),
            default_size: profile.font_size,
            limits,
        };
        let mut pending = match self.initial.take() {
            Some(path) => Some(
                startup
                    .selected(self, &frame, Some(&path))
                    .map_err(Error::Store)?
                    .ok_or_else(|| {
                        Error::Store(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "Cannot open the selected EPUB",
                        ))
                    })?,
            ),
            None => None,
        };
        let mut actions = Actions::new(self.tools.root());
        actions.refresh(&self.shelf);
        let mut statuses = self.statuses();
        let mut last = None;
        let mut message = None;
        let mut redraw = Some(Repaint::Shelf);
        loop {
            if let Some((screen, _opened)) = pending.take() {
                #[cfg(feature = "bookorbit")]
                if let Some(orbit) = &mut self.tools.orbit {
                    orbit.path = Some(_opened);
                }
                self.tools.cover = self
                    .ui
                    .as_ref()
                    .and_then(|ui| ui.cache[self.shelf.focus()].clone());
                self.tools.prefs = self.ui.as_ref().map(|ui| ui.prefs);
                let (anchor, end) = Profile::read(
                    screen,
                    font,
                    &mut frame,
                    display,
                    Context {
                        host: &mut self.host,
                        library: Some(LibraryContext {
                            tools: &mut self.tools,
                            shelf: &self.shelf,
                            save_typography: if self.ui.is_some() {
                                typography::save_draft
                            } else {
                                typography::save_compact
                            },
                        }),
                    },
                    &mut inputs,
                )?;
                #[cfg(feature = "bookorbit")]
                if let Some(orbit) = &mut self.tools.orbit {
                    orbit.path = None;
                }
                self.tools.cover = None;
                last = Some(anchor);
                if matches!(end, End::InputEnded) {
                    break;
                }
                statuses = self.statuses();
                if let Some(ui) = &mut self.ui {
                    ui.returned(
                        &self.shelf,
                        &self.host,
                        self.tools.root(),
                        self.tools.progress,
                    );
                }
            }
            if let Some(paint) = redraw.take() {
                match paint {
                    Repaint::Shelf => {
                        self.draw(&mut frame, font, message.take(), &actions, &statuses)
                    }
                    Repaint::MenuFocus => actions.draw(
                        &mut frame,
                        if self.ui.is_some() {
                            typography::SANS
                        } else {
                            font
                        },
                    ),
                }
                .map_err(|e| Error::Book(EpubError::Layout(e)))?;
                display.present(&frame).map_err(Error::Display)?;
                self.tools.visibility(true);
                if let Some(ui) = &mut self.ui {
                    ui.acknowledge(self.tools.root()).map_err(Error::Store)?;
                }
            }
            let Some(event) = self
                .tools
                .input(&mut inputs, &frame, display)
                .map_err(Error::Display)?
            else {
                break;
            };
            let page = self.shelf.page_number();
            #[cfg(feature = "bookorbit")]
            if !actions.active()
                && !self.ui.as_ref().is_some_and(|ui| ui.views.modal())
                && let Some(orbit) = &mut self.tools.orbit
            {
                let change = orbit.input(event, &frame, None);
                let handled = change != Change::None || orbit.active();
                if let Some(path) = orbit.downloaded.take() {
                    let books = orbit.books.clone();
                    match Library::open_book(&books, self.tools.root(), &path) {
                        Ok(lib) => {
                            self.shelf = lib.shelf;
                            actions.refresh(&self.shelf);
                            statuses = self.statuses();
                            if let Some(ui) = &mut self.ui {
                                ui.downloaded(&self.shelf);
                                ui.refresh(&self.shelf, &self.host, limits);
                            }
                        }
                        Err(_) => self
                            .tools
                            .orbit
                            .as_mut()
                            .unwrap()
                            .failed("Saved. Reopen the library to refresh."),
                    }
                }
                if handled {
                    redraw = (change != Change::None).then_some(Repaint::Shelf);
                    continue;
                }
            }
            // Shelf actions never enter the reading session or consume a book turn.
            if actions.active() {
                let change = match event {
                    Event::Command(key) => actions.command(key, &mut self.shelf),
                    Event::Touch(gesture) => actions.touch(gesture, &frame, &mut self.shelf),
                    _ => Change::None,
                };
                if change == Change::Closed
                    && let Some(ui) = &mut self.ui
                {
                    ui.views.prune(&mut self.shelf, &actions);
                }
                redraw = match (event, change) {
                    // Only Up/Down can move focus within the same action list.
                    // Its draw clears the entire panel. Rebuild the underlying
                    // shelf when switching panels, as their sizes can differ.
                    (Event::Command(Command::Up | Command::Down), Change::Redraw) => {
                        Some(Repaint::MenuFocus)
                    }
                    (_, Change::Opened | Change::Closed | Change::Redraw) => Some(Repaint::Shelf),
                    _ => None,
                };
            } else {
                let press = if let Some(ui) = &mut self.ui {
                    ui.input(
                        event,
                        &frame,
                        &mut self.shelf,
                        self.tools.root(),
                        &self.host,
                        self.tools.progress.map(|p| p.0),
                    )
                    .map_err(Error::Store)?
                } else {
                    self.shelf_command(&frame, event)
                        .map_or(Press::Miss, Press::Key)
                };
                let changed = match press {
                    Press::Toggle(flag) => {
                        match actions.toggle(&self.shelf, flag) {
                            Ok(()) => {
                                if let Some(ui) = &mut self.ui {
                                    ui.views.prune(&mut self.shelf, &actions)
                                }
                            }
                            Err(error) => message = Some(error),
                        }
                        true
                    }
                    Press::Paint => true,
                    Press::Miss => false,
                    Press::Key(key) => match key {
                        Command::Menu => actions.open(&self.shelf) == Change::Opened,
                        Command::Back => {
                            if navigate(SHELF, Intent::Back) == Route::Exit {
                                break;
                            }
                            false
                        }
                        Command::Select => {
                            pending = startup.selected(self, &frame, None).map_err(Error::Store)?;
                            if pending.is_none() && self.shelf.selected().is_some() {
                                message = Some("Cannot open book. Check files and restart.");
                            }
                            pending.is_some() || message.is_some()
                        }
                        Command::Up | Command::Left => {
                            self.shelf.step(Input::Previous).map_err(Error::Store)?
                        }
                        Command::Down | Command::Right => {
                            self.shelf.step(Input::Next).map_err(Error::Store)?
                        }
                        Command::Turn(input) => self.shelf.step(input).map_err(Error::Store)?,
                    },
                };
                redraw = changed.then_some(Repaint::Shelf);
            }
            // Both ordinary navigation and an action can move the shelf cursor.
            let reload = self.ui.as_mut().is_some_and(|ui| ui.views.changed());
            if reload || self.shelf.page_number() != page {
                if let Some(ui) = &mut self.ui {
                    ui.refresh(&self.shelf, &self.host, limits);
                }
                actions.refresh(&self.shelf);
                statuses = self.statuses();
            }
        }
        Ok(last)
    }
}
