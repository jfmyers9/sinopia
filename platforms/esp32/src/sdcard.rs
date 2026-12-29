//! Reading session on a mounted card. The board owns the mount and the display.
//! Keep the active book while browsing a bounded window of EPUB metadata.
pub(crate) mod appearance;
#[cfg(test)]
mod checkpoint_tests;
// Keep catalog writes out of the offline firmware. Fixture staging is host-only.
#[cfg(any(feature = "catalog", not(target_os = "espidf")))]
pub mod import;
mod library;
mod notes;
mod sync;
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
    vec::Vec,
};
use core::cell::Cell;
use library::Browser;
pub use library::{Shelf, ShelfLabels};
use sinopia_core::{
    BookId, Display, EpubError, Frame, ProgressStore, Publication, ReadAt, ReadingPosition,
    TextReader, TextStyle,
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

// Only failed, already displayed changes need another write. The current
// screen may have advanced past them if the next refresh was rejected.
#[derive(Default)]
struct Pending {
    position: Option<ReadingPosition>,
    settings: Option<TypeSettings>,
}

pub struct Session<'a> {
    pending: Pending,
    policy: ReaderSession,
    history: Option<Box<sinopia_reader::history::History>>,
    note: Option<Box<sinopia_reader::notes::Panel>>,
    tools: Tools,
    pub(crate) time_log: sinopia_device::PageTimer,
    displayed: Option<ReadingPosition>,
    screen: ReaderScreen<'static>,
    path: Option<PathBuf>,
    card: Option<Card<'a>>,
    browser: Option<Browser>,
    library_view: Option<library::Preference>,
    open_saved: bool,
    button_labels: fn() -> TypeLabels<'static>,
    bottom_inset: u16,
    reading_footer: bool,
    battery: Option<(u8, bool)>,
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
    mounted_shelf: bool,
}

fn card_tools(root: &Path) -> Tools {
    Tools::new(Some(&root.join("Sinopia")))
}

