//! Desktop adapter for the shared reading session. Exports bypass this view.
pub(crate) mod destination;
pub(crate) fn draw_figures(reader: &sinopia_core::TextReader<'_>, frame: &mut Frame) {
    figures::Previews::default().draw(reader, frame);
}
#[cfg(target_os = "macos")]
mod accessibility;
mod dictionary;
mod figures;
mod illustration;
mod journal;
mod lookup;
mod marks;
mod passage;
mod recovery;
mod references;
pub(crate) use recovery::DesktopStore;
use recovery::Recovery;
pub mod statistics;
mod summary;
#[cfg(test)]
mod sync_tests;
mod tools;
use summary::Summary;

use crate::{
    DEFAULT_FONT,
    window::{Departure, ReaderAction, ReaderTools, Shortcut, WindowView},
};
use sinopia_core::dictionary::{DictionaryOverlay, LookupError, StarDict};
use sinopia_core::toc::{TocAction, TocOverlay};
use sinopia_core::{
    BookId, Frame, ProgressStore, Publication, ReadingPosition, View,
    controls::{Cause, Change, Command, ReaderScreen, ReadingEvent},
    touch::{self, Direction, Gesture, PageAction},
};
use sinopia_reader::{Effects, Refresh, Session};
use sinopia_storage::{FileProgressStore, FileReader};
use std::{
    env,
    ffi::OsStr,
    fmt::Display,
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

const MAX_DICTIONARIES: usize = 8;
const DEFAULT_ZOOM_SIZE: u16 = 24;
const PAGE_ERROR: &str = "Cannot load page · Try again";
const CHAPTER_ERROR: &str = "Cannot load chapter · Try again";
type FileDictionary = StarDict<FileReader, FileReader>;

#[derive(Default)]
enum LookupStatus {
    #[default]
    Selecting,
    // A miss or lookup error shows a panel without a matching source.
    Definition(Option<usize>),
}

#[derive(Default)]
struct DictionaryChain {
    #[cfg(any(target_os = "macos", test))]
    revision: Option<u64>,
    paths: Arc<[PathBuf]>,
    // None searches all configured sources in priority order. The choice
    // lasts only for this overlay, independent of the open-file cache.
    choice: Option<usize>,
    status: LookupStatus,
    // Keep the highest priority dictionary that opened successfully warm.
    // Other dictionaries are opened only when reached and immediately dropped.
    cached: Option<(usize, FileDictionary)>,
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn configured_dictionaries() -> Vec<PathBuf> {
    DictionaryChain::from_settings(
        env::var_os("SINOPIA_DICTIONARIES").as_deref(),
        env::var_os("SINOPIA_DICTIONARY").as_deref(),
    )
    .unwrap_or_default()
    .paths
    .to_vec()
}

impl DictionaryChain {
    #[cfg(any(target_os = "macos", test))]
    fn configured(root: Option<&Path>, mut paths: Vec<PathBuf>) -> Option<Self> {
        let revision = Some(crate::resources::revision());
        if let Some(dir) = root {
            for path in crate::resources::paths(dir, crate::resources::Kind::Dictionary) {
                if paths.len() == MAX_DICTIONARIES {
                    break;
                }
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
        (!paths.is_empty()).then_some(Self {
            paths: paths.into(),
            revision,
            ..Self::default()
        })
    }

    fn from_settings(list: Option<&OsStr>, legacy: Option<&OsStr>) -> Option<Self> {
        let mut paths = Vec::new();
        if let Some(list) = list {
            for path in env::split_paths(list).filter(|p| !p.as_os_str().is_empty()) {
                if !paths.contains(&path) {
                    paths.push(path);
                    if paths.len() == MAX_DICTIONARIES {
                        break;
                    }
                }
            }
        }
        if paths.is_empty() {
            paths.push(legacy.filter(|p| !p.is_empty())?.into());
        }
        Some(Self {
            paths: paths.into(),
            ..Self::default()
        })
    }

    fn cycle(&mut self) {
        let next = self.choice.map_or(0, |i| i + 1);
        self.choice = (next < self.paths.len()).then_some(next);
    }

    fn label(&self, index: usize) -> String {
        let name = self.paths[index]
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy();
        let short: String = name.chars().filter(|c| !c.is_control()).take(24).collect();
        format!("{}/{} {short}", index + 1, self.paths.len())
    }

    fn title(&self) -> String {
        let source = match (self.choice, &self.status) {
            (Some(index), _) => self.label(index),
            (None, LookupStatus::Definition(Some(index))) => {
                format!("Automatic → {}", self.label(*index))
            }
            _ => "Automatic".into(),
        };
        let action = match self.status {
            LookupStatus::Selecting => "Arrows move  •  Enter look up",
            _ => "Enter return to word",
        };
        format!("Dictionary  •  D switch  •  {source}  •  {action}  •  Esc close")
    }
}

#[cfg(test)]
fn open_dictionary(path: &Path) -> Result<DictionaryChain, LookupError> {
    Ok(DictionaryChain {
        paths: vec![path.to_owned()].into(),
        cached: Some((0, lookup::load_dictionary(path, &|| false)?)),
        ..DictionaryChain::default()
    })
}

pub struct LocalProgress {
    current: FileProgressStore,
    previous: Option<FileProgressStore>,
    journal: Option<PathBuf>,
}

impl LocalProgress {
    pub fn from_dirs(current: PathBuf, previous: Option<PathBuf>) -> Self {
        Self {
            current: FileProgressStore::new(current),
            previous: previous.map(FileProgressStore::new),
            journal: None,
        }
    }
}

impl ProgressStore for LocalProgress {
    type Error = io::Error;

    fn has_legacy_epub(&self) -> io::Result<bool> {
        if self.current.has_legacy_epub()? {
            return Ok(true);
        }
        self.previous
            .as_ref()
            .map_or(Ok(false), FileProgressStore::has_legacy_epub)
    }

    fn load(&self, book: BookId) -> io::Result<Option<ReadingPosition>> {
        match (self.current.load_checked(book)?, &self.previous) {
            (None, Some(previous)) => previous.load_checked(book),
            (position, _) => Ok(position),
        }
    }

    fn save(&mut self, book: BookId, position: ReadingPosition) -> io::Result<()> {
        self.current.save(book, position)
    }
}

fn configured(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn progress_dirs() -> Option<(PathBuf, Option<PathBuf>)> {
    if let Some(dir) =
        configured("SINOPIA_PROGRESS_DIR").or_else(|| configured("RUSTLE_PROGRESS_DIR"))
    {
        return Some((dir, None));
    }
    let (current, previous) = state_dirs()?;
    Some((current.join("progress"), Some(previous.join("progress"))))
}

pub(crate) fn recovery_pending(directory: &Path, book: BookId) -> bool {
    journal::root(directory)
        .and_then(|root| journal::read(&root, book))
        .is_some()
}

pub fn local_store() -> Option<LocalProgress> {
    let (current, previous) = progress_dirs()?;
    let mut store = LocalProgress::from_dirs(current.clone(), previous);
    store.journal = journal::root(&current);
    Some(store)
}

pub(crate) fn state_dirs() -> Option<(PathBuf, PathBuf)> {
    let (root, name, previous) =
        if let Some(dir) = configured("XDG_STATE_HOME").filter(|p| p.is_absolute()) {
            (dir, "sinopia", "rustle")
        } else {
            let home = env::home_dir()?;
            if cfg!(target_os = "macos") {
                (
                    home.join("Library/Application Support"),
                    "Sinopia",
                    "Rustle",
                )
            } else {
                (home.join(".local/state"), "sinopia", "rustle")
            }
        };
    Some((root.join(name), root.join(previous)))
}

pub fn resume_epub<S: ProgressStore<Error: Display>>(
    book: &Publication<'_>,
    store: &mut S,
) -> Option<ReadingPosition> {
    match book.saved_position(store) {
        Ok(Some(pos))
            if pos
                .chapter
                .is_some_and(|i| (i as usize) < book.spine().len()) =>
        {
            Some(pos)
        }
        Err(e) => {
            eprintln!("sinopia: could not read local progress: {e}");
            None
        }
        _ => None,
    }
}

pub trait EventSink {
    fn receive(&mut self, event: ReadingEvent);
    fn summary(&self) -> Option<Summary> {
        None
    }
}

impl<F: FnMut(ReadingEvent)> EventSink for F {
    fn receive(&mut self, event: ReadingEvent) {
        self(event);
    }
}

pub struct ReadingView<'a, S, F> {
    #[cfg(feature = "networking")]
    sync_eligible: bool,
    recovery: Recovery,
    #[cfg(any(target_os = "macos", test))]
    estimate: crate::library::reading::Estimate,
    tools: tools::Tools,
    typography: Option<&'a crate::typography::Typography>,
    destination: Option<destination::Panel>,
    advanced: Option<crate::typography::Advanced<'a>>,
    screen: ReaderScreen<'a>,
    default_size: u16,
    store: Option<S>,
    events: F,
    started: Option<Instant>,
    now: Box<dyn Fn() -> Instant + 'a>,
    session: Session,
    summary: Option<Summary>,
    dictionary: Option<DictionaryChain>,
    lookup: lookup::Lookup,
    overlay: DictionaryOverlay,
    toc: TocOverlay,
    previews: figures::Previews,
    navigation: references::Navigation,
    #[cfg(any(target_os = "macos", test))]
    source_title: Option<String>,
}

impl<'a, S: DesktopStore<Error: Display>, F: EventSink> ReadingView<'a, S, F> {
    pub fn new(
        mut screen: ReaderScreen<'a>,
        store: Option<S>,
        explicit_start: bool,
        epub_resume: Option<ReadingPosition>,
        events: F,
    ) -> Result<Self, sinopia_core::EpubError> {
        let recovery = Recovery::open(&mut screen, store.as_ref(), explicit_start, epub_resume)?;
        let mut view = Self {
            recovery,
            #[cfg(any(target_os = "macos", test))]
            estimate: Default::default(),
            #[cfg(feature = "networking")]
            sync_eligible: !explicit_start
                && store.is_some()
                && screen.anchor().chapter.is_some()
                && env::var_os("SINOPIA_EXTERNAL_SYNC").is_none(),
            tools: tools::Tools::new(None, &screen),
            typography: None,
            destination: None,
            advanced: None,
            screen,
            default_size: DEFAULT_ZOOM_SIZE,
            store,
            events,
            started: None,
            now: Box::new(Instant::now),
            session: Session::default(),
            summary: None,
            dictionary: None,
            lookup: Default::default(),
            overlay: DictionaryOverlay::default(),
            toc: TocOverlay::default(),
            previews: Default::default(),
            navigation: Default::default(),
            #[cfg(any(target_os = "macos", test))]
            source_title: None,
        };
        // An explicit CLI start replaces the saved position before Open.
        // Only subsequent navigation uses the session's save_position effect.
        if explicit_start || view.recovery.dirty {
            view.save();
        }
        Ok(view)
    }

    pub fn with_progress_path(mut self, path: &Path) -> Self {
        #[cfg(any(target_os = "macos", test))]
        {
            self.source_title = path.file_stem().map(|s| s.to_string_lossy().into_owned());
        }
        #[cfg(any(target_os = "macos", test))]
        self.estimate.start(path, self.screen.reader().book_id());
        if self.screen.reader().publication().is_some() {
            self.navigation.path = Some(path.to_owned());
        }
        self
    }

    pub fn with_typography(mut self, typography: &'a crate::typography::Typography) -> Self {
        self.typography = Some(typography);
        #[cfg(not(test))]
        let root = progress_dirs().map(|(root, _)| root);
        // Browser fixtures supply a temporary settings directory. Never load
        // or commit their annotations in the signed-in user's notebook.
        #[cfg(test)]
        let root = typography
            .resource_dir()
            .map(|dir| dir.join("fixture-notes"));
        self.tools = tools::Tools::new(root.as_deref(), &self.screen);
        self.tools.refresh(&mut self.screen);
        self.with_default_size(typography.default_size())
    }

    fn advanced_changed(&mut self, change: Change) -> Change {
        if matches!(change, Change::Closed | Change::Reflow) {
            self.advanced = None;
        }
        self.overlay_changed(change)
    }

    pub fn with_default_size(mut self, size: u16) -> Self {
        self.default_size = size.max(1);
        self
    }

    fn zoom(&mut self, key: Shortcut, frame: &Frame) -> Change {
        if !self.session.visible() || self.menu_open() {
            return Change::None;
        }
        let current = self.screen.size();
        let target = match key {
            Shortcut::ZoomIn => current.saturating_add(2),
            Shortcut::ZoomOut => current.saturating_sub(2).max(1),
            Shortcut::ZoomReset => self.default_size,
            _ => return Change::None,
        };
        if target == current {
            return Change::None;
        }
        if !matches!(self.screen.handle(Command::Menu, frame), Ok(Change::Opened)) {
            return Change::None;
        }
        let step = if target > current {
            Command::Right
        } else {
            Command::Left
        };
        for _ in 0..current.abs_diff(target) {
            if self.screen.handle(step, frame).is_err() {
                let _ = self.screen.handle(Command::Back, frame);
                return Change::None;
            }
        }
        match self.screen.handle(Command::Select, frame) {
            Ok(Change::Reflow) => {
                let effects = self.session.changed(Change::Reflow);
                self.apply(Change::Reflow, effects)
            }
            Ok(_) => {
                if self.screen.menu_open() {
                    let _ = self.screen.handle(Command::Back, frame);
                }
                Change::None
            }
            Err(error) => {
                if self.screen.menu_open() {
                    let _ = self.screen.handle(Command::Back, frame);
                }
                eprintln!("sinopia: could not resize text: {error}");
                Change::None
            }
        }
    }

    fn save(&mut self) {
        self.recovery.dirty = self.store.is_some();
        self.retry_save();
    }

    fn apply(&mut self, change: Change, effects: Effects) -> Change {
        if matches!(change, Change::Turned | Change::Reflow) {
            self.tools.clear(&mut self.screen);
        }
        for cause in effects.events.into_iter().flatten() {
            self.emit(cause);
        }
        if effects.save_position {
            self.save();
        }
        // ReaderScreen already calls the desktop TypeCatalog on Aa apply.
        // WindowView uses Change to request a redraw or exit the book.
        if effects.refresh == Refresh::None && change != Change::Exit {
            Change::None
        } else {
            change
        }
    }

    fn overlay_changed(&mut self, change: Change) -> Change {
        let effects = self.session.changed(change);
        self.apply(change, effects)
    }

    fn jump_to_chapter(&mut self, index: usize) -> Change {
        let previous = self.screen.anchor();
        match self.screen.jump_to_chapter(index) {
            Ok(true) => {
                self.tools.record(previous, &mut self.screen);
                // Emit Jump and save position while still hidden so overlay
                // time is excluded, then emit Shown to resume the reading clock.
                let jump = self.session.jumped();
                let close = self.session.changed(Change::Closed);
                let _ = self.apply(Change::Closed, jump);
                self.apply(Change::Closed, close)
            }
            Ok(false) => self.overlay_changed(Change::Closed),
            Err(error) => {
                eprintln!("sinopia: could not jump to chapter: {error}");
                self.tools.message = Some(CHAPTER_ERROR);
                self.overlay_changed(Change::Closed)
            }
        }
    }

    fn open_dictionary(&mut self, selection: Option<DictionaryOverlay>, frame: &Frame) -> Change {
        #[cfg(any(target_os = "macos", test))]
        if self.dictionary.as_ref().is_none_or(|chain| {
            chain
                .revision
                .is_some_and(|rev| rev != crate::resources::revision())
        }) {
            self.dictionary = DictionaryChain::configured(
                self.typography.and_then(|t| t.resource_dir()),
                configured_dictionaries(),
            );
        }
        #[cfg(not(any(target_os = "macos", test)))]
        if self.dictionary.is_none() {
            self.dictionary = DictionaryChain::from_settings(
                env::var_os("SINOPIA_DICTIONARIES").as_deref(),
                env::var_os("SINOPIA_DICTIONARY").as_deref(),
            );
        }
        self.show_dictionary(selection, frame)
    }

    fn open_figure(&mut self, result: Result<illustration::Illustration, &'static str>) -> Change {
        match result {
            Ok(image) => {
                self.navigation.image = Some(image);
                self.overlay_changed(Change::Opened)
            }
            Err(message) => {
                self.tools.message = Some(message);
                Change::Redraw
            }
        }
    }

    fn show_dictionary(&mut self, selection: Option<DictionaryOverlay>, frame: &Frame) -> Change {
        if self.dictionary.is_none() {
            let setup = self.overlay.message(
                #[cfg(target_os = "macos")]
                "Install a StarDict .ifo in Settings or set SINOPIA_DICTIONARIES before launch.",
                #[cfg(not(target_os = "macos"))]
                "Set SINOPIA_DICTIONARIES to a path list or SINOPIA_DICTIONARY to one StarDict .ifo file, then restart Sinopia.",
            );
            return self.overlay_changed(setup);
        }
        let reader = self.screen.reader();
        if let Some(selection) = selection {
            self.overlay = selection;
        } else if let Some((start, word)) = self.tools.marks.cursor_word(reader) {
            if self.overlay.open_word(reader, start, word) != Change::Opened {
                let notice = self
                    .overlay
                    .message("Select a whole word visible on this page.");
                return self.overlay_changed(notice);
            }
        } else {
            let picker = self.overlay.open(reader);
            return self.overlay_changed(picker);
        }
        // A hold or an active selection already picked the word. Pause
        // before reading dictionary files, exactly once for this visit.
        self.overlay_changed(Change::Opened);
        self.command(Command::Select, frame);
        Change::Opened
    }

    fn emit(&mut self, cause: Cause) {
        let now = (self.now)();
        if cause == Cause::Open {
            self.started = Some(now);
        }
        let Some(started) = self.started else { return };
        if cause == Cause::Close {
            self.started = None;
        }
        self.events.receive(ReadingEvent {
            book: self.screen.reader().book_id(),
            position: self.screen.anchor(),
            elapsed: now.duration_since(started),
            cause,
        });
    }
}

impl<S: DesktopStore<Error: Display>, F: EventSink> WindowView for ReadingView<'_, S, F> {
    #[cfg(target_os = "macos")]
    fn accessible_page(&self, frame: &Frame) -> crate::window::accessibility::Page {
        if self.menu_open() {
            let mut page = self.accessible_overlay(frame);
            page.anchor = Some((self.screen.reader().book_id(), self.screen.anchor()));
            return page;
        }
        let mut page = crate::window::accessibility::Page::reader(
            &self.screen,
            frame,
            self.source_title.as_deref(),
        );
        if let Some(text) = self.tools.marks.selected(self.screen.reader()) {
            page.heading.push_str(&format!(
                ", selected {}",
                crate::window::accessibility::label(text)
            ));
        }
        if let Some(message) = self.reader_tools().notice {
            page.heading.push_str(&format!(", {message}"));
        }
        page
    }

    #[cfg(target_os = "macos")]
    fn book_name(&self) -> Option<String> {
        self.screen.reader().title().map(|title| {
            title
                .chars()
                .filter(|c| !c.is_control())
                .take(256)
                .collect()
        })
    }

    #[cfg(any(target_os = "macos", test))]
    fn reading_status(&self) -> Option<crate::window::ReadingStatus> {
        if self.menu_open() {
            return None;
        }
        let reader = self.screen.reader();
        // Use only the visible page and existing index. A repaint must never
        // paginate the rest of the book or change the saved passage.
        let progress = reader.progress();
        let chapter_number = reader.chapter_index().map(|index| index + 1);
        Some(crate::window::ReadingStatus {
            chapter: reader
                .chapter_title()
                .unwrap_or_default()
                .chars()
                .take(128)
                .filter(|c| !c.is_control())
                .collect(),
            page: progress.page,
            pages: progress.chapter_pages,
            chapter_number,
            chapter_count: chapter_number.map(|_| reader.chapter_count()),
            book_permille: self.estimate.permille(reader, self.screen.anchor()),
        })
    }

    fn content(&self) -> &dyn View {
        self.screen.reader()
    }

    fn dictionary_title(&self) -> Option<String> {
        self.overlay.is_open().then(|| {
            if self.lookup.pending() {
                return "Dictionary  •  Looking up…  •  Esc cancel".into();
            }
            if let Some(chain) = &self.dictionary
                && self.overlay.selected_word(self.screen.reader()).is_some()
            {
                return chain.title();
            }
            "Dictionary  •  Esc close".into()
        })
    }

    fn contents_title(&self) -> Option<String> {
        self.toc.is_open().then(|| {
            if self.navigation.links_open {
                return "Illustrations & Links  •  ↑ / ↓ focus  •  Enter open  •  Esc close".into();
            }
            let total = self.toc.chapter_count();
            if total == 0 {
                return "Contents  •  No chapters  •  Esc close".into();
            }
            let selected = self.toc.selected_chapter().unwrap_or(0) + 1;
            let unit = self.navigation.contents_unit(selected - 1);
            format!(
                "Contents  •  {unit} {selected}/{total}  •  ↑ / ↓ focus  •  ← / → page  •  Enter jump  •  Esc close"
            )
        })
    }

    fn notebook_jump(&mut self, book: BookId, position: ReadingPosition) -> bool {
        if self.screen.reader().book_id() != book || !self.session.visible() || self.menu_open() {
            return false;
        }
        self.go_to_passage(position, None);
        if self.screen.anchor() != position {
            return false;
        }
        self.tools.show_destination(&mut self.screen);
        true
    }
    #[cfg(any(target_os = "macos", test))]
    fn notebook_open(&self) -> bool {
        self.tools.showing_marks() && self.recovery.prompt.is_none()
    }
    #[cfg(target_os = "macos")]
    fn take_notebook_export(&mut self) -> bool {
        self.tools.take_export()
    }
    #[cfg(any(target_os = "macos", test))]
    fn notebook_export(&self, file: &mut std::fs::File) -> io::Result<usize> {
        self.tools
            .export(file, self.screen.reader(), self.source_title.as_deref())
    }
    fn prepare_leave(&mut self, why: Departure) -> bool {
        if self.tools.note_open() {
            self.tools.message = Some("Save or cancel this note first.");
            return false;
        }
        self.guard_leave(why)
    }
    fn take_departure(&mut self) -> Option<Departure> {
        self.recovery.take_departure()
    }
    fn cancel_leave(&mut self) {
        self.cancel_discard();
    }

    fn reader_tools(&self) -> ReaderTools {
        if self.recovery.prompt.is_none()
            && let Some(panel) = &self.destination
        {
            return ReaderTools {
                title: Some(destination::TITLE),
                notice: Some(panel.status()),
                unsaved: self.recovery.issue.is_some() || self.recovery.dirty,
                ..Default::default()
            };
        }
        let mut status = self.tools.status(&self.screen);
        if let Some(note) = &self.navigation.note {
            status.title = Some(match note.borrow().title() {
                "Footnote" => "Footnote",
                "Link" => "Link",
                _ => "Notes & links",
            });
        }
        if self.navigation.image.is_some() && self.recovery.prompt.is_none() {
            status.illustration = true;
            status.title = Some("Illustration");
        }
        if !self.menu_open() && status.notice.is_none() {
            let reader = self.screen.reader();
            status.notice = if reader.figures().len() == 1 && reader.page_text().trim().is_empty() {
                Some("Illustration   ·   P to zoom")
            } else {
                self.navigation.notice(reader)
            };
        }
        if self.advanced.is_some() {
            status.title = Some("Advanced Typography");
        }
        if !self.menu_open()
            && matches!(
                self.tools.message,
                Some(
                    PAGE_ERROR | CHAPTER_ERROR | references::IMAGE_ERROR | references::UNAVAILABLE
                )
            )
        {
            status.title = self.tools.message;
        }
        status.unsaved = self.recovery.issue.is_some() || self.recovery.dirty;
        if self.recovery.prompt.is_some() {
            status.title = self.recovery.issue.or(Some("Position unsaved"));
        } else if !self.menu_open()
            && let Some(issue) = self.recovery.issue
        {
            status.notice = Some(issue);
            status.title = Some(issue);
        }
        status
    }

    fn search_focused(&self) -> bool {
        self.recovery.prompt.is_none() && (self.destination.is_some() || self.tools.editing())
    }

    fn search_key(&mut self, key: &winit::keyboard::Key, frame: &Frame) -> Change {
        if self.destination.is_some() {
            return self.destination_key(key);
        }
        self.find_input(key, frame)
    }

    fn paste_text(&mut self, text: &str, frame: &Frame) -> Change {
        if let Some(panel) = &mut self.destination {
            panel.insert(text.trim());
            return Change::Redraw;
        }
        if self.tools.note_open() {
            if text.len() > crate::notebook::MAX_NOTE_BYTES {
                self.tools.message = Some("Paste exceeds the note limit");
                return Change::Redraw;
            }
            return self.search_key(&winit::keyboard::Key::Character(text.into()), frame);
        }
        self.search_key(&crate::window::paste_query(text), frame)
    }

    fn pending_work(&self) -> bool {
        #[cfg(any(target_os = "macos", test))]
        if self.estimate.pending() {
            return true;
        }
        self.lookup.pending()
            || self
                .destination
                .as_ref()
                .is_some_and(destination::Panel::busy)
            || self.navigation.pending()
            || (self.recovery.retry_at.is_some() && self.recovery.prompt.is_none())
    }

    fn advance(&mut self) -> bool {
        let mut changed = self.advance_destination();
        if self.lookup.pending()
            && let Some(chain) = self.dictionary.as_mut()
        {
            changed |= self
                .lookup
                .advance(chain, &mut self.overlay, self.screen.reader());
        }
        changed |= self.advance_find();
        changed |= self.navigation.advance(self.screen.reader(), &mut self.toc);
        #[cfg(any(target_os = "macos", test))]
        {
            changed |= self.estimate.advance();
        }
        if self.recovery.prompt.is_none()
            && self.recovery.retry_at.is_some_and(|at| (self.now)() >= at)
        {
            self.retry_save();
            changed = true;
        }
        changed
    }

    fn shortcut(&mut self, key: Shortcut, frame: &Frame) -> Change {
        if !self.session.accepts_input() {
            return Change::None;
        }
        if self.recovery.prompt.is_some() {
            return Change::None;
        }
        if self.destination.is_some() {
            return Change::None;
        }
        if key == Shortcut::GoTo && self.session.visible() && !self.menu_open() {
            self.destination = Some(Default::default());
            return self.overlay_changed(Change::Opened);
        }
        if let Some(note) = &mut self.navigation.note {
            if key != Shortcut::References {
                return Change::None;
            }
            let action = note.get_mut().command(self.screen.reader(), Command::Back);
            return self.note_action(action);
        }
        if let Some(image) = &mut self.navigation.image {
            let change = match key {
                Shortcut::ZoomIn => image.zoom_in(),
                Shortcut::ZoomOut => image.zoom_out(),
                Shortcut::ZoomReset => image.fit(),
                Shortcut::References => Change::Closed,
                _ => return Change::None,
            };
            return self.image_changed(change);
        }
        match key {
            Shortcut::Order if self.tools.showing_marks() => {
                let filter = self.tools.next_filter();
                self.reader_action(ReaderAction::PassageFilter(filter), frame)
            }
            Shortcut::Notebook => self.edit_note(),
            Shortcut::Rescan if !self.menu_open() => self.retry_command(),
            Shortcut::Reader(action) => self.reader_action(action, frame),
            Shortcut::Search => self.reader_action(ReaderAction::Find, frame),
            Shortcut::Filter => self.reader_action(ReaderAction::Select, frame),
            Shortcut::Statistics => self.toggle_statistics(),
            Shortcut::Contents | Shortcut::References if self.toc.is_open() => self.close_list(),
            Shortcut::References if self.session.visible() => {
                let reader = self.screen.reader();
                if let [figure] = reader.figures()
                    && reader.page_text().trim().is_empty()
                {
                    return self.open_figure(figures::zoom(
                        reader,
                        figure,
                        self.screen.scale_percent(),
                    ));
                }
                let change = self
                    .navigation
                    .open_links(self.screen.reader(), &mut self.toc);
                self.overlay_changed(change)
            }
            Shortcut::Contents if self.session.visible() => {
                let change = self.navigation.open_contents(&self.screen, &mut self.toc);
                self.overlay_changed(change)
            }
            Shortcut::Dictionary if self.overlay.is_open() && !self.session.occluded() => {
                let Some(chain) = &mut self.dictionary else {
                    return Change::None;
                };
                if self.overlay.selected_word(self.screen.reader()).is_none() {
                    return Change::None;
                }
                self.lookup.cancel();
                chain.cycle();
                if matches!(chain.status, LookupStatus::Selecting) {
                    self.overlay_changed(Change::Redraw)
                } else {
                    // Use the shared return-to-word transition to discard the
                    // old definition (including errors) without moving the cursor.
                    self.command(Command::Select, frame)
                }
            }
            Shortcut::Dictionary if self.session.visible() => self.open_dictionary(None, frame),
            Shortcut::ZoomIn | Shortcut::ZoomOut | Shortcut::ZoomReset => self.zoom(key, frame),
            _ => Change::None,
        }
    }

    fn toggle_statistics(&mut self) -> Change {
        if self.recovery.prompt.is_some() || !self.session.accepts_input() {
            return Change::None;
        }
        if self.summary.take().is_some() {
            return self.overlay_changed(Change::Closed);
        }
        if !self.session.visible() || self.started.is_none() {
            return Change::None;
        }
        // Hidden checkpoints the visible interval before the snapshot. If the
        // sink has no summary, unwind the modal without presenting either state.
        let change = self.overlay_changed(Change::Opened);
        self.summary = self.events.summary();
        if self.summary.is_none() {
            self.overlay_changed(Change::Closed);
            return Change::None;
        }
        change
    }

    fn statistics_title(&self) -> Option<String> {
        self.summary.as_ref().map(Summary::title)
    }

    fn menu_open(&self) -> bool {
        self.recovery.prompt.is_some()
            || self.destination.is_some()
            || self.tools.open()
            || self.advanced.is_some()
            || self.summary.is_some()
            || self.screen.menu_open()
            || self.overlay.is_open()
            || self.toc.is_open()
            || self.navigation.image.is_some()
            || self.navigation.note.is_some()
    }

    fn touch(&mut self, gesture: Gesture, frame: &Frame) -> Change {
        if self.started.is_none() || !self.session.accepts_input() || self.session.occluded() {
            return Change::None;
        }
        if self.recovery.prompt.is_some() {
            return self.prompt_touch(gesture, frame);
        }
        if let Some(note) = &mut self.navigation.note {
            let reader = self.screen.reader();
            let action = match gesture {
                Gesture::Tap(x, y) => note.get_mut().tap(reader, x, y),
                Gesture::Swipe(Direction::Left) => note.get_mut().command(reader, Command::Down),
                Gesture::Swipe(Direction::Right) => note.get_mut().command(reader, Command::Up),
                _ => return Change::None,
            };
            return self.note_action(action);
        }
        if let Some(image) = &mut self.navigation.image {
            let change = image.touch(gesture, frame);
            return self.image_changed(change);
        }
        if self.destination.is_some() {
            return self.destination_touch(gesture, frame);
        }
        if self.tools.open() {
            return self.tool_touch(gesture, frame);
        }
        if let Some(panel) = &mut self.advanced {
            let change = panel.touch(gesture, &mut self.screen, frame);
            return self.advanced_changed(change);
        }
        if !self.menu_open() && matches!(gesture, Gesture::Tap(..)) && self.reader_tools().selection
        {
            self.tools.clear(&mut self.screen);
            return Change::Redraw;
        }
        if !self.menu_open()
            && let Gesture::Tap(x, y) = gesture
            && let Some(result) =
                figures::open(self.screen.reader(), x, y, self.screen.scale_percent())
        {
            return self.open_figure(result);
        }
        if !self.menu_open()
            && let Gesture::Tap(x, y) = gesture
            && let Some(index) = self.navigation.hit(self.screen.reader(), x, y)
        {
            return self.follow(index, false);
        }
        // A modal consumes even a missed row or an unsupported gesture.
        let command = if self.toc.is_open() {
            let Some(command) = self.toc.touch_command(frame, gesture) else {
                return Change::None;
            };
            command
        } else if self.overlay.is_open() {
            // The word picker leaves the page behind it interactive. Only
            // unclaimed contacts inside that page may select another word.
            let gesture = if let Some(layout) = self.lookup.layout.get_mut().as_ref()
                && let Gesture::Tap(x, y) | Gesture::Hold(x, y) = gesture
            {
                if let Some(hit) = layout.hit(x, y) {
                    return if matches!(gesture, Gesture::Tap(..)) {
                        self.dictionary_hit(hit, frame)
                    } else {
                        Change::None
                    };
                }
                let Some((x, y)) = layout.viewport.page_point(frame, x, y) else {
                    return Change::None;
                };
                if matches!(gesture, Gesture::Tap(..)) {
                    Gesture::Tap(x, y)
                } else {
                    Gesture::Hold(x, y)
                }
            } else {
                gesture
            };
            let Some(command) = self
                .overlay
                .touch_command(self.screen.reader(), frame, gesture)
            else {
                return Change::None;
            };
            command
        } else if let Some(summary) = &mut self.summary {
            use crate::library::dashboard::Action;
            match gesture {
                Gesture::Tap(x, y) if summary.dashboard.visible() => {
                    match summary.dashboard.tap(x, y) {
                        Action::Back => Command::Back,
                        Action::Session => Command::Down,
                        Action::Book => Command::Up,
                        Action::Pick => return self.overlay_changed(Change::Redraw),
                        Action::Miss => return Change::None,
                    }
                }
                Gesture::Tap(x, y)
                    if usize::from(x) < frame.width() && usize::from(y) < frame.height() =>
                {
                    Command::Back
                }
                Gesture::Swipe(Direction::Up | Direction::Left) => Command::Down,
                Gesture::Swipe(Direction::Down | Direction::Right) => Command::Up,
                _ => return Change::None,
            }
        } else if self.screen.menu_open() {
            let action = if self.typography.is_some()
                && let Some(inspector) =
                    crate::typography::inspector::Inspector::new(frame, &self.screen, false)
            {
                inspector
                    .hit(gesture)
                    .and_then(|(index, right)| self.screen.type_row(index, right))
            } else {
                self.screen.type_touch(frame, gesture)
            };
            let Some(command) = action else {
                return Change::None;
            };
            command
        } else {
            match touch::page(frame, gesture) {
                Some(PageAction::Turn(input)) => Command::Turn(input),
                Some(PageAction::Typography) => Command::Menu,
                Some(PageAction::Tools) => return self.toggle_statistics(),
                Some(PageAction::Library) => Command::Back,
                Some(PageAction::Lookup(x, y)) => {
                    let mut selection = DictionaryOverlay::default();
                    if selection.open_at(self.screen.reader(), x, y) != Change::Opened {
                        return Change::None;
                    }
                    return self.open_dictionary(Some(selection), frame);
                }
                None => return Change::None,
            }
        };
        self.command(command, frame)
    }

    fn command(&mut self, command: Command, frame: &Frame) -> Change {
        if !self.session.accepts_input() {
            return Change::None;
        }
        if self.recovery.prompt.is_some() {
            return self.prompt_command(command);
        }
        if let Some(note) = &mut self.navigation.note {
            let action = note.get_mut().command(self.screen.reader(), command);
            return self.note_action(action);
        }
        if let Some(image) = &mut self.navigation.image {
            let change = image.command(command, frame);
            return self.image_changed(change);
        }
        if self.destination.is_some() {
            return self.destination_command(command);
        }
        if self.tools.open() {
            return self.tool_command(command, frame);
        }
        if let Some(panel) = &mut self.advanced {
            let change = panel.command(command, &mut self.screen, frame);
            return self.advanced_changed(change);
        }
        if !self.menu_open()
            && let Some(change) = self.selection_command(command, frame)
        {
            return change;
        }
        if let Some(summary) = &mut self.summary {
            if matches!(command, Command::Select | Command::Back) {
                return self.toggle_statistics();
            }
            let change = summary.navigate(command);
            return self.overlay_changed(change);
        }
        if let Some(action) = self.toc.command(command, frame) {
            return match action {
                TocAction::None => Change::None,
                TocAction::Redraw => self.overlay_changed(Change::Redraw),
                TocAction::Closed => self.close_list(),
                TocAction::Jump(index) => self.choose_destination(index),
            };
        }
        if self.overlay.is_open()
            && matches!(
                command,
                Command::Up | Command::Down | Command::Left | Command::Right
            )
            && let Some(page) = self.lookup.layout.get_mut().as_ref().and_then(|l| l.page)
        {
            let change = self.overlay.turn_definition(page, command);
            return self.overlay_changed(change);
        }
        if self.overlay.is_open()
            && command == Command::Select
            && let Some(chain) = &mut self.dictionary
        {
            chain.status = LookupStatus::Selecting;
            if self.overlay.definition().is_none()
                && let Some(selection) = self.overlay.selected_range(self.screen.reader())
            {
                self.lookup.request(selection);
                return self.overlay_changed(Change::Redraw);
            }
        }
        if let Some(change) =
            self.overlay
                .command(command, self.screen.reader(), frame, DEFAULT_FONT, |_| {
                    Err(LookupError::Io)
                })
        {
            if change != Change::None {
                self.lookup.cancel();
            }
            if change == Change::Closed
                && let Some(chain) = &mut self.dictionary
            {
                chain.choice = None;
                chain.status = LookupStatus::Selecting;
            }
            return self.overlay_changed(change);
        }
        match self.session.dispatch(&mut self.screen, command, frame) {
            Ok((Change::Exit, _)) if !self.prepare_leave(Departure::Back) => Change::Opened,
            Ok((change, effects)) => self.apply(change, effects),
            Err(error) => {
                eprintln!("sinopia: could not update page: {error}");
                self.tools.message = Some(PAGE_ERROR);
                Change::Redraw
            }
        }
    }

    fn lifecycle(&mut self, cause: Cause) {
        if cause == Cause::Close {
            self.lookup.cancel();
            self.close_recovery();
        } else if matches!(cause, Cause::Hidden | Cause::Suspend) && self.recovery.prompt.is_none()
        {
            self.retry_save();
        }
        if let Some(event) = self.session.lifecycle(cause) {
            self.emit(event);
        }
    }

    #[cfg(feature = "networking")]
    fn sync_anchor(&self) -> Option<ReadingPosition> {
        (self.sync_eligible && !self.reader_tools().unsaved).then(|| self.screen.anchor())
    }

    #[cfg(feature = "networking")]
    fn confirm_restore(&mut self) {
        self.rebase_restore();
    }

    #[cfg(feature = "networking")]
    fn restore_position(&mut self, book: BookId, position: ReadingPosition) -> bool {
        if self.reader_tools().unsaved || self.screen.reader().book_id() != book {
            return false;
        }
        match self.screen.restore(position) {
            Ok(true) => {
                self.tools.clear(&mut self.screen);
                true
            }
            Ok(false) => false,
            Err(error) => {
                eprintln!("sinopia: could not restore synced position: {error}");
                false
            }
        }
    }

    fn resize(&mut self, frame: &Frame, scale_percent: u16) -> bool {
        let old_page_start = self.screen.reader().page_range().start;
        match self.screen.resize(frame, scale_percent) {
            Ok(true) => {
                self.tools.clear(&mut self.screen);
                if let Some(panel) = &mut self.destination {
                    panel.resized();
                }
                if let Some(image) = &mut self.navigation.image {
                    image.set_scale(scale_percent);
                }
                self.lookup.cancel();
                self.overlay
                    .remap_after_reflow(old_page_start, self.screen.reader());
                let effects = self.session.resized();
                self.apply(Change::Redraw, effects);
                true
            }
            Ok(false) => false,
            Err(error) => {
                if !matches!(
                    error,
                    sinopia_core::EpubError::Layout(sinopia_core::TextError::PageTooSmall)
                ) {
                    eprintln!("sinopia: could not resize page: {error}");
                }
                false
            }
        }
    }

    fn paint_window(
        &self,
        pixels: &mut [u32],
        width: usize,
        paper: u32,
        ink: u32,
        page: crate::window::Viewport,
    ) -> crate::window::InputSpace {
        use crate::window::InputSpace;
        if self.overlay.is_open() && self.recovery.prompt.is_none() {
            return self.paint_dictionary(pixels, width, paper, ink, page);
        }
        if self.tools.passage_panel() && self.recovery.prompt.is_none() {
            return self
                .tools
                .paint_passages(&self.screen, pixels, width, paper, ink);
        }
        if let Some(summary) = &self.summary
            && self.recovery.prompt.is_none()
        {
            summary.paint(
                pixels,
                width,
                self.screen.scale_percent() as f32 / 100.,
                paper,
                ink,
            );
            if summary.dashboard.visible() {
                return InputSpace::window(pixels, width);
            }
        }
        InputSpace::Page
    }

    fn paint_color(
        &self,
        frame: &Frame,
        output: &mut [u32],
        stride: usize,
        viewport: (usize, usize, usize, usize),
    ) {
        if self.recovery.prompt.is_none()
            && let Some(image) = &self.navigation.image
        {
            image.paint_color(frame, output, stride, viewport);
        } else if self.recovery.prompt.is_none() && (self.tools.open() || !self.menu_open()) {
            if !self.menu_open() {
                self.previews
                    .paint_color(self.screen.reader(), frame, output, stride, viewport);
            }
            self.tools.paint_color(
                self.screen.reader(),
                self.screen.scale_percent(),
                frame,
                output,
                stride,
                viewport,
            );
        }
    }

    fn draw(&self, frame: &mut Frame) {
        if self.recovery.prompt.is_some() {
            return self.recovery.draw(frame);
        }
        if let Some(panel) = &self.destination {
            #[cfg(target_os = "macos")]
            if sinopia_appkit::installed() {
                let _ = self.screen.render(frame, DEFAULT_FONT);
                return;
            }
            return panel.draw(frame, self.screen.scale_percent());
        }
        if self.tools.open() {
            self.tools.draw(frame, self.screen.scale_percent());
            return;
        }
        if let Some(note) = &self.navigation.note {
            let reader = self.screen.reader();
            if !self.navigation.render_links(&self.screen, frame) {
                reader.render(frame);
            }
            note.borrow_mut().draw(frame, reader);
            return;
        }
        if let Some(image) = &self.navigation.image {
            return image.draw(frame);
        }
        match self.navigation.draw_list(&self.toc, &self.screen, frame) {
            Ok(true) => return,
            Ok(false) => {}
            Err(error) => eprintln!("sinopia: could not draw contents: {error}"),
        }
        match self.overlay.draw(self.screen.reader(), frame, DEFAULT_FONT) {
            Ok(true) => return,
            Ok(false) => {}
            Err(error) => eprintln!("sinopia: could not draw dictionary: {error}"),
        }
        if let Some(panel) = &self.advanced {
            return panel.draw(frame, &self.screen);
        }
        if self.screen.menu_open()
            && let Some(types) = self.typography
            && let Some(inspector) =
                crate::typography::inspector::Inspector::new(frame, &self.screen, false)
        {
            return inspector.basic(frame, &self.screen, types);
        }
        if (self.menu_open() || !self.navigation.render_links(&self.screen, frame))
            && let Err(error) = self.screen.render(frame, DEFAULT_FONT)
        {
            eprintln!("sinopia: could not draw menu: {error}");
        }
        if !self.menu_open() {
            self.previews.draw(self.screen.reader(), frame);
        }
        if let Some(summary) = &self.summary
            && let Err(error) = summary.draw(frame)
        {
            eprintln!("sinopia: could not draw statistics: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    mod destination_flow;
    mod dictionary_flow;
    mod notebook_flow;
    mod reference_flow;
    use super::*;
    use sinopia_core::{Input, TextReader, TextStyle};
    use sinopia_storage::MemoryProgressStore;

    #[test]
    fn reopen_file_backed_epub_with_larger_font() {
        use sinopia_storage::{FileCache, FileReader};
        use std::{fs, time::SystemTime};
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("sinopia-reopen-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let frame = Frame::new(480, 800, 384000).unwrap();
        let open = |size| {
            let path = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/the-tide-clock.epub"
            );
            let font = DEFAULT_FONT;

            let epub = Publication::open(FileReader::from(fs::File::open(path).unwrap()))
                .unwrap()
                .with_cache(FileCache::open(dir.join("cache")).unwrap());
            let mut store = LocalProgress {
                current: FileProgressStore::new(dir.join("sinopia")),
                previous: Some(FileProgressStore::new(dir.join("previous"))),
                journal: None,
            };
            let saved = resume_epub(&epub, &mut store);
            let chapter = saved.and_then(|p| p.chapter).unwrap_or(0);
            let reader = TextReader::from_publication(
                epub.into(),
                chapter as usize,
                font,
                &frame,
                TextStyle::new(size),
            )
            .unwrap();
            ReadingView::new(
                ReaderScreen::new(reader, font, size),
                Some(store),
                false,
                saved,
                |_| {},
            )
            .unwrap()
        };
        let old = dir.join("previous/8ba99b939a7053a0.position");
        fs::create_dir(dir.join("previous")).unwrap();
        fs::write(&old, "1:1:0").unwrap();
        let saved = {
            let mut first = open(25);
            assert_eq!(first.content().chapter_title(), Some("The Green Buoy"));
            assert_eq!(first.command(Command::Left, &frame), Change::Turned);
            assert_eq!(first.content().page_number(), Some(1));
            assert_eq!(first.command(Command::Right, &frame), Change::Turned);
            assert_eq!(first.command(Command::Right, &frame), Change::Turned);
            assert_eq!(first.content().chapter_title(), Some("The Green Buoy"));
            first.screen.reader().page_range().start
        };
        let mut next = open(32);
        assert_eq!(next.content().chapter_title(), Some("The Green Buoy"));
        assert!(next.screen.reader().page_range().contains(&saved));
        let anchor = next.screen.anchor();
        assert_eq!(anchor.chapter, Some(1));
        assert_eq!(anchor.byte_offset as usize, saved);
        for direction in [Command::Right, Command::Left, Command::Left, Command::Right] {
            next.command(Command::Menu, &frame);
            next.command(direction, &frame);
            next.command(Command::Down, &frame);
            assert_eq!(next.command(Command::Select, &frame), Change::Reflow);
            assert_eq!(next.screen.anchor(), anchor);
            assert_eq!(next.screen.reader().chapter_index(), Some(1));
            assert!(next.screen.reader().page_range().contains(&saved));
        }
        assert_eq!(open(25).content().page_number(), Some(2));
        let before = next.screen.reader().page_range();
        assert_eq!(next.command(Command::Right, &frame), Change::Turned);
        assert_eq!(next.command(Command::Left, &frame), Change::Turned);
        assert_eq!(next.screen.reader().page_range(), before);
        assert_eq!(open(32).screen.anchor(), next.screen.reader().position());
        assert!(
            dir.join(format!(
                "sinopia/{}.position",
                next.screen.reader().book_id()
            ))
            .is_file()
        );
        assert_eq!(fs::read_to_string(old).unwrap(), "1:1:0");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn page_turns_resume_across_layouts_and_explicit_starts_override() {
        let text = include_str!("../tests/fixtures/the-tide-clock.txt");
        let font = DEFAULT_FONT;
        let panel = Frame::new(480, 800, 384000).unwrap();
        let open = |size, store, explicit| {
            let reader = TextReader::new(text, font, &panel, TextStyle::new(size)).unwrap();
            ReadingView::new(
                ReaderScreen::new(reader, font, size),
                store,
                explicit,
                None,
                |_| {},
            )
            .unwrap()
        };
        let mut first = open(24, Some(MemoryProgressStore::default()), false);
        assert_eq!(
            first.command(Command::Turn(Input::Next), &panel),
            Change::Turned
        );
        let saved = first.screen.reader().page_range().start;
        let mut resumed = open(32, first.store, false);
        assert!(resumed.screen.reader().page_range().contains(&saved));
        for direction in [Command::Right, Command::Right, Command::Left] {
            resumed.command(Command::Select, &panel);
            resumed.command(direction, &panel);
            assert_eq!(resumed.command(Command::Select, &panel), Change::Reflow);
            assert_eq!(resumed.screen.anchor().byte_offset as usize, saved);
            assert!(resumed.screen.reader().page_range().contains(&saved));
        }
        // Reopening without a turn must not drift to an earlier page.
        let same = open(24, resumed.store, false);
        assert_eq!(same.screen.reader().page_range().start, saved);
        let reset = open(24, same.store, true);
        assert_eq!(reset.content().page_number(), Some(1));
        assert_eq!(
            open(24, reset.store, false).content().page_number(),
            Some(1)
        );
    }

    #[test]
    fn failed_turn_preserves_an_interior_anchor_without_a_store() {
        let panel = Frame::with_format(800, 480, sinopia_core::PixelFormat::Mono1, 48000).unwrap();
        let text = include_str!("../tests/fixtures/the-tide-clock.txt");
        let reader = TextReader::new(text, DEFAULT_FONT, &panel, TextStyle::new(24)).unwrap();
        let mut screen = ReaderScreen::new(reader, DEFAULT_FONT, 24);
        let anchor = ReadingPosition {
            chapter: None,
            byte_offset: 12,
        };
        assert!(screen.restore(anchor).unwrap());
        let mut view =
            ReadingView::new(screen, None::<MemoryProgressStore>, false, None, |_| {}).unwrap();
        assert_eq!(view.command(Command::Left, &panel), Change::None);
        view.command(Command::Menu, &panel);
        view.command(Command::Left, &panel);
        assert_eq!(view.command(Command::Select, &panel), Change::Reflow);
        assert_eq!(view.screen.size(), 23);
        assert_eq!(view.screen.anchor(), anchor);
        assert_eq!(view.command(Command::Right, &panel), Change::Turned);
        assert_eq!(view.screen.anchor(), view.screen.reader().position());
        assert_ne!(view.screen.anchor(), anchor);
    }

    #[derive(Default)]
    struct Writes(Vec<ReadingPosition>);

    impl DesktopStore for Writes {}

    impl ProgressStore for Writes {
        type Error = std::convert::Infallible;

        fn load(&self, _: BookId) -> Result<Option<ReadingPosition>, Self::Error> {
            Ok(self.0.last().copied())
        }

        fn save(&mut self, _: BookId, position: ReadingPosition) -> Result<(), Self::Error> {
            self.0.push(position);
            Ok(())
        }
    }

    #[test]
    fn redraw_cancel_and_reflow_never_save_or_count_as_turns() {
        use Command::*;
        let mut panel = Frame::new(480, 800, 384000).unwrap();
        let text = include_str!("../tests/fixtures/the-tide-clock.txt");
        let reader = TextReader::new(text, DEFAULT_FONT, &panel, TextStyle::new(24)).unwrap();
        let book = reader.book_id();
        let mut trace = Vec::new();
        let mut view = ReadingView::new(
            ReaderScreen::new(reader, DEFAULT_FONT, 24),
            Some(Writes::default()),
            false,
            None,
            |event| trace.push(event),
        )
        .unwrap();

        view.lifecycle(Cause::Open);
        assert_eq!(view.command(Left, &panel), Change::None);
        assert_eq!(view.command(Right, &panel), Change::Turned);
        let anchor = view.screen.anchor();
        view.draw(&mut panel);
        let original = panel.pixels().to_vec();
        for command in [Menu, Right, Back] {
            view.command(command, &panel);
            view.draw(&mut panel);
        }
        assert_eq!(panel.pixels(), original);
        view.command(Menu, &panel);
        view.lifecycle(Cause::Hidden);
        view.lifecycle(Cause::Shown);
        view.command(Right, &panel);
        assert_eq!(view.command(Select, &panel), Change::Reflow);
        view.draw(&mut panel);
        let changed = panel.pixels().to_vec();
        assert_ne!(changed, original);
        view.draw(&mut panel);
        assert_eq!(panel.pixels(), changed);
        view.lifecycle(Cause::Suspend);
        view.lifecycle(Cause::Resume);
        view.lifecycle(Cause::Close);
        assert_eq!(view.store.unwrap().0, [anchor]);
        assert!(
            trace
                .windows(2)
                .all(|pair| pair[0].elapsed <= pair[1].elapsed)
        );
        assert!(trace[0].elapsed.is_zero());
        assert!(trace.iter().all(|event| event.book == book));
        assert!(trace[1..].iter().all(|event| event.position == anchor));
        assert_eq!(
            trace.iter().map(|event| event.cause).collect::<Vec<_>>(),
            [
                Cause::Open,
                Cause::Turn,
                Cause::Hidden,
                Cause::Shown,
                Cause::Hidden,
                Cause::Reflow,
                Cause::Shown,
                Cause::Suspend,
                Cause::Resume,
                Cause::Close
            ]
        );
    }

    #[derive(Default)]
    struct TestSink {
        log: Vec<ReadingEvent>,
        summary_available: bool,
    }

    impl EventSink for TestSink {
        fn receive(&mut self, event: ReadingEvent) {
            self.log.push(event);
        }

        fn summary(&self) -> Option<Summary> {
            // The snapshot must include the visible interval up to this key.
            assert_eq!(self.log.last().unwrap().cause, Cause::Hidden);
            self.summary_available
                .then(|| Summary::new(Default::default(), false))
        }
    }

    #[test]
    fn shared_page_turn_trace() {
        let frame = Frame::new(480, 800, 384_000).unwrap();
        let text = include_str!("../../../examples/the-tide-clock.txt");
        let reader = TextReader::new(text, DEFAULT_FONT, &frame, TextStyle::new(24)).unwrap();
        let mut view = ReadingView::new(
            ReaderScreen::new(reader, DEFAULT_FONT, 24),
            Some(Writes::default()),
            false,
            None,
            TestSink::default(),
        )
        .unwrap();
        view.lifecycle(Cause::Open);
        view.events.log.clear();
        for row in include_str!("../../../tests/conformance/page-turns.txt").lines() {
            let fields: Vec<_> = row.split_whitespace().collect();
            let [action, offset, effect] = fields[..] else {
                panic!("{row}")
            };
            let command = match action {
                "previous" => Command::Left,
                "next" => Command::Right,
                _ => panic!("{row}"),
            };
            let change = view.command(command, &frame);
            let anchor = view.screen.anchor();
            assert_eq!(anchor.byte_offset, offset.parse::<u64>().unwrap(), "{row}");
            let writes = &mut view.store.as_mut().unwrap().0;
            let events = &mut view.events.log;
            match effect {
                "turn" => {
                    assert_eq!(change, Change::Turned);
                    assert_eq!(writes.as_slice(), [anchor]);
                    assert_eq!(events.len(), 1);
                    assert_eq!(events[0].cause, Cause::Turn);
                    assert_eq!(events[0].position, anchor);
                }
                "idle" => {
                    assert_eq!(change, Change::None);
                    assert!(writes.is_empty() && events.is_empty());
                }
                _ => panic!("{row}"),
            }
            writes.clear();
            events.clear();
        }
    }

    fn trace_view(frame: &Frame, explicit: bool) -> ReadingView<'static, Writes, TestSink> {
        let text = include_str!("../tests/fixtures/the-tide-clock.txt");
        let reader = TextReader::new(text, DEFAULT_FONT, frame, TextStyle::new(24)).unwrap();
        let mut screen = ReaderScreen::new(reader, DEFAULT_FONT, 24);
        assert!(
            screen
                .restore(ReadingPosition {
                    chapter: None,
                    byte_offset: 12,
                })
                .unwrap()
        );
        ReadingView::new(
            screen,
            Some(Writes::default()),
            explicit,
            None,
            TestSink::default(),
        )
        .unwrap()
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn accessible_page_uses_the_visible_anchor_and_only_turns_on_request() {
        let frame = Frame::new(640, 860, 640 * 860).unwrap();
        let mut view = trace_view(&frame, false);
        view.lifecycle(Cause::Open);
        let anchor = ReadingPosition {
            chapter: None,
            byte_offset: 32,
        };
        assert!(view.screen.restore(anchor).unwrap());
        let page = view.accessible_page(&frame);
        assert_eq!(page.context, "reader");
        assert!(page.items[page.selected].starts_with("At half past six"));
        assert!(page.frames[page.selected][2] > 0.0);
        assert_eq!(view.screen.anchor(), anchor);
        assert_eq!(page, view.accessible_page(&frame));
        assert_ne!(page.action(&mut view, &frame, "ax-next", ""), Change::None);
        assert_ne!(view.screen.anchor(), anchor);
        assert_eq!(page.action(&mut view, &frame, "ax-next", ""), Change::None);
    }

    #[test]
    fn find_and_history_save_jumps_only_and_cancel_preserves_the_passage() {
        use crate::window::handle_key;
        use winit::keyboard::{Key, NamedKey};
        let mut frame = Frame::new(480, 800, 384_000).unwrap();
        let epub = include_bytes!("../tests/fixtures/the-tide-clock.epub");
        let book = Publication::open(&epub[..]).unwrap();
        let reader =
            TextReader::from_publication(book.into(), 0, DEFAULT_FONT, &frame, TextStyle::new(24))
                .unwrap();
        let mut view = ReadingView::new(
            ReaderScreen::new(reader, DEFAULT_FONT, 24),
            Some(Writes::default()),
            false,
            None,
            TestSink::default(),
        )
        .unwrap();
        let origin = view.screen.anchor();
        view.lifecycle(Cause::Open);
        for cancel in [true, false] {
            assert_eq!(
                handle_key(&mut view, &Key::Character("/".into()), &frame),
                Change::Opened
            );
            assert!(view.search_focused());
            handle_key(&mut view, &Key::Character("BUOY".into()), &frame);
            if cancel {
                assert_eq!(
                    handle_key(&mut view, &Key::Named(NamedKey::Escape), &frame),
                    Change::Closed
                );
                assert!(!view.advance());
            }
            assert_eq!(view.screen.anchor(), origin);
            assert!(view.store.as_ref().unwrap().0.is_empty());
        }
        while view.advance() {}
        assert!(view.reader_tools().matches);
        view.draw(&mut frame);
        assert_eq!(
            handle_key(&mut view, &Key::Named(NamedKey::Enter), &frame),
            Change::Closed
        );
        let hit = view.screen.anchor();
        assert_ne!(origin.chapter, hit.chapter);
        assert!(!view.menu_open());
        assert_eq!(view.store.as_ref().unwrap().0, [hit]);
        assert_eq!(
            view.events.log.iter().map(|e| e.cause).collect::<Vec<_>>(),
            [
                Cause::Open,
                Cause::Hidden,
                Cause::Shown,
                Cause::Hidden,
                Cause::Jump,
                Cause::Shown
            ]
        );
        assert_eq!(
            handle_key(&mut view, &Key::Character("[".into()), &frame),
            Change::Redraw
        );
        assert_eq!(view.screen.anchor(), origin);
        assert!(view.reader_tools().next);
        handle_key(&mut view, &Key::Character("]".into()), &frame);
        assert_eq!(view.screen.anchor(), hit);
        assert_eq!(view.store.as_ref().unwrap().0, [hit, origin, hit]);
        handle_key(&mut view, &Key::Character("g".into()), &frame);
        assert_ne!(view.screen.anchor(), hit);
        assert!(
            view.events
                .log
                .iter()
                .skip(6)
                .all(|e| e.cause == Cause::Jump)
        );
    }

    #[test]
    fn mark_shortcuts_selection_reopen_and_confirmed_removal_do_not_turn_pages() {
        use crate::window::{handle_key, handle_key_with_modifiers};
        use winit::keyboard::{Key, ModifiersState, NamedKey};
        let root = tempfile::tempdir().unwrap();
        let mut frame = Frame::new(480, 800, 384_000).unwrap();
        let mut view = trace_view(&frame, false);
        let origin = view.screen.anchor();
        view.tools = tools::Tools::new(Some(root.path()), &view.screen);
        view.lifecycle(Cause::Open);
        let press = |view: &mut ReadingView<'_, Writes, TestSink>, ch: &str, frame: &Frame| {
            handle_key(view, &Key::Character(ch.into()), frame)
        };
        press(&mut view, "b", &frame);
        assert!(view.reader_tools().bookmarked);
        press(&mut view, "v", &frame);
        handle_key_with_modifiers(
            &mut view,
            &Key::Named(NamedKey::ArrowRight),
            ModifiersState::SHIFT,
            &frame,
        );
        assert!(view.reader_tools().selection);
        press(&mut view, "h", &frame);
        assert!(!view.reader_tools().selection);
        view.tools = tools::Tools::new(Some(root.path()), &view.screen);
        assert!(view.reader_tools().bookmarked);
        assert_eq!(press(&mut view, "m", &frame), Change::Opened);
        view.draw(&mut frame);
        // The highlight at byte zero sorts before the bookmark at byte 12.
        view.command(Command::Down, &frame);
        handle_key(&mut view, &Key::Named(NamedKey::Delete), &frame);
        assert_eq!(view.reader_tools().title, Some("Remove Saved Passage"));
        view.command(Command::Back, &frame);
        assert!(view.reader_tools().bookmarked);
        handle_key(&mut view, &Key::Named(NamedKey::Backspace), &frame);
        view.command(Command::Select, &frame);
        assert!(!view.reader_tools().bookmarked);
        assert_eq!(view.screen.anchor(), origin);
        assert!(view.store.as_ref().unwrap().0.is_empty());
        assert_eq!(view.command(Command::Select, &frame), Change::Closed);
        assert_eq!(view.screen.anchor().byte_offset, 0);
        assert_eq!(view.store.as_ref().unwrap().0, [view.screen.anchor()]);
        assert_eq!(
            view.events.log.iter().map(|e| e.cause).collect::<Vec<_>>(),
            [Cause::Open, Cause::Hidden, Cause::Jump, Cause::Shown]
        );
    }

    #[test]
    fn typography_inspector_previews_without_saving_or_advancing_the_book() {
        use crate::typography::{Overrides, Typography};
        for (factor, portrait) in [(1u16, false), (2, false), (1, true), (2, true)] {
            let (width, height, left, top, advanced_top) = if portrait {
                (640, 860, 118, 320, 260)
            } else {
                (1080, 740, 676, 0, 0)
            };
            let root = tempfile::tempdir().unwrap();
            let k = usize::from(factor);
            let mut frame = Frame::new(width * factor, height * factor, usize::MAX).unwrap();
            let types = Typography::load(
                &frame,
                24,
                Overrides::default(),
                Some(root.path().to_owned()),
            )
            .unwrap();
            let (font, style) = types.layout_scaled(100 * factor);
            let reader = TextReader::new(
                include_str!("../tests/fixtures/the-tide-clock.txt"),
                font,
                &frame,
                style,
            )
            .unwrap();
            let mut screen = types.screen_scaled(reader, 100 * factor);
            let anchor = ReadingPosition {
                chapter: None,
                byte_offset: 345,
            };
            assert!(screen.restore(anchor).unwrap());
            let mut view = ReadingView::new(
                screen,
                Some(Writes::default()),
                false,
                None,
                TestSink::default(),
            )
            .unwrap()
            .with_typography(&types);
            view.lifecycle(Cause::Open);
            let tap = |x: u16, y: u16| Gesture::Tap(x * factor, y * factor);
            let sample = |f: &Frame| {
                if portrait {
                    return f.pixels()[..220 * k * f.stride()].to_vec();
                }
                f.pixels()
                    .chunks_exact(f.stride())
                    .flat_map(|row| row[..676 * k].iter().copied())
                    .collect::<Vec<_>>()
            };
            assert_eq!(view.command(Command::Menu, &frame), Change::Opened);
            view.draw(&mut frame);
            let before = sample(&frame);
            assert_eq!(view.touch(tap(130, 133), &frame), Change::None);
            assert_eq!(
                view.touch(tap(left + 358, top + 138), &frame),
                Change::Redraw
            );
            view.draw(&mut frame);
            assert!(sample(&frame) != before);
            assert_eq!(view.screen.menu_size(), Some(25));
            assert_eq!(
                view.touch(tap(left + 71, top + 423), &frame),
                Change::Closed
            );
            assert!(!root.path().join("typography-v1").exists());
            assert_eq!(
                view.shortcut(Shortcut::Reader(ReaderAction::Advanced), &frame),
                Change::Opened
            );
            view.draw(&mut frame);
            assert!(sample(&frame) == before);
            assert_eq!(
                view.touch(tap(left + 358, advanced_top + 154), &frame),
                Change::Redraw
            );
            view.draw(&mut frame);
            assert!(sample(&frame) != before);
            assert_eq!(view.command(Command::Select, &frame), Change::Reflow);
            assert_eq!(
                view.screen.reader().layout_options().left,
                Some(31 * factor)
            );
            assert!(root.path().join("layout-v1").is_file());
            assert_eq!(view.screen.anchor(), anchor);
            assert!(view.store.as_ref().unwrap().0.is_empty());
            assert_eq!(
                view.events.log.iter().map(|e| e.cause).collect::<Vec<_>>(),
                [
                    Cause::Open,
                    Cause::Hidden,
                    Cause::Shown,
                    Cause::Hidden,
                    Cause::Reflow,
                    Cause::Shown
                ]
            );
        }
    }

    #[test]
    fn advanced_layout_applies_once_without_a_progress_write() {
        use crate::typography::{Overrides, Typography};
        let root = tempfile::tempdir().unwrap();
        let mut frame = Frame::new(480, 800, 384_000).unwrap();
        let types = Typography::load(
            &frame,
            24,
            Overrides::default(),
            Some(root.path().to_owned()),
        )
        .unwrap();
        let (font, style) = types.layout();
        let text = include_str!("../tests/fixtures/the-tide-clock.txt");
        let reader = types
            .configure(TextReader::new(text, font, &frame, style).unwrap())
            .unwrap();
        let mut screen = types.screen(reader);
        let origin = ReadingPosition {
            chapter: None,
            byte_offset: 345,
        };
        assert!(screen.restore(origin).unwrap());
        let mut view = ReadingView::new(
            screen,
            Some(Writes::default()),
            false,
            None,
            TestSink::default(),
        )
        .unwrap()
        .with_typography(&types);
        view.lifecycle(Cause::Open);
        for cancel in [true, false] {
            assert_eq!(
                view.shortcut(Shortcut::Reader(ReaderAction::Advanced), &frame),
                Change::Opened
            );
            assert!(view.menu_open());
            view.command(Command::Down, &frame);
            view.command(Command::Right, &frame);
            view.draw(&mut frame);
            if cancel {
                assert_eq!(view.command(Command::Back, &frame), Change::Closed);
                assert!(!root.path().join("layout-v1").exists());
            } else {
                assert_eq!(view.command(Command::Select, &frame), Change::Reflow);
                assert!(root.path().join("layout-v1").is_file());
            }
            assert!(!view.menu_open());
            assert_eq!(view.screen.anchor(), origin);
            assert!(view.store.as_ref().unwrap().0.is_empty());
        }
        assert_eq!(
            view.events.log.iter().map(|e| e.cause).collect::<Vec<_>>(),
            [
                Cause::Open,
                Cause::Hidden,
                Cause::Shown,
                Cause::Hidden,
                Cause::Reflow,
                Cause::Shown
            ]
        );
    }

    #[test]
    fn reading_status_uses_existing_layout_without_indexing_or_writing() {
        let frame = Frame::new(480, 800, 384_000).unwrap();
        let mut view = trace_view(&frame, false);
        view.lifecycle(Cause::Open);
        let anchor = view.screen.anchor();
        let indexed = view.screen.reader().indexed_pages();
        let first = view.reading_status().unwrap();
        assert!(first.chapter.is_empty());
        assert_eq!((first.chapter_number, first.chapter_count), (None, None));
        assert_eq!((first.page, first.pages), (1, None));
        assert!((1..1000).contains(&first.book_permille));
        assert_eq!(view.screen.reader().indexed_pages(), indexed);
        assert_eq!(view.screen.anchor(), anchor);
        assert!(view.store.as_ref().unwrap().0.is_empty());
        assert_eq!(view.events.log.len(), 1);

        assert_eq!(view.command(Command::Menu, &frame), Change::Opened);
        assert!(view.reading_status().is_none());
        assert_eq!(view.command(Command::Back, &frame), Change::Closed);
        let total = view.screen.index_chapter(128).unwrap();
        assert_eq!(view.reading_status().unwrap().pages, Some(total));
        for page in 2..=total {
            assert_eq!(view.command(Command::Right, &frame), Change::Turned);
            let current = view.reading_status().unwrap();
            assert_eq!((current.page, current.pages), (page, Some(total)));
            assert_eq!(current.book_permille == 1000, page == total);
        }
        assert_eq!(view.store.as_ref().unwrap().0.len(), total - 1);
    }

    #[test]
    fn session_orders_reflow_visibility_and_lifecycle_from_an_explicit_start() {
        use Command::*;
        use std::{cell::Cell, time::Duration};
        let frame = sinopia_reader::Limits::embedded().frame(480, 800).unwrap();
        let millis = Cell::new(100);
        let origin = Instant::now();
        let mut view = trace_view(&frame, true);
        view.now = Box::new(|| origin + Duration::from_millis(millis.get()));
        let start = view.screen.anchor();
        assert_eq!(view.store.as_ref().unwrap().0, [start]);
        assert!(view.events.log.is_empty());

        view.lifecycle(Cause::Open);
        millis.set(110);
        view.lifecycle(Cause::Open);
        assert_eq!(view.command(Left, &frame), Change::None);
        assert_eq!(view.command(Menu, &frame), Change::Opened);
        view.lifecycle(Cause::Hidden);
        view.lifecycle(Cause::Hidden);
        view.command(Right, &frame);
        millis.set(120);
        assert_eq!(view.command(Select, &frame), Change::Reflow);
        assert!(!view.session.visible());
        millis.set(130);
        view.lifecycle(Cause::Shown);
        view.lifecycle(Cause::Shown);
        millis.set(140);
        view.command(Menu, &frame);
        view.command(Left, &frame);
        millis.set(150);
        assert_eq!(view.command(Select, &frame), Change::Reflow);
        assert_eq!(view.screen.anchor(), start);
        millis.set(160);
        assert_eq!(view.command(Right, &frame), Change::Turned);
        let next = view.screen.anchor();
        assert_ne!(start, next);
        millis.set(170);
        view.lifecycle(Cause::Suspend);
        millis.set(300);
        view.lifecycle(Cause::Resume);
        assert_eq!(view.command(Back, &frame), Change::Exit);
        millis.set(305);
        view.lifecycle(Cause::Close);
        view.lifecycle(Cause::Close);

        assert_eq!(view.store.unwrap().0, [start, next]);
        let trace = view
            .events
            .log
            .iter()
            .map(|event| (event.cause, event.elapsed.as_millis(), event.position))
            .collect::<Vec<_>>();
        assert_eq!(
            trace,
            [
                (Cause::Open, 0, start),
                (Cause::Hidden, 10, start),
                (Cause::Reflow, 20, start),
                (Cause::Shown, 30, start),
                (Cause::Hidden, 40, start),
                (Cause::Reflow, 50, start),
                (Cause::Shown, 50, start),
                (Cause::Turn, 60, next),
                (Cause::Suspend, 70, next),
                (Cause::Resume, 200, next),
                (Cause::Close, 205, next),
            ]
        );
    }

    #[test]
    fn session_recovers_from_no_summary_and_tracks_each_modal_through_occlusion() {
        let frame = sinopia_reader::Limits::embedded().frame(800, 480).unwrap();
        let mut view = trace_view(&frame, false);
        let anchor = view.screen.anchor();
        assert_eq!(view.toggle_statistics(), Change::None);
        view.lifecycle(Cause::Open);
        assert_eq!(view.toggle_statistics(), Change::None);
        assert!(!view.menu_open());
        assert!(view.session.visible());

        // An available summary with zero totals still opens and consumes input.
        view.events.summary_available = true;
        assert_eq!(view.toggle_statistics(), Change::Opened);
        // Page changes redraw inside a single Hidden/Shown interval. The
        // final log and progress spy below must be unaffected by this loop.
        let usage = allocation_counter::measure(|| {
            for _ in 0..256 {
                assert_eq!(view.command(Command::Down, &frame), Change::Redraw);
                assert_eq!(view.command(Command::Down, &frame), Change::None);
                assert_eq!(view.command(Command::Up, &frame), Change::Redraw);
                assert_eq!(view.command(Command::Up, &frame), Change::None);
            }
        });
        assert_eq!(usage.count_total, 0);
        assert_eq!(view.shortcut(Shortcut::Dictionary, &frame), Change::None);
        view.lifecycle(Cause::Hidden);
        assert_eq!(view.command(Command::Back, &frame), Change::Closed);
        assert!(!view.session.visible());
        assert_eq!(view.toggle_statistics(), Change::None);
        assert_eq!(view.shortcut(Shortcut::Dictionary, &frame), Change::None);
        view.lifecycle(Cause::Shown);

        let fixture = DictionaryFixture::new();
        view.dictionary =
            Some(open_dictionary(&fixture.write("Test", &[("the", b"Article")])).unwrap());
        assert_eq!(view.shortcut(Shortcut::Dictionary, &frame), Change::Opened);
        assert_eq!(view.toggle_statistics(), Change::None);
        assert_eq!(view.command(Command::Select, &frame), Change::Redraw);
        view.lifecycle(Cause::Hidden);
        view.lifecycle(Cause::Shown);
        assert!(!view.session.visible());
        assert_eq!(view.command(Command::Back, &frame), Change::Closed);
        assert!(view.session.visible());
        view.lifecycle(Cause::Close);
        assert_eq!(view.screen.anchor(), anchor);
        assert!(view.store.unwrap().0.is_empty());
        assert_eq!(
            view.events
                .log
                .iter()
                .map(|event| event.cause)
                .collect::<Vec<_>>(),
            [
                Cause::Open,
                Cause::Hidden,
                Cause::Shown,
                Cause::Hidden,
                Cause::Shown,
                Cause::Hidden,
                Cause::Shown,
                Cause::Close,
            ]
        );
    }

    #[test]
    fn session_modal_dispatch_needs_no_heap_after_open() {
        let frame = sinopia_reader::Limits::embedded().frame(800, 480).unwrap();
        let reader = TextReader::new("Book", DEFAULT_FONT, &frame, TextStyle::new(24)).unwrap();
        let mut view = ReadingView::new(
            ReaderScreen::new(reader, DEFAULT_FONT, 24),
            Some(Writes::default()),
            false,
            None,
            |_| {},
        )
        .unwrap();
        view.lifecycle(Cause::Open);
        // Measure only dispatch and visibility with a no-op sink, excluding
        // frame and reader construction, rendering, reflow and filesystem I/O.
        let usage = allocation_counter::measure(|| {
            for _ in 0..1024 {
                assert_eq!(view.command(Command::Menu, &frame), Change::Opened);
                view.lifecycle(Cause::Hidden);
                assert_eq!(view.command(Command::Back, &frame), Change::Closed);
                view.lifecycle(Cause::Shown);
            }
        });
        assert_eq!(usage.count_total, 0);
        assert!(view.store.unwrap().0.is_empty());
    }

    fn settle_lookup(view: &mut impl WindowView) {
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while view.pending_work() {
            assert!(
                Instant::now() < deadline,
                "dictionary worker failed to finish"
            );
            view.advance();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    struct DictionaryFixture(tempfile::TempDir);

    impl DictionaryFixture {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        fn root(&self) -> &Path {
            self.0.path()
        }

        fn write(&self, name: &str, entries: &[(&str, &[u8])]) -> PathBuf {
            let path = self.root().join(name).with_extension("ifo");
            let mut index = Vec::new();
            let mut data = Vec::new();
            for (word, body) in entries {
                index.extend_from_slice(word.as_bytes());
                index.push(0);
                index.extend_from_slice(&(data.len() as u32).to_be_bytes());
                index.extend_from_slice(&(body.len() as u32).to_be_bytes());
                data.extend_from_slice(body);
            }
            std::fs::write(
                &path,
                format!(
                    "StarDict's dict ifo file\nversion=3.0.0\nbookname={name}\nwordcount={}\nidxfilesize={}\nsametypesequence=m\n",
                    entries.len(),
                    index.len(),
                ),
            ).unwrap();
            std::fs::write(path.with_extension("idx"), index).unwrap();
            std::fs::write(path.with_extension("dict"), data).unwrap();
            path
        }
    }

    #[test]
    fn resources_dictionary_discovery_refreshes_the_open_reader_and_preserves_priority() {
        use crate::{
            resources::{Kind::Dictionary, disable, enable, install},
            typography::{Overrides, Typography},
        };
        let fixture = DictionaryFixture::new();
        let root = fixture.root();
        let source = fixture.write("Sea", &[("tide", b"Current")]);
        let frame = Frame::new(480, 800, 384_000).unwrap();
        let types =
            Typography::load(&frame, 24, Overrides::default(), Some(root.to_owned())).unwrap();
        let (font, style) = types.layout();
        let reader = TextReader::new("Tide clock", font, &frame, style).unwrap();
        let mut view = ReadingView::new(
            types.screen(reader),
            Some(Writes::default()),
            false,
            None,
            TestSink::default(),
        )
        .unwrap();
        view.typography = Some(&types);
        view.lifecycle(Cause::Open);
        let anchor = view.screen.anchor();
        let name = install(root, Dictionary, &source).unwrap();
        std::fs::remove_file(source.with_extension("dict")).unwrap();
        assert_eq!(view.shortcut(Shortcut::Dictionary, &frame), Change::Opened);
        let dict = view.dictionary.as_mut().unwrap();
        assert_eq!(dict.lookup("Tide"), Ok(Some("Current".into())));
        view.command(Command::Back, &frame);
        disable(root, Dictionary, &name).unwrap();
        view.shortcut(Shortcut::Dictionary, &frame);
        assert_eq!(
            view.dictionary
                .as_ref()
                .map_or(0, |chain| chain.paths.len()),
            configured_dictionaries().len()
        );
        view.command(Command::Back, &frame);
        enable(root, Dictionary, &name).unwrap();
        view.shortcut(Shortcut::Dictionary, &frame);
        assert_eq!(
            view.dictionary.as_mut().unwrap().lookup("Tide"),
            Ok(Some("Current".into()))
        );
        assert_eq!(view.screen.anchor(), anchor);
        let launch = fixture.write("Launch", &[("tide", b"First")]);
        let mut reopened = DictionaryChain::configured(Some(root), vec![launch]).unwrap();
        assert_eq!(reopened.lookup("Tide"), Ok(Some("First".into())));
        assert_eq!(reopened.paths.len(), 2);

        #[cfg(target_os = "macos")]
        {
            use crate::resources::{menu, replace};
            view.command(Command::Back, &frame);
            let updated = fixture.write("Ocean", &[("tide", b"Rising water")]);
            let token = menu(root, Dictionary).unwrap().tokens.remove(0);
            replace(root, Dictionary, &name, &token, &updated).unwrap();
            view.shortcut(Shortcut::Dictionary, &frame);
            let picker = view.accessible_page(&frame);
            assert_eq!(picker.context, "lookup");
            let button = picker.items.iter().position(|s| s == "Look up").unwrap();
            picker.action(&mut view, &frame, "ax-open", &button.to_string());
            settle_lookup(&mut view);
            let lookup = view.accessible_page(&frame);
            assert!(
                lookup.items.iter().any(|s| s.contains("Rising water")),
                "{lookup:?}"
            );
            assert_eq!(menu(root, Dictionary).unwrap().enabled, [name]);
            assert_eq!(view.screen.anchor(), anchor);
        }
    }

    #[test]
    fn resources_missing_corrupt_and_unreadable_stardict_data_never_publish() {
        use crate::resources::{Kind::Dictionary, install, list};
        let fixture = DictionaryFixture::new();
        let root = fixture.root();
        let source = fixture.write("Bad", &[("tide", b"ok"), ("wave", b"\xff")]);
        assert!(install(root, Dictionary, &source).is_err());
        std::fs::remove_file(source.with_extension("dict")).unwrap();
        assert!(install(root, Dictionary, &source).is_err());
        let source = fixture.write("Bad", &[("wave", b"ok"), ("tide", b"out of order")]);
        assert!(install(root, Dictionary, &source).is_err());
        assert!(list(root, Dictionary).unwrap().is_empty());
    }

    #[test]
    fn dictionary_settings_keep_native_order_and_bound_distinct_paths() {
        let paths = (0..=MAX_DICTIONARIES)
            .map(|i| PathBuf::from(format!("Dictionary {i}.ifo")))
            .collect::<Vec<_>>();
        let legacy = OsStr::new("Legacy dictionary.ifo");
        assert!(DictionaryChain::from_settings(None, None).is_none());
        for list in [None, Some(OsStr::new(""))] {
            assert_eq!(
                DictionaryChain::from_settings(list, Some(legacy))
                    .unwrap()
                    .paths
                    .as_ref(),
                [PathBuf::from(legacy)]
            );
        }
        let list = env::join_paths(
            [Path::new(""), &paths[0]]
                .into_iter()
                .chain(paths.iter().map(PathBuf::as_path)),
        )
        .unwrap();
        let chain = DictionaryChain::from_settings(Some(&list), Some(legacy)).unwrap();
        assert_eq!(chain.paths.as_ref(), &paths[..MAX_DICTIONARIES]);
        assert!(chain.cached.is_none());
    }

    #[test]
    fn dictionary_chain_respects_priority_and_skips_damaged_definitions() {
        let fixture = DictionaryFixture::new();
        let primary = fixture.write(
            "Primary dictionary",
            &[("reef", b"First"), ("tide", b"\xff")],
        );
        let fallback = fixture.write(
            "Fallback dictionary",
            &[("reef", b"Second"), ("sea", b"Ocean"), ("tide", b"Current")],
        );
        let mut legacy = DictionaryChain::from_settings(None, Some(primary.as_os_str())).unwrap();
        assert_eq!(legacy.lookup("reef"), Ok(Some("First".into())));
        assert_eq!(legacy.lookup("sea"), Ok(None));
        assert_eq!(legacy.lookup("tide"), Err(LookupError::Definition));

        let list = env::join_paths([&primary, &fallback]).unwrap();
        let mut chain = DictionaryChain::from_settings(Some(&list), None).unwrap();
        assert_eq!(chain.lookup("reef"), Ok(Some("First".into())));
        assert_eq!(chain.lookup("sea"), Ok(Some("Ocean".into())));
        assert_eq!(chain.lookup("tide"), Ok(Some("Current".into())));
        assert_eq!(chain.lookup("absent"), Ok(None));
        assert_eq!(chain.cached.as_ref().unwrap().0, 0);

        // A healthy primary can still answer after the fallback is removed.
        std::fs::remove_file(fallback).unwrap();
        assert_eq!(chain.lookup("reef"), Ok(Some("First".into())));
        assert_eq!(chain.lookup("sea"), Err(LookupError::Io));
    }

    #[test]
    fn dictionary_choice_is_exclusive_even_on_miss_or_unavailable_source() {
        let fixture = DictionaryFixture::new();
        let first = fixture.write("Primary", &[("sea", b"Ocean")]);
        let last = fixture.write("Fallback", &[("salt", b"Mineral"), ("sea", b"Water")]);
        let list = env::join_paths([first, fixture.root().join("Missing.ifo"), last]).unwrap();
        let mut chain = DictionaryChain::from_settings(Some(&list), None).unwrap();
        assert_eq!(chain.lookup("salt"), Ok(Some("Mineral".into())));
        assert!(chain.title().contains("Automatic → 3/3 Fallback"));
        chain.cycle();
        assert_eq!(chain.lookup("salt"), Ok(None));
        chain.cycle();
        assert_eq!(chain.lookup("sea"), Err(LookupError::Io));
        chain.cycle();
        assert_eq!(chain.lookup("sea"), Ok(Some("Water".into())));
        chain.cycle();
        assert_eq!(chain.lookup("sea"), Ok(Some("Ocean".into())));
        assert!(chain.title().contains("Automatic → 1/3 Primary"));
    }

    #[test]
    fn dictionary_follows_the_moving_word_and_preserves_the_selected_passage() {
        use crate::window::handle_key;
        use winit::keyboard::{Key, NamedKey};
        let frame = sinopia_reader::Limits::embedded().frame(800, 480).unwrap();
        let fixture = DictionaryFixture::new();
        let path = fixture.write(
            "Test",
            &[("clock", b"Timepiece"), ("tide", b"Rise and fall.")],
        );
        let mut view = trace_view(&frame, false);
        view.dictionary = Some(open_dictionary(&path).unwrap());
        let anchor = view.screen.anchor();
        view.lifecycle(Cause::Open);
        handle_key(&mut view, &Key::Character("v".into()), &frame);
        handle_key(&mut view, &Key::Named(NamedKey::ArrowRight), &frame);
        for (action, passage, word) in [
            (None, "Tide", "Tide"),
            (
                Some(ReaderAction::Extend(Input::Next)),
                "Tide Clock",
                "Clock",
            ),
            (
                Some(ReaderAction::Drag((137, 44), (90, 44))),
                "Tide Clock",
                "Tide",
            ),
        ] {
            if let Some(action) = action {
                view.shortcut(Shortcut::Reader(action), &frame);
            }
            assert_eq!(
                view.tools.marks.selected(view.screen.reader()),
                Some(passage)
            );
            assert_eq!(
                handle_key(&mut view, &Key::Character("d".into()), &frame),
                Change::Opened
            );
            assert_eq!(view.overlay.selected_word(view.screen.reader()), Some(word));
            settle_lookup(&mut view);
            assert!(view.dictionary_title().unwrap().contains("1/1 Test"));
            assert!(matches!(
                view.dictionary.as_ref().unwrap().status,
                LookupStatus::Definition(Some(0))
            ));
            assert_eq!(view.command(Command::Back, &frame), Change::Closed);
            assert_eq!(
                view.tools.marks.selected(view.screen.reader()),
                Some(passage)
            );
        }
        view.dictionary = None;
        assert_eq!(view.show_dictionary(None, &frame), Change::Opened);
        assert_eq!(view.overlay.selected_word(view.screen.reader()), None);
        assert_eq!(view.command(Command::Back, &frame), Change::Closed);
        assert_eq!(
            view.tools.marks.selected(view.screen.reader()),
            Some("Tide Clock")
        );
        assert_eq!(view.screen.anchor(), anchor);
        assert!(view.store.as_ref().unwrap().0.is_empty());
        use Cause::{Hidden, Open, Shown};
        assert_eq!(
            view.events.log.iter().map(|e| e.cause).collect::<Vec<_>>(),
            [
                Open, Hidden, Shown, Hidden, Shown, Hidden, Shown, Hidden, Shown
            ]
        );
    }

    #[test]
    fn touch_lookup_pages_definitions_and_selects_words_without_turning_the_book() {
        use sinopia_core::touch::{Direction::*, Gesture::*};
        use std::{cell::Cell, time::Duration};
        let frame = sinopia_reader::Limits::embedded().frame(800, 480).unwrap();
        let fixture = DictionaryFixture::new();
        let definition = "Rise and fall of the sea.\n".repeat(20);
        let path = fixture.write(
            "Test",
            &[("clock", b"Timepiece"), ("tide", definition.as_bytes())],
        );
        let seconds = Cell::new(0);
        let start = Instant::now();
        let mut view = trace_view(&frame, false);
        view.now = Box::new(|| start + Duration::from_secs(seconds.get()));
        view.dictionary = DictionaryChain::from_settings(None, Some(path.as_os_str()));
        let anchor = view.screen.anchor();
        view.lifecycle(Cause::Open);
        assert_eq!(view.touch(Hold(0, 0), &frame), Change::None);
        assert!(view.dictionary.as_ref().unwrap().cached.is_none());
        assert!(!view.menu_open());

        // The first line reads "The Tide Clock" at 24 px with a 30 px margin.
        seconds.set(3);
        assert_eq!(view.touch(Hold(90, 44), &frame), Change::Opened);
        assert_eq!(
            view.overlay.selected_word(view.screen.reader()),
            Some("Tide")
        );
        settle_lookup(&mut view);
        assert!(view.dictionary_title().unwrap().contains("1/1 Test"));
        assert_eq!(view.touch(Tap(700, 240), &frame), Change::Redraw);
        assert_eq!(view.touch(Swipe(Right), &frame), Change::Redraw);
        assert_eq!(view.touch(Tap(100, 240), &frame), Change::None);
        assert_eq!(view.touch(Swipe(Left), &frame), Change::Redraw);
        assert_eq!(view.touch(Tap(100, 240), &frame), Change::Redraw);
        assert_eq!(view.touch(Hold(40, 40), &frame), Change::None);
        assert_eq!(view.touch(Tap(800, 5), &frame), Change::None);

        // Return to word selection via the footer. A miss on the right side
        // must not turn the book, and tapping Clock looks it up immediately.
        assert_eq!(view.touch(Tap(200, 420), &frame), Change::Redraw);
        assert_eq!(view.touch(Tap(720, 44), &frame), Change::None);
        assert_eq!(view.touch(Tap(137, 44), &frame), Change::Redraw);
        assert_eq!(
            view.overlay.selected_word(view.screen.reader()),
            Some("Clock")
        );
        settle_lookup(&mut view);
        assert!(view.dictionary_title().unwrap().contains("1/1 Test"));
        assert_eq!(view.touch(Swipe(Left), &frame), Change::None);
        seconds.set(90);
        assert_eq!(view.touch(Tap(400, 240), &frame), Change::Closed);
        assert!(view.dictionary_title().is_none());
        assert_eq!(view.screen.anchor(), anchor);
        assert!(view.store.as_ref().unwrap().0.is_empty());

        seconds.set(92);
        assert_eq!(view.touch(Swipe(Left), &frame), Change::Turned);
        let next = view.screen.anchor();
        assert_ne!(next, anchor);
        view.lifecycle(Cause::Close);
        assert_eq!(view.store.unwrap().0, [next]);
        assert_eq!(
            view.events
                .log
                .iter()
                .map(|e| (e.cause, e.elapsed.as_secs()))
                .collect::<Vec<_>>(),
            [
                (Cause::Open, 0),
                (Cause::Hidden, 3),
                (Cause::Shown, 90),
                (Cause::Turn, 92),
                (Cause::Close, 92)
            ]
        );
    }

    #[test]
    fn dictionary_setup_and_occlusion_do_not_cycle_sources() {
        let frame = sinopia_reader::Limits::embedded().frame(800, 480).unwrap();
        let mut view = trace_view(&frame, false);
        view.lifecycle(Cause::Open);
        // Avoid mutating process-wide environment variables in a parallel test.
        let setup = view.overlay.message("No dictionary configured.");
        assert_eq!(view.overlay_changed(setup), Change::Opened);
        assert!(!view.dictionary_title().unwrap().contains("D switch"));
        assert_eq!(view.shortcut(Shortcut::Dictionary, &frame), Change::None);
        assert_eq!(view.command(Command::Back, &frame), Change::Closed);

        view.dictionary = DictionaryChain::from_settings(None, Some(OsStr::new("Only.ifo")));
        assert_eq!(view.shortcut(Shortcut::Dictionary, &frame), Change::Opened);
        let automatic = view.dictionary_title();
        view.lifecycle(Cause::Hidden);
        assert_eq!(view.shortcut(Shortcut::Dictionary, &frame), Change::None);
        view.lifecycle(Cause::Shown);
        assert_eq!(view.dictionary_title(), automatic);
        assert_eq!(view.shortcut(Shortcut::Dictionary, &frame), Change::Redraw);
        assert!(view.dictionary_title().unwrap().contains("1/1 Only"));
        assert_eq!(view.shortcut(Shortcut::Dictionary, &frame), Change::Redraw);
        assert_eq!(view.dictionary_title(), automatic);
        assert!(view.dictionary.as_ref().unwrap().cached.is_none());
        assert_eq!(view.command(Command::Back, &frame), Change::Closed);
        assert!(view.store.unwrap().0.is_empty());
    }

    #[test]
    fn library_dictionary_keys_keep_the_word_and_a_single_hidden_interval() {
        use crate::{
            library::Browser,
            window::{handle_key, title},
        };
        use sinopia_statistics::FileStore;
        use std::{cell::Cell, fs, time::Duration};
        use winit::keyboard::{Key, NamedKey};

        let fixture = DictionaryFixture::new();
        let first = fixture.write("Primary", &[("sea", b"Ocean")]);
        let last = fixture.write("Fallback", &[("salt", b"Mineral")]);
        let list = env::join_paths([first, fixture.root().join("Missing.ifo"), last]).unwrap();
        let source = "Sea salt lies on the rocks.\n".repeat(60);
        fs::write(fixture.root().join("story.txt"), &source).unwrap();
        let mut frame = sinopia_reader::Limits::embedded().frame(800, 480).unwrap();
        let reader = TextReader::new(source, DEFAULT_FONT, &frame, TextStyle::new(24)).unwrap();
        let book = reader.book_id();
        let mut screen = ReaderScreen::new(reader, DEFAULT_FONT, 24);
        let anchor = ReadingPosition {
            chapter: None,
            byte_offset: 4,
        };
        assert!(screen.restore(anchor).unwrap());
        let progress = fixture.root().join("progress");
        let history = fixture.root().join("statistics");
        let mut stats = statistics::Statistics::new(Some(history.clone()));
        let mut log = Vec::new();
        let seconds = Cell::new(0);
        let start = Instant::now();
        let mut view = ReadingView::new(
            screen,
            Some(FileProgressStore::new(&progress)),
            false,
            None,
            |event: ReadingEvent| {
                log.push((event.cause, event.elapsed.as_secs(), event.position));
                stats.receive(event);
            },
        )
        .unwrap();
        view.now = Box::new(|| start + Duration::from_secs(seconds.get()));
        view.dictionary = DictionaryChain::from_settings(Some(&list), None);
        let mut pending = Some(view);
        let mut app = Browser::with_state(
            fixture.root().to_owned(),
            None,
            statistics::Statistics::new(None),
            move |_, _, _, _| Ok((book, Box::new(pending.take().unwrap()))),
        );
        let d = Key::Character("d".into());
        let enter = Key::Named(NamedKey::Enter);
        let esc = Key::Named(NamedKey::Escape);
        let right = Key::Named(NamedKey::ArrowRight);
        while app.advance() {}
        assert_eq!(handle_key(&mut app, &d, &frame), Change::None);
        assert_eq!(handle_key(&mut app, &enter, &frame), Change::Redraw);
        app.draw(&mut frame);
        let original = frame.pixels().to_vec();
        seconds.set(5);
        assert_eq!(handle_key(&mut app, &d, &frame), Change::Opened);
        let automatic = title("", &frame, &app);
        assert!(automatic.contains("Automatic") && automatic.contains("D switch"));
        assert_eq!(handle_key(&mut app, &right, &frame), Change::Redraw);
        app.draw(&mut frame);
        let salt = frame.pixels().to_vec();
        assert_eq!(handle_key(&mut app, &enter, &frame), Change::Redraw);
        settle_lookup(&mut app);
        assert!(title("", &frame, &app).contains("Automatic → 3/3 Fallback"));
        app.draw(&mut frame);
        let mineral = frame.pixels().to_vec();
        assert!(mineral != salt);

        // Cycle out of a definition, a miss and an unavailable dictionary.
        // No previous panel or first-word reset may survive the change.
        seconds.set(600);
        for name in ["1/3 Primary", "2/3 Missing", "3/3 Fallback"] {
            assert_eq!(handle_key(&mut app, &d, &frame), Change::Redraw);
            let label = title("", &frame, &app);
            assert!(
                label.contains(name) && !label.contains("Automatic"),
                "{label}"
            );
            app.draw(&mut frame);
            assert!(frame.pixels() == salt);
            assert_eq!(handle_key(&mut app, &enter, &frame), Change::Redraw);
            settle_lookup(&mut app);
            app.draw(&mut frame);
            assert_eq!(frame.pixels() == mineral, name == "3/3 Fallback");
        }
        assert_eq!(handle_key(&mut app, &d, &frame), Change::Redraw);
        assert_eq!(title("", &frame, &app), automatic);
        assert_eq!(
            handle_key(&mut app, &Key::Named(NamedKey::ArrowLeft), &frame),
            Change::Redraw
        );
        assert_eq!(handle_key(&mut app, &enter, &frame), Change::Redraw);
        settle_lookup(&mut app);
        assert!(title("", &frame, &app).contains("Automatic → 1/3 Primary"));
        assert_eq!(handle_key(&mut app, &enter, &frame), Change::Redraw);
        assert_eq!(title("", &frame, &app), automatic);
        assert_eq!(handle_key(&mut app, &d, &frame), Change::Redraw);
        assert_eq!(handle_key(&mut app, &esc, &frame), Change::Closed);
        assert!(app.dictionary_title().is_none());
        app.draw(&mut frame);
        assert!(frame.pixels() == original);
        assert!(!progress.exists());
        seconds.set(602);
        assert_eq!(handle_key(&mut app, &d, &frame), Change::Opened);
        assert_eq!(title("", &frame, &app), automatic);
        seconds.set(610);
        assert_eq!(handle_key(&mut app, &esc, &frame), Change::Closed);
        assert_eq!(handle_key(&mut app, &esc, &frame), Change::Redraw);
        drop(app);
        assert!(!progress.exists());
        assert_eq!(
            log,
            [
                (Cause::Open, 0, anchor),
                (Cause::Hidden, 5, anchor),
                (Cause::Shown, 600, anchor),
                (Cause::Hidden, 602, anchor),
                (Cause::Shown, 610, anchor),
                (Cause::Close, 610, anchor),
            ]
        );
        let (saved, skipped) = FileStore::new(history).load(book).unwrap();
        assert_eq!(skipped, 0);
        let totals = saved.totals(None);
        assert_eq!(
            (totals.active_ms, totals.turns, totals.sessions),
            (7_000, 0, 1)
        );
    }

    #[test]
    fn dictionary_fallback_modal_excludes_time_and_restores_the_passage() {
        use sinopia_core::PixelFormat;
        use sinopia_statistics::FileStore;
        use std::{cell::Cell, time::Duration};

        let fixture = DictionaryFixture::new();
        let primary = fixture.write("Primary", &[("sea", b"Wrong definition")]);
        std::fs::write(primary.with_extension("idx"), b"damaged index").unwrap();
        let fallback = fixture.write("Fallback", &[("sea", b"Ocean")]);
        let list = env::join_paths([&primary, &fallback]).unwrap();
        let mut chain = DictionaryChain::from_settings(Some(&list), None).unwrap();
        assert_eq!(chain.lookup("missing"), Err(LookupError::Index));

        let mut frame = Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap();
        let source = "Sea salt lies on the rocks.\n".repeat(60);
        let reader = TextReader::new(source, DEFAULT_FONT, &frame, TextStyle::new(24)).unwrap();
        let book = reader.book_id();
        let mut screen = ReaderScreen::new(reader, DEFAULT_FONT, 24);
        let anchor = ReadingPosition {
            chapter: None,
            byte_offset: 4,
        };
        assert!(screen.restore(anchor).unwrap());
        let directory = fixture.root().join("statistics");
        let stats = statistics::Statistics::new(Some(directory.clone()));
        let seconds = Cell::new(0);
        let start = Instant::now();
        let mut view =
            ReadingView::new(screen, Some(Writes::default()), false, None, stats).unwrap();
        view.now = Box::new(|| start + Duration::from_secs(seconds.get()));
        view.dictionary = DictionaryChain::from_settings(Some(&list), None);

        view.lifecycle(Cause::Open);
        view.draw(&mut frame);
        let original = frame.pixels().to_vec();
        seconds.set(5);
        assert_eq!(view.shortcut(Shortcut::Dictionary, &frame), Change::Opened);
        assert!(view.dictionary.as_ref().unwrap().cached.is_none());
        seconds.set(30);
        assert_eq!(view.command(Command::Select, &frame), Change::Redraw);
        settle_lookup(&mut view);
        assert_eq!(
            view.dictionary.as_ref().unwrap().cached.as_ref().unwrap().0,
            1
        );
        view.draw(&mut frame);
        let mut expected = Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap();
        let mut overlay = DictionaryOverlay::default();
        let reader = view.screen.reader();
        overlay.open(reader);
        overlay.command(Command::Select, reader, &expected, DEFAULT_FONT, |word| {
            assert_eq!(word, "Sea");
            Ok(Some("Ocean".into()))
        });
        overlay.draw(reader, &mut expected, DEFAULT_FONT).unwrap();
        assert!(
            frame.pixels() == expected.pixels(),
            "the overlay should render the fallback definition"
        );
        assert_eq!(
            view.command(Command::Turn(Input::Next), &frame),
            Change::None
        );
        seconds.set(45);
        assert_eq!(view.command(Command::Back, &frame), Change::Closed);
        view.draw(&mut frame);
        assert!(
            frame.pixels() == original,
            "closing should restore the original page"
        );
        assert_eq!(view.screen.anchor(), anchor);
        assert!(view.store.as_ref().unwrap().0.is_empty());
        seconds.set(47);
        view.lifecycle(Cause::Close);
        let (history, skipped) = FileStore::new(directory).load(book).unwrap();
        assert_eq!(skipped, 0);
        let totals = history.totals(None);
        assert_eq!(totals.sessions, 1);
        assert_eq!(totals.turns, 0);
        assert_eq!(totals.active_ms, 7_000);
    }

    #[test]
    fn fluid_resize_preserves_anchor_overlays_statistics_and_logical_settings() {
        use sinopia_statistics::FileStore;
        use std::{cell::Cell, time::Duration};
        let fixture = DictionaryFixture::new();
        let dict = fixture.write("Coast", &[("tide", b"Rising water")]);
        let list = env::join_paths([&dict]).unwrap();

        let frame_1x = Frame::new(640, 860, 640 * 860).unwrap();
        let types = crate::typography::Typography::load(
            &frame_1x,
            24,
            Default::default(),
            Some(fixture.root().join("settings")),
        )
        .unwrap();
        let (font, style) = types.layout();
        let book_data: &'static [u8] = include_bytes!("../tests/fixtures/the-tide-clock.epub");
        let publication = Publication::open(book_data).unwrap();
        let book = publication.book_id();
        let reader =
            TextReader::from_publication(publication.into(), 0, font, &frame_1x, style).unwrap();
        let screen = types.screen(reader);

        let stats_dir = fixture.root().join("statistics");
        let stats = statistics::Statistics::new(Some(stats_dir.clone()));
        let seconds = Cell::new(0);
        let start = Instant::now();
        let mut view =
            ReadingView::new(screen, Some(Writes::default()), false, None, stats).unwrap();
        view.now = Box::new(|| start + Duration::from_secs(seconds.get()));
        view.dictionary = DictionaryChain::from_settings(Some(&list), None);

        view.lifecycle(Cause::Open);
        seconds.set(4);
        assert_eq!(view.command(Command::Right, &frame_1x), Change::Turned);
        let anchor = view.screen.anchor();
        assert_eq!(view.store.as_ref().unwrap().0.len(), 1);

        // Resize to a 2x Retina viewport: physical size doubles, logical stays 24,
        // anchor stays on screen, no extra save or turn is recorded.
        let mut frame_2x = Frame::new(1280, 1720, 1280 * 1720).unwrap();
        seconds.set(7);
        assert!(view.resize(&frame_2x, 200));
        assert_eq!(view.screen.scale_percent(), 200);
        assert_eq!(view.screen.size(), 24);
        assert_eq!(view.screen.reader().font_size(), 48);
        assert_eq!(view.screen.anchor(), anchor);
        assert!(
            view.screen
                .reader()
                .page_range()
                .contains(&(anchor.byte_offset as usize))
        );
        assert_eq!(view.store.as_ref().unwrap().0.len(), 1);
        assert!(!fixture.root().join("settings/typography-v1").exists());
        view.draw(&mut frame_2x);

        // Resize while Dictionary is open: selection stays valid and hidden time stays excluded.
        assert_eq!(
            view.shortcut(Shortcut::Dictionary, &frame_2x),
            Change::Opened
        );
        let selected = view
            .overlay
            .selected_word(view.screen.reader())
            .map(str::to_owned);
        assert!(selected.is_some());
        seconds.set(25);
        let mut frame_150 = Frame::new(1200, 900, 1200 * 900).unwrap();
        assert!(view.resize(&frame_150, 150));
        assert!(view.menu_open());
        assert_eq!(view.screen.reader().font_size(), 36);
        assert!(view.overlay.selected_word(view.screen.reader()).is_some());
        view.draw(&mut frame_150);

        // Dismiss dictionary, then reject a tiny viewport without losing layout or scale.
        seconds.set(40);
        assert_eq!(view.command(Command::Back, &frame_150), Change::Closed);
        let tiny = Frame::new(60, 60, 60 * 60).unwrap();
        assert!(!view.resize(&tiny, 150));
        assert_eq!(view.screen.scale_percent(), 150);
        assert_eq!(view.screen.reader().font_size(), 36);
        assert_eq!(view.screen.anchor(), anchor);

        seconds.set(43);
        view.lifecycle(Cause::Close);
        let (history, skipped) = FileStore::new(stats_dir).load(book).unwrap();
        assert_eq!(skipped, 0);
        let totals = history.totals(None);
        assert_eq!(totals.sessions, 1);
        assert_eq!(totals.turns, 1);
        // 7s visible before opening Dictionary + 3s after closing = 10s (33s hidden excluded).
        assert_eq!(totals.active_ms, 10_000);
    }

    #[test]
    fn toc_shortcut_cancel_jump_statistics_and_resize_follow_overlay_contract() {
        use crate::{
            library::Browser,
            window::{handle_key, title},
        };
        use sinopia_core::{PixelFormat, touch::Gesture};
        use sinopia_statistics::FileStore;
        use std::{cell::Cell, fs, time::Duration};
        use winit::keyboard::{Key, NamedKey};

        let temp = tempfile::tempdir().unwrap();
        let epub_bytes = include_bytes!("../tests/fixtures/the-tide-clock.epub");
        fs::write(temp.path().join("book.epub"), epub_bytes).unwrap();
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let book = Publication::open(&epub_bytes[..]).unwrap();
        let book_id = book.book_id();
        let reader =
            TextReader::from_publication(book.into(), 0, DEFAULT_FONT, &frame, TextStyle::new(24))
                .unwrap();
        let screen = ReaderScreen::new(reader, DEFAULT_FONT, 24);
        let initial_anchor = screen.anchor();

        let progress = temp.path().join("progress");
        let history = temp.path().join("statistics");
        let mut stats = statistics::Statistics::new(Some(history.clone()));
        let mut log = Vec::new();
        let seconds = Cell::new(0);
        let start = Instant::now();
        let mut view = ReadingView::new(
            screen,
            Some(FileProgressStore::new(&progress)),
            false,
            None,
            |event: ReadingEvent| {
                log.push((event.cause, event.elapsed.as_secs(), event.position));
                stats.receive(event);
            },
        )
        .unwrap();
        view.now = Box::new(|| start + Duration::from_secs(seconds.get()));

        let mut pending = Some(view);
        let mut app = Browser::with_state(
            temp.path().to_owned(),
            None,
            statistics::Statistics::new(None),
            move |_, _, _, _| Ok((book_id, Box::new(pending.take().unwrap()))),
        );

        let t = Key::Character("t".into());
        let big_t = Key::Character("T".into());
        let s = Key::Character("s".into());
        let d = Key::Character("d".into());
        let a = Key::Character("a".into());
        let enter = Key::Named(NamedKey::Enter);
        let esc = Key::Named(NamedKey::Escape);
        let down = Key::Named(NamedKey::ArrowDown);
        let up = Key::Named(NamedKey::ArrowUp);

        while app.advance() {}
        assert!(app.reading_status().is_none());
        // T in library view does nothing.
        assert_eq!(handle_key(&mut app, &t, &frame), Change::None);
        // Open book.
        assert_eq!(handle_key(&mut app, &enter, &frame), Change::Redraw);
        assert!(title("", &frame, &app).contains("T  Contents"));
        let initial = app.reading_status().unwrap();
        assert_eq!(
            (initial.chapter_number, initial.chapter_count),
            (Some(1), Some(3))
        );
        assert_eq!(initial.page, 1);
        app.draw(&mut frame);
        let chapter0_pixels = frame.pixels().to_vec();

        // Read for 5s, open TOC with 't', browse, fluid HiDPI resize while open, then cancel with Esc.
        seconds.set(5);
        assert_eq!(handle_key(&mut app, &t, &frame), Change::Opened);
        assert!(app.menu_open());
        assert!(app.reading_status().is_none());
        let toc_title = title("", &frame, &app);
        assert!(toc_title.contains("Contents") && toc_title.contains("Chapter 1/3"));
        // Other overlays and page turns are blocked while TOC is open.
        assert_eq!(handle_key(&mut app, &s, &frame), Change::None);
        assert_eq!(handle_key(&mut app, &d, &frame), Change::None);
        assert_eq!(handle_key(&mut app, &a, &frame), Change::None);
        assert_eq!(
            app.command(Command::Turn(Input::Next), &frame),
            Change::None
        );

        assert_eq!(handle_key(&mut app, &down, &frame), Change::Redraw);
        assert!(title("", &frame, &app).contains("Chapter 2/3"));
        app.draw(&mut frame);
        assert_ne!(frame.pixels(), chapter0_pixels);

        // Fluid HiDPI resize while TOC is open: reflows via Session::resized(),
        // keeps TOC open with the same selection, redraws cleanly at 2x scale,
        // and keeps reading time paused without saving progress.
        seconds.set(35);
        let mut frame_2x = Frame::new(1280, 960, 1280 * 960).unwrap();
        assert!(app.resize(&frame_2x, 200));
        assert!(app.menu_open());
        assert!(title("", &frame_2x, &app).contains("Chapter 2/3"));
        app.draw(&mut frame_2x);
        assert!(frame_2x.pixels().iter().any(|&p| p != 255));
        assert!(!progress.exists());

        // Resize back to the original 1x frame while TOC is still open, then cancel.
        seconds.set(50);
        assert!(app.resize(&frame, 100));
        assert!(app.menu_open());
        assert!(title("", &frame, &app).contains("Chapter 2/3"));

        // Cancel after 60s in overlay: exact passage restored, no save, no turn.
        seconds.set(65);
        assert_eq!(handle_key(&mut app, &esc, &frame), Change::Closed);
        assert!(!app.menu_open());
        assert!(app.contents_title().is_none());
        app.draw(&mut frame);
        assert_eq!(frame.pixels(), chapter0_pixels);
        assert!(!progress.exists());

        // Toggle open & close with uppercase 'T' after 3s of reading.
        seconds.set(68);
        assert_eq!(handle_key(&mut app, &big_t, &frame), Change::Opened);
        seconds.set(80);
        assert_eq!(handle_key(&mut app, &big_t, &frame), Change::Closed);
        assert!(!progress.exists());

        // Read 2s, open TOC, select chapter 0 (already on page 1) -> no jump or save.
        seconds.set(82);
        assert_eq!(handle_key(&mut app, &t, &frame), Change::Opened);
        seconds.set(90);
        assert_eq!(handle_key(&mut app, &enter, &frame), Change::Closed);
        assert!(!progress.exists());

        // Read 4s, open TOC, move to chapter 3 (index 2), select -> Jump + save + Shown.
        seconds.set(94);
        assert_eq!(handle_key(&mut app, &t, &frame), Change::Opened);
        assert_eq!(handle_key(&mut app, &down, &frame), Change::Redraw);
        assert_eq!(handle_key(&mut app, &down, &frame), Change::Redraw);
        assert_eq!(handle_key(&mut app, &down, &frame), Change::None);
        assert_eq!(handle_key(&mut app, &up, &frame), Change::Redraw);
        assert_eq!(handle_key(&mut app, &down, &frame), Change::Redraw);
        assert!(title("", &frame, &app).contains("Chapter 3/3"));
        seconds.set(120);
        assert_eq!(handle_key(&mut app, &enter, &frame), Change::Closed);
        assert!(!app.menu_open());
        assert_eq!(app.content().chapter_title(), Some("The Other Key"));
        let jumped = app.reading_status().unwrap();
        assert_eq!(
            (jumped.chapter_number, jumped.chapter_count),
            (Some(3), Some(3))
        );
        assert_eq!(jumped.chapter, "The Other Key");
        assert_eq!(jumped.page, 1);
        assert!(jumped.book_permille > initial.book_permille);
        assert!(title("", &frame, &app).contains("The Other Key"));
        app.draw(&mut frame);
        assert_ne!(frame.pixels(), chapter0_pixels);

        let jumped_pos = ReadingPosition {
            chapter: Some(2),
            byte_offset: 0,
        };
        assert_eq!(
            FileProgressStore::new(&progress).load(book_id).unwrap(),
            Some(jumped_pos)
        );

        // Read 6s on chapter 3, open TOC and tap outside to cancel.
        seconds.set(126);
        assert_eq!(handle_key(&mut app, &t, &frame), Change::Opened);
        seconds.set(140);
        assert_eq!(app.touch(Gesture::Tap(2, 2), &frame), Change::Closed);

        // Close book after 1 more second of reading.
        seconds.set(141);
        assert_eq!(handle_key(&mut app, &esc, &frame), Change::Redraw);
        drop(app);

        assert_eq!(
            log,
            [
                (Cause::Open, 0, initial_anchor),
                (Cause::Hidden, 5, initial_anchor),
                (Cause::Reflow, 35, initial_anchor),
                (Cause::Reflow, 50, initial_anchor),
                (Cause::Shown, 65, initial_anchor),
                (Cause::Hidden, 68, initial_anchor),
                (Cause::Shown, 80, initial_anchor),
                (Cause::Hidden, 82, initial_anchor),
                (Cause::Shown, 90, initial_anchor),
                (Cause::Hidden, 94, initial_anchor),
                (Cause::Jump, 120, jumped_pos),
                (Cause::Shown, 120, jumped_pos),
                (Cause::Hidden, 126, jumped_pos),
                (Cause::Shown, 140, jumped_pos),
                (Cause::Close, 141, jumped_pos),
            ]
        );
        let (saved, skipped) = FileStore::new(history).load(book_id).unwrap();
        assert_eq!(skipped, 0);
        let totals = saved.totals(None);
        // Active reading intervals: 5 + 3 + 2 + 4 + 6 + 1 = 21 seconds, 0 turns, 1 session.
        assert_eq!(
            (totals.active_ms, totals.turns, totals.sessions),
            (21_000, 0, 1)
        );
    }

    #[test]
    fn toc_handles_plain_text_occlusion_errors_and_zero_heap_navigation() {
        use sinopia_core::{EpubLimits, PixelFormat};
        let mut frame = Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap();

        // Plain text opens informational TOC modal, preserves passage and emits Hidden/Shown.
        let mut plain = trace_view(&frame, false);
        let anchor = plain.screen.anchor();
        plain.lifecycle(Cause::Open);
        plain.draw(&mut frame);
        let original = frame.pixels().to_vec();
        assert_eq!(plain.shortcut(Shortcut::Contents, &frame), Change::Opened);
        assert_eq!(
            plain.contents_title().as_deref(),
            Some("Contents  •  No chapters  •  Esc close")
        );
        plain.draw(&mut frame);
        assert_ne!(frame.pixels(), original);
        assert_eq!(plain.command(Command::Down, &frame), Change::None);
        assert_eq!(plain.command(Command::Select, &frame), Change::Closed);
        plain.draw(&mut frame);
        assert_eq!(frame.pixels(), original);
        assert_eq!(plain.screen.anchor(), anchor);
        assert!(plain.store.as_ref().unwrap().0.is_empty());
        assert_eq!(
            plain.events.log.iter().map(|e| e.cause).collect::<Vec<_>>(),
            [Cause::Open, Cause::Hidden, Cause::Shown]
        );

        // EPUB with chapter limit error on chapter 1: failed jump restores page without saving.
        let epub_bytes = include_bytes!("../tests/fixtures/the-tide-clock.epub");
        let limits = EpubLimits {
            chapter_bytes: 900,
            ..EpubLimits::default()
        };
        let book = Publication::with_limits(&epub_bytes[..], limits).unwrap();
        let reader =
            TextReader::from_publication(book.into(), 0, DEFAULT_FONT, &frame, TextStyle::new(24))
                .unwrap();
        let mut view = ReadingView::new(
            ReaderScreen::new(reader, DEFAULT_FONT, 24),
            Some(Writes::default()),
            false,
            None,
            TestSink::default(),
        )
        .unwrap();
        let before = view.screen.anchor();
        view.lifecycle(Cause::Open);
        assert_eq!(view.shortcut(Shortcut::Contents, &frame), Change::Opened);
        // Zero heap allocations for TOC focus navigation and closing/opening.
        let usage = allocation_counter::measure(|| {
            for _ in 0..128 {
                assert_eq!(view.command(Command::Down, &frame), Change::Redraw);
                assert_eq!(view.command(Command::Up, &frame), Change::Redraw);
            }
        });
        assert_eq!(usage.count_total, 0);

        // Move to oversize chapter 1 while occluded, select -> error closes modal cleanly
        // without emitting Shown while occluded or saving progress.
        assert_eq!(view.command(Command::Down, &frame), Change::Redraw);
        view.lifecycle(Cause::Hidden);
        assert_eq!(view.command(Command::Select, &frame), Change::Closed);
        assert!(!view.session.visible());
        assert_eq!(view.screen.anchor(), before);
        assert!(view.store.as_ref().unwrap().0.is_empty());
        assert_eq!(view.reader_tools().notice, Some(CHAPTER_ERROR));
        // Unocclude resumes visibility once.
        view.lifecycle(Cause::Shown);
        assert!(view.session.visible());
        assert_eq!(
            view.events.log.iter().map(|e| e.cause).collect::<Vec<_>>(),
            [Cause::Open, Cause::Hidden, Cause::Shown]
        );
        // Advance to the actual boundary at this window size.
        loop {
            let anchor = view.screen.anchor();
            let writes = view.store.as_ref().unwrap().0.len();
            let events = view.events.log.len();
            let change = view.command(Command::Right, &frame);
            if change == Change::Turned {
                continue;
            }
            assert_eq!(change, Change::Redraw);
            assert_eq!(view.reader_tools().notice, Some(PAGE_ERROR));
            assert_eq!(view.screen.anchor(), anchor);
            assert_eq!(view.store.as_ref().unwrap().0.len(), writes);
            assert_eq!(view.events.log.len(), events);
            break;
        }
    }

    #[test]
    fn keyboard_zoom_reflows_preserves_anchor_clamps_and_persists_settings() {
        use crate::typography::{Overrides, Typography};
        use std::fs;

        let fixture = DictionaryFixture::new();
        let frame = Frame::new(480, 800, 384_000).unwrap();
        let epub_bytes: &'static [u8] = include_bytes!("../tests/fixtures/the-tide-clock.epub");

        for per_book in [false, true] {
            let settings_dir = fixture
                .root()
                .join(if per_book { "per-book" } else { "global" });
            let types = Typography::load(
                &frame,
                24,
                Overrides {
                    per_book,
                    ..Default::default()
                },
                Some(settings_dir.clone()),
            )
            .unwrap();
            let (font, style) = types.layout();
            let publication = Publication::open(epub_bytes).unwrap();
            let book_id = publication.book_id();
            let reader =
                TextReader::from_publication(publication.into(), 1, font, &frame, style).unwrap();
            let screen = types.screen(reader);

            let mut trace = Vec::new();
            let mut view =
                ReadingView::new(screen, Some(Writes::default()), false, None, |event| {
                    trace.push(event)
                })
                .unwrap()
                .with_default_size(types.default_size());

            view.lifecycle(Cause::Open);
            assert_eq!(view.command(Command::Right, &frame), Change::Turned);
            let anchor = view.screen.anchor();
            assert_eq!(view.store.as_ref().unwrap().0.len(), 1);
            let record_path = if per_book {
                settings_dir
                    .join("books")
                    .join(book_id.to_string())
                    .join("typography-v1")
            } else {
                settings_dir.join("typography-v1")
            };

            // Zoom in (+2 -> 26px) preserves anchor, persists, emits Reflow without extra turn/save.
            assert_eq!(view.shortcut(Shortcut::ZoomIn, &frame), Change::Reflow);
            assert_eq!(view.screen.size(), 26);
            assert_eq!(view.screen.anchor(), anchor);
            assert!(
                view.screen
                    .reader()
                    .page_range()
                    .contains(&(anchor.byte_offset as usize))
            );
            assert_eq!(view.store.as_ref().unwrap().0.len(), 1);
            assert!(fs::read_to_string(&record_path).unwrap().starts_with("26 "));
            if per_book {
                assert!(!settings_dir.join("typography-v1").exists());
            }

            // Zoom out (-2 -> 24px, -2 -> 22px) preserves anchor and persists.
            assert_eq!(view.shortcut(Shortcut::ZoomOut, &frame), Change::Reflow);
            assert_eq!(view.screen.size(), 24);
            assert_eq!(view.shortcut(Shortcut::ZoomOut, &frame), Change::Reflow);
            assert_eq!(view.screen.size(), 22);
            assert_eq!(view.screen.anchor(), anchor);
            assert!(fs::read_to_string(&record_path).unwrap().starts_with("22 "));

            // Reset (Cmd/Ctrl+0 -> 24px) restores default size and persists.
            assert_eq!(view.shortcut(Shortcut::ZoomReset, &frame), Change::Reflow);
            assert_eq!(view.screen.size(), 24);
            assert_eq!(view.screen.anchor(), anchor);
            assert!(fs::read_to_string(&record_path).unwrap().starts_with("24 "));
            // Already at default -> Change::None.
            assert_eq!(view.shortcut(Shortcut::ZoomReset, &frame), Change::None);

            // Blocked while Aa modal or occlusion is active.
            assert_eq!(view.command(Command::Menu, &frame), Change::Opened);
            assert_eq!(view.shortcut(Shortcut::ZoomIn, &frame), Change::None);
            assert_eq!(view.command(Command::Back, &frame), Change::Closed);
            view.lifecycle(Cause::Hidden);
            assert_eq!(view.shortcut(Shortcut::ZoomIn, &frame), Change::None);
            view.lifecycle(Cause::Shown);

            // Clamps cleanly at >= 1px.
            while view.screen.size() > 1 {
                assert_eq!(view.shortcut(Shortcut::ZoomOut, &frame), Change::Reflow);
            }
            assert_eq!(view.screen.size(), 1);
            assert_eq!(view.shortcut(Shortcut::ZoomOut, &frame), Change::None);
            assert_eq!(view.screen.anchor(), anchor);

            // Reset back to 24px and verify no spurious turns or hidden events from zoom.
            assert_eq!(view.shortcut(Shortcut::ZoomReset, &frame), Change::Reflow);
            assert_eq!(view.screen.size(), 24);
            assert_eq!(view.store.as_ref().unwrap().0.len(), 1);
            let turns = trace.iter().filter(|e| e.cause == Cause::Turn).count();
            let reflows = trace.iter().filter(|e| e.cause == Cause::Reflow).count();
            assert_eq!(turns, 1);
            assert!(reflows >= 4);
        }
    }

    #[test]
    fn keyboard_zoom_respects_hidpi_scale_and_persists_logical_size() {
        use crate::typography::{Overrides, Typography};
        use std::fs;

        let fixture = DictionaryFixture::new();
        let settings_dir = fixture.root().join("hidpi-settings");
        let frame_1x = Frame::new(640, 860, 640 * 860).unwrap();
        let frame_2x = Frame::new(1280, 1720, 1280 * 1720).unwrap();
        let epub_bytes: &'static [u8] = include_bytes!("../tests/fixtures/the-tide-clock.epub");

        let types = Typography::load(
            &frame_1x,
            24,
            Overrides::default(),
            Some(settings_dir.clone()),
        )
        .unwrap();
        let (font, style) = types.layout_scaled(200);
        let publication = Publication::open(epub_bytes).unwrap();
        let reader =
            TextReader::from_publication(publication.into(), 1, font, &frame_2x, style).unwrap();
        let screen = types.screen_scaled(reader, 200);

        let mut view = ReadingView::new(screen, Some(Writes::default()), false, None, |_| {})
            .unwrap()
            .with_default_size(types.default_size());
        view.lifecycle(Cause::Open);
        assert_eq!(view.command(Command::Right, &frame_2x), Change::Turned);
        let anchor = view.screen.anchor();
        assert_eq!(view.screen.scale_percent(), 200);
        assert_eq!(view.screen.size(), 24);
        assert_eq!(view.screen.reader().font_size(), 48);

        // Zoom in at 200% Retina: logical +2px -> 26px, physical +4px -> 52px, persists logical 26.
        assert_eq!(view.shortcut(Shortcut::ZoomIn, &frame_2x), Change::Reflow);
        assert_eq!(view.screen.size(), 26);
        assert_eq!(view.screen.reader().font_size(), 52);
        assert_eq!(view.screen.anchor(), anchor);
        assert!(
            view.screen
                .reader()
                .page_range()
                .contains(&(anchor.byte_offset as usize))
        );
        assert!(
            fs::read_to_string(settings_dir.join("typography-v1"))
                .unwrap()
                .starts_with("26 ")
        );

        // Zoom out at 200% Retina: logical -2px -> 24px, physical -> 48px.
        assert_eq!(view.shortcut(Shortcut::ZoomOut, &frame_2x), Change::Reflow);
        assert_eq!(view.screen.size(), 24);
        assert_eq!(view.screen.reader().font_size(), 48);
        assert_eq!(view.screen.anchor(), anchor);

        // Zoom in twice (-> 28px logical / 56px physical), then reset -> 24px logical / 48px physical.
        assert_eq!(view.shortcut(Shortcut::ZoomIn, &frame_2x), Change::Reflow);
        assert_eq!(view.shortcut(Shortcut::ZoomIn, &frame_2x), Change::Reflow);
        assert_eq!(view.screen.size(), 28);
        assert_eq!(view.screen.reader().font_size(), 56);
        assert_eq!(
            view.shortcut(Shortcut::ZoomReset, &frame_2x),
            Change::Reflow
        );
        assert_eq!(view.screen.size(), 24);
        assert_eq!(view.screen.reader().font_size(), 48);
        assert_eq!(view.screen.anchor(), anchor);
        assert!(
            fs::read_to_string(settings_dir.join("typography-v1"))
                .unwrap()
                .starts_with("24 ")
        );
    }

    #[test]
    fn keyboard_zoom_recovers_cleanly_when_larger_size_does_not_fit() {
        use crate::typography::{Overrides, Typography};

        let fixture = DictionaryFixture::new();
        let tiny = Frame::new(120, 120, 14_400).unwrap();
        let types = Typography::load(
            &tiny,
            24,
            Overrides {
                size: Some(24),
                margin: Some(10),
                line_gap: Some(2),
                ..Default::default()
            },
            Some(fixture.root().join("settings")),
        )
        .unwrap();
        let (font, style) = types.layout();
        let reader = TextReader::new("Hello world from Sinopia.", font, &tiny, style).unwrap();
        let mut view =
            ReadingView::new(types.screen(reader), None::<Writes>, false, None, |_| {}).unwrap();
        view.lifecycle(Cause::Open);
        // Zoom in until it stops fitting; menu must never remain stuck open.
        while view.shortcut(Shortcut::ZoomIn, &tiny) == Change::Reflow {}
        assert!(!view.menu_open());
        let max_size = view.screen.size();
        assert_eq!(view.shortcut(Shortcut::ZoomIn, &tiny), Change::None);
        assert!(!view.menu_open());
        assert_eq!(view.screen.size(), max_size);
    }
}