impl<'a> Card<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            progress: FileProgressStore::on_fat(root.join("Sinopia")),
            mounted_shelf: false,
        }
    }

    fn size_path(&self, book: BookId) -> PathBuf {
        self.root.join(SIZE_DIR).join(format!("{book}.txt"))
    }

    fn load_size(&self, book: BookId) -> u16 {
        let load = |path: PathBuf| match fat::load(&path, decode_size) {
            Ok(size) => size,
            Err(error) => {
                println!("SD size load failed {:?}", error.kind());
                None
            }
        };
        load(self.size_path(book))
            .or_else(|| load(self.root.join("Sinopia/size.txt")))
            .unwrap_or(DEFAULT_SIZE)
    }

    fn save_settings(&self, book: BookId, settings: TypeSettings) -> io::Result<()> {
        let path = self.size_path(book);
        // A failed supplementary record may leave the size committed.
        // Retrying must not rotate its previous good backup away.
        let size = settings.style.font_size;
        if fat::load(&path, decode_size)? != Some(size) {
            fs::create_dir_all(self.root.join(SIZE_DIR))?;
            fat::save(&path, &size.to_string(), decode_size)?;
        }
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
            match discover(&storage, frame, 0, Fallback::FirstReadable) {
                Ok(Some((screen, path))) => {
                    checkpoint("restored");
                    return Ok(Self::reading(storage, path, screen));
                }
                Ok(None) => println!("SD no readable EPUB"),
                Err(error) => println!("SD scan failed {:?}", error.kind()),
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
            pending: Pending::default(),
            policy: ReaderSession::default(),
            history: None,
            note: None,
            tools: Tools::new(None),
            time_log: Default::default(),
            displayed: None,
            screen,
            path: None,
            card,
            browser: None,
            library_view: None,
            open_saved: false,
            button_labels: three_button_labels,
            bottom_inset: 0,
            reading_footer: false,
            battery: None,
        }
    }

    /// Resume a remembered selection only. A root shelf needs no open EPUB
    /// or reading history until the user selects a book and presentation succeeds.
    pub(crate) fn mounted(
        root: &'a Path,
        frame: &Frame,
        button_labels: fn() -> TypeLabels<'static>,
    ) -> Result<Self> {
        Self::mounted_with_footer(root, frame, 0, None, button_labels)
    }

    pub(crate) fn mounted_with_footer(
        root: &'a Path,
        frame: &Frame,
        bottom_inset: u16,
        battery: Option<(u8, bool)>,
        button_labels: fn() -> TypeLabels<'static>,
    ) -> Result<Self> {
        #[cfg(not(target_os = "espidf"))]
        check_state_paths(root)?;
        let mut card = Card::new(root);
        card.mounted_shelf = true;
        let mut session = match discover(&card, frame, bottom_inset, Fallback::Shelf) {
            Ok(Some((screen, path))) => Self::reading(card, path, screen),
            missing => {
                if let Err(error) = missing {
                    println!("SD scan failed {:?}", error.kind());
                }
                // Session always owns a screen. Keep it empty and unreachable
                // from Back on the root shelf, even on a card without books.
                let reader = TextReader::new("", FONT, frame, TextStyle::new(DEFAULT_SIZE))?;
                Self::unselected(Some(card), ReaderScreen::new(reader, FONT, DEFAULT_SIZE))
            }
        };
        session.button_labels = button_labels;
        session.bottom_inset = bottom_inset;
        session.battery = battery;
        Ok(session)
    }

    fn reading(card: Card<'a>, path: PathBuf, book: OpenedBook) -> Self {
        Self {
            pending: Pending::default(),
            policy: ReaderSession::default(),
            history: None,
            note: None,
            tools: card_tools(card.root),
            time_log: Default::default(),
            displayed: None,
            screen: book.screen,
            path: Some(path),
            card: Some(card),
            browser: None,
            library_view: None,
            open_saved: false,
            button_labels: three_button_labels,
            bottom_inset: 0,
            reading_footer: book.footer,
            battery: None,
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
        let screen = open_epub(&path, frame, &card, 0, |_| true)?.ok_or_else(invalid)?;
        Ok(Self::reading(card, path, screen))
    }

    pub(crate) fn set_battery(&mut self, battery: Option<(u8, bool)>) -> bool {
        let changed = self.battery != battery;
        self.battery = battery;
        changed
    }

    pub(crate) fn update_highlights(
        &mut self,
        frame: &mut Frame,
        marks: &sinopia_device::annotations::Marks,
    ) -> Result<()> {
        apply_marks(&mut self.screen, marks);
        self.render_page(frame)?;
        Ok(())
    }

    pub(crate) fn render_page(
        &mut self,
        frame: &mut Frame,
    ) -> core::result::Result<(), sinopia_core::TextError> {
        render_screen_with_footer(&mut self.screen, frame, self.reading_footer, self.battery)
    }

    pub(crate) fn prerender_next(&mut self, allocate: impl FnOnce() -> Option<Frame>) -> bool {
        self.displayed == Some(self.screen.anchor()) && self.screen.prerender_next(allocate)
    }

    pub(crate) fn discard_prerender(&mut self) {
        self.screen.discard_prerender();
    }

    pub(crate) fn index_chapter_idle(&mut self) -> bool {
        self.reading_footer && self.screen.index_chapter_idle().unwrap_or(false)
    }

    pub(crate) fn shows_footer(&self) -> bool {
        self.reading_footer
    }

    pub(crate) fn refresh_footer(
        &mut self,
        frame: &mut Frame,
    ) -> core::result::Result<(), sinopia_core::TextError> {
        if self.reading_footer && !self.screen.menu_open() {
            crate::x4::daily::footer::draw(frame, self.screen.reader(), self.battery)?;
        }
        Ok(())
    }

    /// Consume a request only after the selected book has been presented.
    pub fn take_saved_request(&mut self) -> bool {
        core::mem::take(&mut self.open_saved)
    }

    /// Reuse the same bounded directory scan and metadata window as Library.
    pub(crate) fn statistics_books(&self) -> io::Result<sinopia_storage::library::EpubShelf<3>> {
        let card = self.card.as_ref().ok_or(io::ErrorKind::NotFound)?;
        let (dirs, count) = scan_dirs(card, &|| Ok(()))?;
        sinopia_storage::library::EpubShelf::open_directory_window(dirs, count, None, 3)
    }

    pub fn reader(&self) -> &TextReader<'static> {
        self.screen.reader()
    }

    pub fn screen(&self) -> &ReaderScreen<'static> {
        &self.screen
    }

    pub(crate) fn pending_saves(&self) -> (bool, bool) {
        (
            self.pending.position.is_some(),
            self.pending.settings.is_some(),
        )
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
        if let Err(error) = self.save_selection() {
            println!("SD cannot remember selection {:?}", error.kind());
        }
    }

    fn save_selection(&self) -> io::Result<()> {
        let (Some(card), Some(path)) = (&self.card, &self.path) else {
            return Ok(());
        };
        #[cfg(not(target_os = "espidf"))]
        check_state_paths(card.root)?;
        let name = path.file_name().unwrap().to_string_lossy();
        let id = self.reader().book_id().to_string();
        let path = card.root.join(LAST_ID);
        // Publish identity first. A reset before the filename update leaves
        // a stale hint, which discovery verifies against the ID.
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
    }

    /// After suspension, retry acknowledged changes once and verify the
    /// selected book. A root shelf, bundled sample or unpresented book has
    /// nothing to checkpoint. Never manufacture a position from a reflow,
    /// an overlay or a rejected frame. Independent failures remain retryable.
    pub fn checkpoint(&mut self) -> io::Result<()> {
        if self.displayed.is_none() || self.path.is_none() {
            return Ok(());
        }
        let book = self.reader().book_id();
        let Some(card) = &mut self.card else {
            return Ok(());
        };
        #[cfg(not(target_os = "espidf"))]
        {
            // A removed virtual card must not be recreated by create_dir_all.
            if !card.root.symlink_metadata()?.is_dir() {
                return Err(io::ErrorKind::NotADirectory.into());
            }
            check_state_paths(card.root)?;
        }
        let mut result = Ok(());
        if let Some(position) = self.pending.position {
            result = card.progress.save(book, position);
            if result.is_ok() {
                self.pending.position = None;
            }
        }
        if let Some(settings) = self.pending.settings {
            let saved = card.save_settings(book, settings);
            if saved.is_ok() {
                self.pending.settings = None;
            }
            result = result.and(saved);
        }
        result.and(self.save_selection())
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
        if self.note.is_some() {
            return self.note_key(frame, display, button);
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
            self.render_page(frame)?;
        }
        let mut staged = None;
        if change == Change::Turned
            && effects.save_position
            && self.path.is_some()
            && let Some(card) = self.card.as_ref().filter(|c| c.mounted_shelf)
        {
            let book = self.screen.reader().book_id();
            let position = self.screen.anchor();
            display.present_with_work(frame, &mut || {
                staged = Some(card.progress.stage_fat_position(book, position));
            })?;
        } else {
            display.present(frame)?;
        }
        self.acknowledge(previous, effects);
        let (Some(card), Some(_)) = (&mut self.card, &self.path) else {
            return Ok(change);
        };
        let book = self.screen.reader().book_id();
        if effects.save_position {
            let position = self.screen.anchor();
            let result = match staged {
                Some(result) => result.and_then(|commit| commit()),
                None => card.progress.save(book, position),
            };
            self.pending.position = result.is_err().then_some(position);
            if let Err(error) = result {
                println!(
                    "SD position save failed after {change:?}: {:?}",
                    error.kind()
                );
            }
        }
        if effects.save_settings {
            let settings = self.screen.settings();
            let result = card.save_settings(book, settings);
            self.pending.settings = result.is_err().then_some(settings);
            if let Err(error) = result {
                println!(
                    "SD typography save failed after {change:?}: {:?}",
                    error.kind()
                );
            }
        }
        Ok(change)
    }
}

// Account for seeks and tiny ZIP reads as well as payload bytes. Keep the
// exhausted state sticky, since optional navigation may ignore a read error.
struct Probe<'a> {
    file: ReadSeekReader<&'a File>,
    remaining: &'a Cell<Option<usize>>,
}

impl ReadAt for Probe<'_> {
    type Error = io::Error;

    fn size(&self) -> io::Result<u64> {
        self.file.size()
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let left = self
            .remaining
            .get()
            .and_then(|n| n.checked_sub(buf.len().max(512)));
        self.remaining.set(left);
        if left.is_none() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.file.read_exact_at(offset, buf)
    }
}

/// Read-only startup check of a mounted card's Books directory. Count direct,
/// visible, regular EPUB files (including copies) that can open a first page
/// at X4 defaults. Never consult saved state or fall back to the card root.
/// Missing directories and filesystem errors propagate. Invalid books are
/// skipped. Later pages and saved passages are outside this check.
///
/// At most 256 directory entries (+ one overflow check), 32 EPUB candidates,
/// and 8 MiB of positioned reads, charging at least one 512-byte sector per
/// call. Exceeding a scan limit returns InvalidData instead of a partial count.
/// One frame and one embedded-limit publication are live at a time.
pub fn inspect_books(root: &Path) -> io::Result<usize> {
    let books = root.join("Books");
    // ESP-IDF FAT has no links and may not support lstat.
    #[cfg(not(target_os = "espidf"))]
    if !root.symlink_metadata()?.is_dir() || !books.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    let entries = fs::read_dir(books)?;
    let limits = Limits::embedded();
    let frame = limits.frame(480, 800).map_err(io::Error::other)?;
    let remaining = Cell::new(Some(8 << 20));
    let mut candidates = 0;
    let mut usable = 0;
    let exceeded = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Books inspection budget exceeded",
        )
    };
    // EpubFiles filters internally. Count raw entries here to bound the
    // cost even when the directory consists entirely of unrelated files.
    for (index, entry) in entries.enumerate() {
        let entry = entry?;
        if index >= 256 {
            return Err(exceeded());
        }
        let name = entry.file_name();
        if name.as_encoded_bytes().starts_with(b".")
            || !Path::new(&name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        if candidates >= 32 {
            return Err(exceeded());
        }
        candidates += 1;
        let file = File::open(entry.path())?;
        let source = Probe {
            file: ReadSeekReader::new(&file),
            remaining: &remaining,
        };
        let page = Publication::with_limits(source, limits.epub).and_then(|book| {
            TextReader::from_publication(
                Rc::new(book),
                0,
                FONT,
                &frame,
                TextStyle::new(DEFAULT_SIZE),
            )
        });
        if remaining.get().is_none() {
            return Err(exceeded());
        }
        match page {
            Ok(_) => usable += 1,
            Err(error @ EpubError::Storage(_)) => return Err(io::Error::other(error)),
            Err(_) => {}
        }
    }
    Ok(usable)
}

// Virtual cards can have links, unlike FAT. Refuse redirected state trees
// and aliased hints before activating the single-writer mounted session.
#[cfg(not(target_os = "espidf"))]
fn check_state_paths(root: &Path) -> io::Result<()> {
    let state = root.join("Sinopia");
    for path in [
        root,
        &state,
        &state.join("sizes"),
        &state.join("statistics"),
        &state.join("days"),
        &state.join("library"),
        &state.join("typography"),
        &state.join("appearance"),
        &state.join("last.txt"),
    ] {
        match path.symlink_metadata() {
            Ok(m) if m.is_symlink() => return Err(io::ErrorKind::InvalidData.into()),
            #[cfg(unix)]
            Ok(m) if m.is_file() && std::os::unix::fs::MetadataExt::nlink(&m) > 1 => {
                return Err(io::ErrorKind::InvalidData.into());
            }
            // A conflicting regular file makes state unavailable, but
            // ordinary reading can still continue without persistence.
            Err(e) => match e.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => continue,
                _ => return Err(e),
            },
            _ => (),
        }
    }
    Ok(())
}

// Never enumerate the state directory. The only shelf below it is this
// exact child. On virtual cards inspect each component without following
// links. ESP-IDF mounts FAT without links and does not require lstat.
fn download_dir(root: &Path, create: bool) -> io::Result<Option<PathBuf>> {
    #[cfg(not(target_os = "espidf"))]
    if !root.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    let mut dir = root.to_path_buf();
    for name in ["Sinopia", "Books"] {
        dir.push(name);
        #[cfg(not(target_os = "espidf"))]
        let metadata = dir.symlink_metadata();
        #[cfg(target_os = "espidf")]
        let metadata = dir.metadata();
        match metadata {
            Ok(m) if m.is_dir() => {}
            Ok(_) if create => return Err(io::ErrorKind::NotADirectory.into()),
            Ok(_) => return Ok(None),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if !create {
                    return Ok(None);
                }
                fs::create_dir(&dir)?;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(Some(dir))
}

// Both mounted startup and the shelf use this same bounded list. Keep
// Waveshare and explicit simulator opens on their original flat directory.
fn book_dirs(card: &Card<'_>) -> io::Result<Vec<PathBuf>> {
    Ok(scan_dirs(card, &|| Ok(()))?.0)
}

// Mounted cards already enumerate every directory entry. Count the same
// eligible EPUBs here without retaining paths or repeating the walk.
fn scan_dirs(
    card: &Card<'_>,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<(Vec<PathBuf>, Option<usize>)> {
    let root = card.root;
    if !card.mounted_shelf {
        let books = root.join("Books");
        return Ok((
            alloc::vec![if books.is_dir() {
                books
            } else {
                root.to_path_buf()
            }],
            None,
        ));
    }

    // Queue names only, never books or open directory handles. One level of
    // author or collection folders beneath a conventional book directory.
    const MAX_DIRS: usize = 64;
    const MAX_ENTRIES: usize = 4096;
    let mut queue = Vec::new();
    queue
        .try_reserve_exact(MAX_DIRS)
        .map_err(io::Error::other)?;
    queue.push(root.to_path_buf());
    if let Some(downloads) = download_dir(root, false)? {
        queue.push(downloads);
    }
    let mut folders = Vec::new();
    folders
        .try_reserve_exact(MAX_DIRS)
        .map_err(io::Error::other)?;
    let mut files = 0;
    let mut left = MAX_ENTRIES;
    let mut index = 0;
    let limit = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Card directory scan limit reached",
        )
    };
    while index < queue.len() {
        check()?;
        let dir = core::mem::take(&mut queue[index]);
        let top = dir == root;
        let collection = dir.parent() == Some(root);
        let mut found = false;
        for entry in fs::read_dir(&dir)? {
            check()?;
            left = left.checked_sub(1).ok_or_else(limit)?;
            let entry = entry?;
            let name = entry.file_name();
            if name.as_encoded_bytes().starts_with(b".") {
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_file()
                && Path::new(&name)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
            {
                found = true;
                files += 1;
            } else if kind.is_dir()
                && ((top
                    && ["Books", "eBooks", "EPUB", "EPUBs", "Library", "Documents"]
                        .iter()
                        .any(|n| name.eq_ignore_ascii_case(n)))
                    || (collection
                        && !["Sinopia", "CrossPoint"]
                            .iter()
                            .any(|n| name.eq_ignore_ascii_case(n))))
            {
                if queue.len() >= MAX_DIRS {
                    return Err(limit());
                }
                queue.push(entry.path());
            }
        }
        if found {
            folders.push(dir);
        }
        index += 1;
    }
    // Preserve the primary shelf and its native file order. No fallback
    // sample or state creation on an empty mounted card.
    if folders.is_empty() {
        folders.push(root.to_path_buf());
    }
    if let Some(i) = folders.iter().position(|p| {
        p.parent() == Some(root)
            && p.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("Books"))
    }) {
        folders[..=i].rotate_right(1);
    }
    Ok((folders, Some(files)))
}

enum Fallback {
    FirstReadable,
    Shelf,
}

// Stage the footer together with the selected book. The live session keeps
// its old mode until the replacement page is successfully presented.
struct OpenedBook {
    screen: ReaderScreen<'static>,
    footer: bool,
}

// Resume without constructing a catalog or trusting the saved name as a path.
fn discover(
    card: &Card<'_>,
    frame: &Frame,
    bottom_inset: u16,
    fallback: Fallback,
) -> io::Result<Option<(OpenedBook, PathBuf)>> {
    let candidate = |path: PathBuf, expected: Option<&str>| match open_epub(
        &path,
        frame,
        card,
        bottom_inset,
        |id| expected.is_none_or(|saved| id.to_string() == saved),
    ) {
        Ok(Some(book)) => {
            println!("BOOK id={}", book.screen.reader().book_id());
            Some((book, path))
        }
        Ok(None) => None,
        Err(_) => {
            println!("SD skipping unreadable EPUB");
            None
        }
    };
    let id = fat::load(&card.root.join(LAST_ID), decode_id).unwrap_or_else(|error| {
        println!("SD selection load failed {:?}", error.kind());
        None
    });
    let hint = last_name(card.root).ok();
    let hinted = |path: &Path| {
        hint.as_deref()
            .is_some_and(|name| path.file_name().is_some_and(|file| file == name))
    };
    if hint.is_none() && id.is_none() && matches!(fallback, Fallback::Shelf) {
        return Ok(None);
    }
    let folders = book_dirs(card)?;
    // A basename can occur in several folders. Check all matching hints
    // against the saved ID before trying renamed files. Never join a hint.
    for hinted_pass in [true, false] {
        if (hinted_pass && hint.is_none()) || (!hinted_pass && id.is_none()) {
            continue;
        }
        for dir in &folders {
            for entry in EpubFiles::open(dir)? {
                let path = entry?;
                if hinted(&path) == hinted_pass
                    && let Some(book) = candidate(path, id.as_deref())
                {
                    return Ok(Some(book));
                }
            }
        }
    }
    if matches!(fallback, Fallback::FirstReadable) {
        for entry in EpubFiles::open(&folders[0])? {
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
    bottom_inset: u16,
    matches: impl FnOnce(BookId) -> bool,
) -> Result<Option<OpenedBook>> {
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
    let daily = (bottom_inset != 0).then(|| {
        let fonts = appearance::catalog(card.root);
        (
            fonts,
            appearance::load(card.root, Some(id), fonts, settings),
        )
    });
    // Both modes use the same geometry. This keeps line breaks and highlight
    // selection stable and leaves room for the selection controls in Quiet.
    let selected = |screen| OpenedBook {
        screen,
        footer: daily.is_some_and(|(_, prefs)| !prefs.quiet),
    };
    let layout = |chapter| {
        if let Some((fonts, prefs)) = daily {
            match appearance::open(&book, frame, chapter, prefs, fonts, bottom_inset) {
                Err(EpubError::Layout(_)) => (),
                other => return other,
            }
        }
        open_chapter(&book, frame, chapter, settings, size, bottom_inset)
    };
    let open = |chapter| {
        let mut screen = layout(chapter)?;
        if daily.is_some() {
            load_marks(card.root, &mut screen);
        }
        Ok::<_, EpubError>(screen)
    };
    // Start at the saved spine item without paginating preceding chapters.
    match card.progress.load(id) {
        Ok(Some(pos)) => {
            if let Some(index) = pos.chapter
                && let Ok(mut screen) = open(index as usize)
                && screen.reader().chapter_index() == Some(index as usize)
                && screen.restore(pos).unwrap_or(false)
            {
                return Ok(Some(selected(screen)));
            }
            println!("SD stale position, opening first page");
        }
        Err(error) => println!("SD progress load failed {:?}", error.kind()),
        Ok(None) => {}
    }
    Ok(Some(selected(open(0)?)))
}

fn apply_marks(screen: &mut ReaderScreen<'_>, marks: &sinopia_device::annotations::Marks) {
    let mut ranges = alloc::vec::Vec::new();
    if ranges.try_reserve_exact(marks.entries().len()).is_ok() {
        ranges.extend(
            marks
                .entries()
                .iter()
                .filter_map(|m| Some((m.start, m.end?))),
        );
    }
    screen.set_highlights(ranges);
}

fn load_marks(root: &Path, screen: &mut ReaderScreen<'_>) {
    if let Ok(marks) =
        sinopia_device::annotations::Marks::load(&root.join("Sinopia"), screen.reader().book_id())
    {
        apply_marks(screen, &marks);
    }
}

pub(super) fn render_screen_with_footer(
    screen: &mut ReaderScreen<'_>,
    frame: &mut Frame,
    reading_footer: bool,
    battery: Option<(u8, bool)>,
) -> core::result::Result<(), sinopia_core::TextError> {
    if reading_footer && !screen.menu_open() {
        // Avoid decoding tens of pages on the input path for large items.
        // Keep instant totals for small chapters and let idle ticks finish the rest.
        let r = screen.reader();
        if !r
            .publication()
            .zip(r.chapter_index())
            .is_some_and(|(book, i)| book.spine()[i].expanded() > 32 * 1024)
        {
            let _ = screen.index_chapter(crate::x4::daily::footer::CHAPTER_PAGE_LIMIT);
        }
    }
    if !screen.use_prerender(frame) {
        render_screen(screen, frame)?;
    }
    if !screen.menu_open() {
        screen.reader().underline_links(frame);
        if reading_footer {
            crate::x4::daily::footer::draw(frame, screen.reader(), battery)?;
        }
    }
    Ok(())
}

fn open_chapter(
    book: &Rc<Publication<'static>>,
    frame: &Frame,
    chapter: usize,
    settings: TypeSettings,
    legacy_size: u16,
    bottom_inset: u16,
) -> core::result::Result<ReaderScreen<'static>, EpubError> {
    let settings = if SIZES.contains(&settings.style.font_size) {
        settings
    } else {
        TypeSettings {
            font: 0,
            style: TextStyle::new(legacy_size),
        }
    };
    FONTS.open_with_inset(book, chapter, frame, settings, DEFAULT_SIZE, bottom_inset)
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
        let original = open_chapter(&book, &frame, 1, legacy, 28, 0).unwrap();
        let anchor = original.anchor();
        render_screen(&original, &mut frame).unwrap();
        let serif = checksum(&frame);
        drop(original);

        let sans = TypeSettings { font: 1, ..legacy };
        let screen = open_chapter(&book, &frame, 1, sans, 28, 0).unwrap();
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
            let screen = open_chapter(&book, &frame, 1, invalid, 28, 0).unwrap();
            assert_eq!(screen.settings(), legacy);
            assert_eq!(screen.anchor(), anchor);
            render_screen(&screen, &mut frame).unwrap();
            assert_eq!(checksum(&frame), serif);
        }
    }
}
