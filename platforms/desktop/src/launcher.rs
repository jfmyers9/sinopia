//! Desktop welcome launcher and native file/folder pickers.
//! Lets bare `sinopia` open a remembered library folder, pick a folder or book,
//! switch to calibration cards, or accept drag-and-drop paths.
#[cfg(target_os = "macos")]
pub(crate) mod resume;

#[cfg(feature = "networking")]
use crate::services::{
    Effect as ServiceEffect, HostContext as ServiceContext, ServiceEntry, ServicesPanel,
    config::SessionConfig,
    sync::{ProgressDirs, SyncCandidate},
};
use crate::{
    DEFAULT_FONT, Result,
    library::{Browser, Opened, state},
    progress::statistics::Statistics,
    window::{Shortcut, WindowView},
};
use sinopia_core::{
    BookId, Card, Frame, Input, View,
    controls::{Cause, Change, Command, draw_list, move_focus},
    touch::{self, Gesture},
};
use std::{
    cell::RefCell,
    fs, io,
    path::{Path, PathBuf},
    rc::Rc,
};
use winit::keyboard::Key;

const WELCOME_ROWS: [&str; 3] = ["Open Library folder…", "Open a book…", "Calibration cards"];

#[derive(Debug, PartialEq, Eq)]
pub enum Picked {
    Path(PathBuf),
    Cancelled,
    Unavailable,
}

fn parse_picker_output(stdout: &[u8]) -> Option<PathBuf> {
    let text = std::str::from_utf8(stdout).ok()?;
    let trimmed = text.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() || trimmed.bytes().any(|b| matches!(b, b'\0' | b'\n' | b'\r')) {
        return None;
    }
    let cleaned = trimmed.trim_end_matches('/');
    let path = if cleaned.is_empty() && trimmed.starts_with('/') {
        "/"
    } else if cleaned.is_empty() {
        return None;
    } else {
        cleaned
    };
    Some(PathBuf::from(path))
}

#[cfg(target_os = "macos")]
fn run_osascript(script: &str) -> Picked {
    match std::process::Command::new("osascript")
        .args(["-e", script])
        .output()
    {
        Ok(output) if output.status.success() => {
            parse_picker_output(&output.stdout).map_or(Picked::Cancelled, Picked::Path)
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("-128") || stderr.contains("User canceled") {
                Picked::Cancelled
            } else {
                eprintln!("sinopia: picker failed: {}", stderr.trim());
                Picked::Unavailable
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Picked::Unavailable,
        Err(error) => {
            eprintln!("sinopia: picker failed: {error}");
            Picked::Unavailable
        }
    }
}

#[cfg(target_os = "macos")]
pub fn pick_folder() -> Picked {
    run_osascript(r#"POSIX path of (choose folder with prompt "Choose Sinopia Library Folder")"#)
}

#[cfg(target_os = "macos")]
pub fn pick_book() -> Picked {
    run_osascript(
        r#"POSIX path of (choose file with prompt "Open a Book" of type {"epub", "txt"})"#,
    )
}

#[cfg(all(unix, not(target_os = "macos")))]
fn run_unix_picker(commands: &[(&str, &[&str])]) -> Picked {
    for (program, args) in commands {
        match std::process::Command::new(program).args(*args).output() {
            Ok(output) if output.status.success() => {
                return parse_picker_output(&output.stdout).map_or(Picked::Cancelled, Picked::Path);
            }
            Ok(output) if output.status.code() == Some(1) => return Picked::Cancelled,
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                eprintln!("sinopia: {program} failed: {}", stderr.trim());
                return Picked::Unavailable;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                eprintln!("sinopia: {program} failed: {error}");
                return Picked::Unavailable;
            }
        }
    }
    Picked::Unavailable
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn pick_folder() -> Picked {
    run_unix_picker(&[
        (
            "zenity",
            &[
                "--file-selection",
                "--directory",
                "--title=Choose Sinopia Library Folder",
            ],
        ),
        (
            "kdialog",
            &[
                "--getexistingdirectory",
                ".",
                "--title",
                "Choose Sinopia Library Folder",
            ],
        ),
    ])
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn pick_book() -> Picked {
    run_unix_picker(&[
        (
            "zenity",
            &[
                "--file-selection",
                "--title=Open a Book",
                "--file-filter=Books (*.epub *.txt) | *.epub *.EPUB *.txt *.TXT",
            ],
        ),
        (
            "kdialog",
            &[
                "--getopenfilename",
                ".",
                "*.epub *.txt | Books (*.epub, *.txt)",
                "--title",
                "Open a Book",
            ],
        ),
    ])
}

#[cfg(not(unix))]
pub fn pick_folder() -> Picked {
    Picked::Unavailable
}

#[cfg(not(unix))]
pub fn pick_book() -> Picked {
    Picked::Unavailable
}

pub fn is_supported_book(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("epub") || ext.eq_ignore_ascii_case("txt"))
}

struct EmptyView;

impl View for EmptyView {
    fn handle(&mut self, _: Input) -> bool {
        false
    }

    fn render(&self, frame: &mut Frame) {
        frame.clear();
    }
}

type Opener<'a> =
    Rc<RefCell<dyn FnMut(&Path, &Frame, u16, Option<BookId>) -> Result<Opened<'a>> + 'a>>;
type FolderPicker<'a> = Rc<RefCell<dyn FnMut() -> Picked + 'a>>;
type BookPicker<'a> = Box<dyn FnMut() -> Picked + 'a>;
type StatsFactory<'a> = Box<dyn FnMut() -> Statistics + 'a>;
type BoxedOpener<'a> =
    Box<dyn FnMut(&Path, &Frame, u16, Option<BookId>) -> Result<Opened<'a>> + 'a>;

enum Mode<'a> {
    Welcome {
        focus: usize,
        message: Option<String>,
    },
    Library(Box<Browser<'a, BoxedOpener<'a>>>),
    Book {
        view: Box<dyn WindowView + 'a>,
        path: Option<PathBuf>,
        book_id: Option<BookId>,
        return_to_welcome: bool,
    },
    Calibration(Card),
}

pub struct Launcher<'a> {
    mode: Mode<'a>,
    #[cfg(target_os = "macos")]
    pending_restore: bool,
    open: Opener<'a>,
    scale_percent: u16,
    state: Option<PathBuf>,
    settings: Option<PathBuf>,
    make_statistics: StatsFactory<'a>,
    pick_folder: FolderPicker<'a>,
    pick_book: BookPicker<'a>,
    window_hidden: bool,
    return_library: Option<PathBuf>,
    #[cfg(feature = "networking")]
    services_config: SessionConfig,
    #[cfg(feature = "networking")]
    handoff: crate::handoff::Handoff,
    #[cfg(feature = "networking")]
    services: Option<ServicesPanel>,
    #[cfg(feature = "networking")]
    progress_dirs: Option<ProgressDirs>,
    fallback: EmptyView,
}

impl<'a> Launcher<'a> {
    pub fn welcome<F>(settings: Option<PathBuf>, open: F) -> Self
    where
        F: FnMut(&Path, &Frame, u16, Option<BookId>) -> Result<Opened<'a>> + 'a,
    {
        #[cfg(feature = "networking")]
        let services_config = SessionConfig::load(settings.clone());
        #[cfg(feature = "networking")]
        let progress_dirs = crate::progress::progress_dirs()
            .map(|(current, previous)| ProgressDirs { current, previous });
        Self {
            mode: Mode::Welcome {
                focus: 0,
                message: None,
            },
            open: Rc::new(RefCell::new(open)),
            scale_percent: 100,
            state: state::directory(),
            settings,
            make_statistics: Box::new(Statistics::local),
            pick_folder: Rc::new(RefCell::new(pick_folder)),
            pick_book: Box::new(pick_book),
            window_hidden: false,
            return_library: None,
            #[cfg(feature = "networking")]
            handoff: {
                let mut handoff = crate::handoff::Handoff::default();
                handoff.resume(&services_config, progress_dirs.as_ref());
                handoff
            },
            #[cfg(feature = "networking")]
            services_config,
            #[cfg(feature = "networking")]
            services: None,
            #[cfg(feature = "networking")]
            progress_dirs,
            #[cfg(target_os = "macos")]
            pending_restore: false,
            fallback: EmptyView,
        }
    }

    pub fn single_book<F>(
        view: Box<dyn WindowView + 'a>,
        path: Option<PathBuf>,
        book_id: Option<BookId>,
        settings: Option<PathBuf>,
        open: F,
    ) -> Self
    where
        F: FnMut(&Path, &Frame, u16, Option<BookId>) -> Result<Opened<'a>> + 'a,
    {
        #[cfg(feature = "networking")]
        let services_config = SessionConfig::load(settings.clone());
        #[cfg(feature = "networking")]
        let progress_dirs = crate::progress::progress_dirs()
            .map(|(current, previous)| ProgressDirs { current, previous });
        let return_library = settings.as_deref().and_then(state::load_library_dir);
        Self {
            mode: Mode::Book {
                view,
                path,
                book_id,
                return_to_welcome: return_library.is_some(),
            },
            open: Rc::new(RefCell::new(open)),
            scale_percent: 100,
            state: state::directory(),
            settings,
            make_statistics: Box::new(Statistics::local),
            pick_folder: Rc::new(RefCell::new(pick_folder)),
            pick_book: Box::new(pick_book),
            window_hidden: false,
            return_library,
            #[cfg(feature = "networking")]
            handoff: {
                let mut handoff = crate::handoff::Handoff::default();
                handoff.resume(&services_config, progress_dirs.as_ref());
                handoff
            },
            #[cfg(feature = "networking")]
            services_config,
            #[cfg(feature = "networking")]
            services: None,
            #[cfg(feature = "networking")]
            progress_dirs,
            #[cfg(target_os = "macos")]
            pending_restore: false,
            fallback: EmptyView,
        }
    }

    #[cfg(all(test, feature = "networking"))]
    pub(crate) fn set_progress_dir(&mut self, current: PathBuf) {
        self.progress_dirs = Some(ProgressDirs {
            current,
            previous: None,
        });
    }

    #[cfg(test)]
    fn with_test_hooks<F, PF, PB, SF>(
        state: Option<PathBuf>,
        settings: Option<PathBuf>,
        open: F,
        pick_folder: PF,
        pick_book: PB,
        make_statistics: SF,
    ) -> Self
    where
        F: FnMut(&Path, &Frame, u16, Option<BookId>) -> Result<Opened<'a>> + 'a,
        PF: FnMut() -> Picked + 'a,
        PB: FnMut() -> Picked + 'a,
        SF: FnMut() -> Statistics + 'a,
    {
        #[cfg(feature = "networking")]
        let services_config = SessionConfig::load(settings.clone());
        Self {
            mode: Mode::Welcome {
                focus: 0,
                message: None,
            },
            open: Rc::new(RefCell::new(open)),
            scale_percent: 100,
            state,
            settings,
            make_statistics: Box::new(make_statistics),
            pick_folder: Rc::new(RefCell::new(pick_folder)),
            pick_book: Box::new(pick_book),
            window_hidden: false,
            return_library: None,
            #[cfg(feature = "networking")]
            services_config,
            #[cfg(feature = "networking")]
            handoff: Default::default(),
            #[cfg(feature = "networking")]
            services: None,
            #[cfg(feature = "networking")]
            progress_dirs: None,
            #[cfg(target_os = "macos")]
            pending_restore: false,
            fallback: EmptyView,
        }
    }

    /// Only an ordinary app launch is eligible. Let AppKit deliver any
    /// explicit Finder open before attempting the saved document.
    #[cfg(target_os = "macos")]
    pub fn launch_session(&mut self) {
        if let Some(dir) = self.settings.as_deref().and_then(state::load_library_dir) {
            self.mode = Mode::Library(self.make_browser(dir));
        }
        self.pending_restore = true;
    }

    fn make_browser(&mut self, dir: PathBuf) -> Box<Browser<'a, BoxedOpener<'a>>> {
        let open = Rc::clone(&self.open);
        let picker = Rc::clone(&self.pick_folder);
        let opener: BoxedOpener<'a> = Box::new(move |path, frame, scale, expected| {
            (open.borrow_mut())(path, frame, scale, expected)
        });
        let mut browser =
            Browser::with_state(dir, self.state.clone(), (self.make_statistics)(), opener);
        #[cfg(feature = "networking")]
        browser.inherit_services(
            self.settings.clone(),
            std::mem::take(&mut self.services_config),
            std::mem::take(&mut self.handoff),
            self.progress_dirs.clone(),
        );
        #[cfg(not(feature = "networking"))]
        browser.set_settings(self.settings.clone());
        browser.set_scale_percent(self.scale_percent);
        browser.set_folder_picker(move || (picker.borrow_mut())());
        Box::new(browser)
    }

    fn set_welcome_message(&mut self, text: impl Into<String>) -> Change {
        if let Mode::Welcome { message, .. } = &mut self.mode {
            *message = Some(text.into());
            Change::Redraw
        } else {
            Change::None
        }
    }

    fn enter_folder(&mut self, dir: PathBuf) -> Change {
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        if !dir.is_dir() {
            return self.set_welcome_message("Choose an existing folder");
        }
        #[cfg(feature = "networking")]
        self.close_services(false);
        self.close_active_book();
        if let Some(settings) = &self.settings
            && let Err(error) = state::save_library_dir(settings, &dir)
        {
            eprintln!("sinopia: could not save library folder: {error}");
        }
        let browser = self.make_browser(dir);
        self.mode = Mode::Library(browser);
        Change::Redraw
    }

    fn enter_book(&mut self, path: &Path, frame: &Frame, expected: Option<BookId>) -> Change {
        if !is_supported_book(path) {
            if expected.is_some() {
                return Change::None;
            }
            return self.set_welcome_message("Drop a folder, EPUB or TXT");
        }
        let return_to_welcome = !matches!(
            self.mode,
            Mode::Book {
                return_to_welcome: false,
                ..
            }
        );
        let opened = (self.open.borrow_mut())(path, frame, self.scale_percent, expected);
        match opened {
            Ok((id, _)) if expected.is_some_and(|key| key != id) => Change::None,
            Ok((id, mut new_view)) => {
                if let Mode::Library(browser) = &mut self.mode {
                    browser.adopt_book(path.to_owned(), id, new_view);
                    return Change::Redraw;
                }
                #[cfg(feature = "networking")]
                self.close_services(false);
                self.close_active_book();
                new_view.lifecycle(Cause::Open);
                crate::library::remember_open(self.state.as_deref(), path, id);
                #[cfg(feature = "networking")]
                self.handoff.open(
                    &self.services_config,
                    self.progress_dirs.as_ref(),
                    path,
                    id,
                    new_view.as_ref(),
                );
                self.mode = Mode::Book {
                    view: new_view,
                    path: Some(path.to_owned()),
                    book_id: Some(id),
                    return_to_welcome,
                };
                Change::Redraw
            }
            Err(_) if expected.is_some() => Change::None,
            Err(error) => {
                eprintln!("sinopia: cannot open {}: {error}", path.display());
                self.set_welcome_message("Cannot open book")
            }
        }
    }

    #[cfg(feature = "networking")]
    fn close_services(&mut self, resume: bool) -> Change {
        if let Some(mut panel) = self.services.take() {
            self.handoff.panel_changed(&panel, &self.services_config);
            self.handoff
                .resume(&self.services_config, self.progress_dirs.as_ref());
            panel.cancel_in_flight();
            if resume
                && !self.window_hidden
                && let Mode::Book { view, .. } = &mut self.mode
            {
                view.lifecycle(Cause::Shown);
            }
            Change::Closed
        } else {
            Change::None
        }
    }

    #[cfg(feature = "networking")]
    fn apply_services_effect(&mut self, effect: ServiceEffect) -> Change {
        if let Some(panel) = &self.services {
            self.handoff.panel_changed(panel, &self.services_config);
        }
        match effect {
            ServiceEffect::None => Change::None,
            ServiceEffect::Redraw => Change::Redraw,
            ServiceEffect::Closed | ServiceEffect::PendingSync => self.close_services(true),
            ServiceEffect::Downloaded { .. } => Change::Redraw,
            ServiceEffect::Restored { book, position } => {
                if let Mode::Book { view, .. } = &mut self.mode
                    && view.restore_position(book, position)
                {
                    view.confirm_restore();
                }
                Change::Redraw
            }
        }
    }

    fn close_active_book(&mut self) {
        if let Mode::Book { view, .. } = &mut self.mode {
            view.lifecycle(Cause::Close);
            #[cfg(feature = "networking")]
            self.handoff.close(&self.services_config, view.as_ref());
        }
    }

    fn activate_welcome(&mut self, row: usize, frame: &Frame) -> Change {
        match row {
            0 => {
                let picked = (self.pick_folder.borrow_mut())();
                match picked {
                    Picked::Path(dir) => self.enter_folder(dir),
                    Picked::Cancelled => self.set_welcome_message("Cancelled — or drop a folder"),
                    Picked::Unavailable => self.set_welcome_message("Drop a folder or book here"),
                }
            }
            1 => match (self.pick_book)() {
                Picked::Path(file) => self.enter_book(&file, frame, None),
                Picked::Cancelled => self.set_welcome_message("Cancelled — or drop a book"),
                Picked::Unavailable => self.set_welcome_message("Drop a book onto the window"),
            },
            2 => {
                self.mode = Mode::Calibration(Card::default());
                Change::Redraw
            }
            _ => Change::None,
        }
    }
}

impl WindowView for Launcher<'_> {
    #[cfg(target_os = "macos")]
    fn accessible_page(&self, frame: &Frame) -> crate::window::accessibility::Page {
        use crate::window::accessibility::Page;
        #[cfg(feature = "networking")]
        if let Some(panel) = &self.services {
            return panel.accessible(&self.services_config);
        }
        match &self.mode {
            Mode::Library(browser) => browser.accessible_page(frame),
            Mode::Book { view, .. } => view.accessible_page(frame),
            Mode::Welcome { focus, message } => {
                let mut page = Page::overlay(
                    "welcome",
                    message.as_deref().unwrap_or("Welcome to Sinopia"),
                );
                for (i, title) in WELCOME_ROWS.iter().enumerate() {
                    page.choice(*title, i, *focus);
                }
                page
            }
            Mode::Calibration(_) => {
                let mut page = Page::overlay("calibration", "Calibration cards");
                page.close();
                page
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn accessible_open(&mut self, index: usize, frame: &Frame) -> Change {
        if !self.menu_open()
            && let Mode::Library(browser) = &mut self.mode
        {
            browser.accessible_open(index, frame)
        } else {
            Change::None
        }
    }

    #[cfg(any(target_os = "macos", test))]
    fn notebook_open(&self) -> bool {
        #[cfg(feature = "networking")]
        if self.services.is_some() {
            return false;
        }
        match &self.mode {
            Mode::Library(v) => v.notebook_open(),
            Mode::Book { view, .. } => view.notebook_open(),
            _ => false,
        }
    }

    #[cfg(target_os = "macos")]
    fn recovery_title(&self, id: BookId) -> Option<&str> {
        if let Mode::Library(v) = &self.mode {
            v.recovery_title(id)
        } else {
            None
        }
    }
    #[cfg(target_os = "macos")]
    fn notes_recovered(&mut self) {
        if let Mode::Library(v) = &mut self.mode {
            v.notes_recovered();
        }
    }
    #[cfg(target_os = "macos")]
    fn take_notebook_export(&mut self) -> bool {
        match &mut self.mode {
            Mode::Library(v) => v.take_notebook_export(),
            Mode::Book { view, .. } => view.take_notebook_export(),
            _ => false,
        }
    }

    #[cfg(any(target_os = "macos", test))]
    fn exporting_notebook(&self) -> bool {
        matches!(&self.mode, Mode::Library(v) if v.exporting_notebook())
    }
    #[cfg(any(target_os = "macos", test))]
    fn start_notebook_export(&mut self, path: &Path) -> std::io::Result<Option<usize>> {
        match &mut self.mode {
            Mode::Library(v) => v.start_notebook_export(path),
            Mode::Book { view, .. } => view.start_notebook_export(path),
            _ => Err(std::io::Error::other("Open the notebook first.")),
        }
    }
    #[cfg(any(target_os = "macos", test))]
    fn notebook_export(&self, file: &mut std::fs::File) -> std::io::Result<usize> {
        match &self.mode {
            Mode::Library(v) => v.notebook_export(file),
            Mode::Book { view, .. } => view.notebook_export(file),
            _ => Err(std::io::Error::other("Open the notebook first.")),
        }
    }

    #[cfg(target_os = "macos")]
    fn welcome_focus(&self) -> Option<usize> {
        match self.mode {
            Mode::Welcome { focus, .. } => Some(focus),
            _ => None,
        }
    }

    #[cfg(target_os = "macos")]
    fn library_folder(&self) -> Option<&Path> {
        match &self.mode {
            Mode::Library(browser) => browser.library_folder(),
            Mode::Book { .. } => self.return_library.as_deref(),
            _ => None,
        }
    }

    #[cfg(target_os = "macos")]
    fn book_name(&self) -> Option<String> {
        match &self.mode {
            Mode::Library(browser) => browser.book_name(),
            Mode::Book { path, view, .. } => view
                .book_name()
                .or_else(|| Some(path.as_ref()?.file_stem()?.to_string_lossy().into_owned())),
            _ => None,
        }
    }

    #[cfg(target_os = "macos")]
    fn native_back(&mut self, frame: &Frame) -> Change {
        if !self.menu_open()
            && let Mode::Book {
                return_to_welcome, ..
            } = &mut self.mode
        {
            *return_to_welcome = true;
        }
        self.command(Command::Back, frame)
    }

    #[cfg(any(target_os = "macos", test))]
    fn reading_status(&self) -> Option<crate::window::ReadingStatus> {
        #[cfg(feature = "networking")]
        if self.services.is_some() {
            return None;
        }
        match &self.mode {
            Mode::Library(browser) => browser.reading_status(),
            Mode::Book { view, .. } => view.reading_status(),
            Mode::Welcome { .. } | Mode::Calibration(_) => None,
        }
    }

    fn edit_sources(
        &mut self,
        edit: crate::library::sources::Edit,
    ) -> std::result::Result<(), &'static str> {
        match &mut self.mode {
            Mode::Library(browser) => browser.edit_sources(edit),
            _ => Err("Open a library first"),
        }
    }

    #[cfg(target_os = "macos")]
    fn library_sources(&self) -> Option<&crate::library::sources::Sources> {
        match &self.mode {
            Mode::Library(browser) => browser.library_sources(),
            _ => None,
        }
    }

    #[cfg(target_os = "macos")]
    fn current_book(&self) -> Option<(&Path, BookId)> {
        match &self.mode {
            Mode::Library(browser) => browser.current_book(),
            Mode::Book {
                path: Some(path),
                book_id: Some(id),
                ..
            } => Some((path, *id)),
            _ => None,
        }
    }

    #[cfg(target_os = "macos")]
    fn book_added(&mut self, path: &Path, id: BookId) -> std::result::Result<(), &'static str> {
        if let Mode::Library(browser) = &mut self.mode {
            return browser.book_added(path, id);
        }
        let root = path.parent().ok_or("Library folder unavailable")?;
        if let Mode::Book {
            return_to_welcome,
            book_id,
            ..
        } = &mut self.mode
        {
            *return_to_welcome = true;
            if *book_id == Some(id) {
                crate::library::remember_open(self.state.as_deref(), path, id);
            }
        }
        self.return_library = Some(root.to_owned());
        if let Some(dir) = &self.settings {
            state::save_library_dir(dir, root)
                .map_err(|_| "Book copied, but the library folder could not be remembered.")?;
        }
        if matches!(self.mode, Mode::Welcome { .. }) {
            self.enter_folder(root.to_owned());
        }
        Ok(())
    }

    fn layout_shelf(&mut self, frame: &Frame, scale: u16) {
        if let Mode::Library(view) = &mut self.mode {
            view.layout_shelf(frame, scale);
        }
    }
    fn paint_color(
        &self,
        frame: &Frame,
        output: &mut [u32],
        stride: usize,
        viewport: (usize, usize, usize, usize),
    ) {
        #[cfg(feature = "networking")]
        if self.services.is_some() {
            return;
        }
        match &self.mode {
            Mode::Library(view) => view.paint_color(frame, output, stride, viewport),
            Mode::Book { view, .. } => view.paint_color(frame, output, stride, viewport),
            _ => {}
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
        #[cfg(feature = "networking")]
        if let Some(panel) = &self.services {
            return panel.paint(
                &self.services_config,
                pixels,
                width,
                self.scale_percent,
                paper,
                ink,
            );
        }
        match &self.mode {
            Mode::Library(view) => view.paint_window(pixels, width, paper, ink, page),
            Mode::Book { view, .. } => view.paint_window(pixels, width, paper, ink, page),
            _ => InputSpace::Page,
        }
    }
    fn content(&self) -> &dyn View {
        match &self.mode {
            Mode::Welcome { .. } => &self.fallback,
            Mode::Library(browser) => browser.content(),
            Mode::Book { view, .. } => view.content(),
            Mode::Calibration(card) => card,
        }
    }

    fn resize(&mut self, frame: &Frame, scale_percent: u16) -> bool {
        match &mut self.mode {
            Mode::Welcome { .. } => {
                if frame.width().min(frame.height()) < 160 {
                    return false;
                }
                self.scale_percent = scale_percent;
                true
            }
            Mode::Library(browser) => {
                let ok = browser.resize(frame, scale_percent);
                if ok {
                    self.scale_percent = scale_percent;
                }
                ok
            }
            Mode::Book { view, .. } => {
                let ok = view.resize(frame, scale_percent);
                if ok {
                    self.scale_percent = scale_percent;
                }
                #[cfg(feature = "networking")]
                if !ok && self.services.is_some() && frame.width().min(frame.height()) >= 160 {
                    self.scale_percent = scale_percent;
                    return true;
                }
                ok
            }
            Mode::Calibration(_) => false,
        }
    }

    fn draw(&self, frame: &mut Frame) {
        match &self.mode {
            Mode::Welcome { focus, message } => {
                frame.clear();
                let heading = message.as_deref().unwrap_or("Sinopia (or drop file)");
                if let Err(error) = draw_list(frame, DEFAULT_FONT, heading, &WELCOME_ROWS, *focus) {
                    eprintln!("sinopia: cannot draw launcher: {error}");
                }
            }
            Mode::Library(browser) => browser.draw(frame),
            Mode::Book { view, .. } => view.draw(frame),
            Mode::Calibration(card) => card.draw(frame),
        }
        #[cfg(feature = "networking")]
        if let Some(panel) = &self.services {
            panel.draw(frame, &self.services_config);
        }
    }

    fn service_title(&self) -> Option<String> {
        #[cfg(feature = "networking")]
        if let Some(panel) = &self.services {
            return Some(panel.title(&self.services_config));
        }
        match &self.mode {
            Mode::Library(browser) => browser.service_title(),
            Mode::Book { view, .. } => view.service_title(),
            Mode::Welcome { .. } | Mode::Calibration(_) => None,
        }
    }

    fn library_title(&self) -> Option<String> {
        match &self.mode {
            Mode::Welcome { message, .. } => Some(match message {
                Some(msg) => {
                    format!(
                        "Sinopia  •  {msg}  •  Drop a folder or book  •  ↑ ↓ select  •  Enter open"
                    )
                }
                None => {
                    "Sinopia  •  Drop a folder or book  •  ↑ ↓ select  •  Enter open  •  Esc quit"
                        .into()
                }
            }),
            Mode::Library(browser) => browser.library_title(),
            Mode::Book { view, .. } => view.library_title(),
            Mode::Calibration(_) => None,
        }
    }

    fn statistics_title(&self) -> Option<String> {
        match &self.mode {
            Mode::Library(browser) => browser.statistics_title(),
            Mode::Book { view, .. } => view.statistics_title(),
            Mode::Welcome { .. } | Mode::Calibration(_) => None,
        }
    }

    fn dictionary_title(&self) -> Option<String> {
        match &self.mode {
            Mode::Library(browser) => browser.dictionary_title(),
            Mode::Book { view, .. } => view.dictionary_title(),
            Mode::Welcome { .. } | Mode::Calibration(_) => None,
        }
    }

    fn contents_title(&self) -> Option<String> {
        match &self.mode {
            Mode::Library(browser) => browser.contents_title(),
            Mode::Book { view, .. } => view.contents_title(),
            Mode::Welcome { .. } | Mode::Calibration(_) => None,
        }
    }

    fn menu_open(&self) -> bool {
        #[cfg(feature = "networking")]
        if self.services.is_some() {
            return true;
        }
        match &self.mode {
            Mode::Library(browser) => browser.menu_open(),
            Mode::Book { view, .. } => view.menu_open(),
            Mode::Welcome { .. } | Mode::Calibration(_) => false,
        }
    }

    fn prepare_leave(&mut self, why: crate::window::Departure) -> bool {
        match &mut self.mode {
            Mode::Library(v) => v.prepare_leave(why),
            Mode::Book { view, .. } => view.prepare_leave(why),
            _ => true,
        }
    }
    fn take_departure(&mut self) -> Option<crate::window::Departure> {
        match &mut self.mode {
            Mode::Library(v) => v.take_departure(),
            Mode::Book { view, .. } => view.take_departure(),
            _ => None,
        }
    }
    fn cancel_leave(&mut self) {
        match &mut self.mode {
            Mode::Library(v) => v.cancel_leave(),
            Mode::Book { view, .. } => view.cancel_leave(),
            _ => {}
        }
    }
    fn reader_tools(&self) -> crate::window::ReaderTools {
        #[cfg(feature = "networking")]
        if self.services.is_some() {
            return Default::default();
        }
        match &self.mode {
            Mode::Library(browser) => browser.reader_tools(),
            Mode::Book { view, .. } => view.reader_tools(),
            _ => Default::default(),
        }
    }

    fn search_focused(&self) -> bool {
        #[cfg(feature = "networking")]
        if let Some(panel) = &self.services {
            return panel.text_input_focused();
        }
        match &self.mode {
            Mode::Library(browser) => browser.search_focused(),
            Mode::Book { view, .. } => view.search_focused(),
            Mode::Welcome { .. } | Mode::Calibration(_) => false,
        }
    }

    fn search_key(&mut self, key: &Key, frame: &Frame) -> Change {
        #[cfg(feature = "networking")]
        if let Some(panel) = &mut self.services {
            let effect = panel.text_key(key, &mut self.services_config);
            return self.apply_services_effect(effect);
        }
        match &mut self.mode {
            Mode::Library(browser) => browser.search_key(key, frame),
            Mode::Book { view, .. } => view.search_key(key, frame),
            Mode::Welcome { .. } | Mode::Calibration(_) => Change::None,
        }
    }

    fn paste_text(&mut self, text: &str, frame: &Frame) -> Change {
        #[cfg(feature = "networking")]
        if let Some(panel) = &mut self.services {
            let effect = panel.paste_text(text);
            return self.apply_services_effect(effect);
        }
        match &mut self.mode {
            Mode::Library(browser) => browser.paste_text(text, frame),
            Mode::Book { view, .. } => view.paste_text(text, frame),
            Mode::Welcome { .. } | Mode::Calibration(_) => Change::None,
        }
    }

    #[cfg(feature = "networking")]
    fn handoff(&mut self) -> Option<&mut crate::handoff::Handoff> {
        match &mut self.mode {
            Mode::Library(browser) => browser.handoff(),
            _ => Some(&mut self.handoff),
        }
    }

    #[cfg(feature = "networking")]
    fn sync_status(&self) -> Option<crate::handoff::Status> {
        match &self.mode {
            Mode::Library(browser) => browser.sync_status(),
            Mode::Book { view, .. } => self.handoff.status(Some(view.as_ref())),
            _ => self.handoff.status(None),
        }
    }

    fn watch_library(&mut self, now: std::time::Instant) -> Option<std::time::Instant> {
        match &mut self.mode {
            Mode::Library(browser) => browser.watch_library(now),
            _ => None,
        }
    }

    fn pending_work(&self) -> bool {
        #[cfg(feature = "networking")]
        if let Some(panel) = &self.services {
            return panel.pending_work();
        }
        #[cfg(feature = "networking")]
        if !self.window_hidden && !self.menu_open() && self.handoff.pending() {
            return true;
        }
        match &self.mode {
            Mode::Library(browser) => browser.pending_work(),
            Mode::Book { view, .. } => view.pending_work(),
            Mode::Welcome { .. } | Mode::Calibration(_) => false,
        }
    }

    fn advance(&mut self) -> bool {
        #[cfg(feature = "networking")]
        if let Some(panel) = &mut self.services {
            let effect = panel.advance(&mut self.services_config);
            return self.apply_services_effect(effect) != Change::None;
        }
        #[cfg(feature = "networking")]
        if !self.window_hidden {
            let reader = match &mut self.mode {
                Mode::Book { view, .. } => Some(view.as_mut()),
                _ => None,
            };
            if self.handoff.poll(&self.services_config, reader) {
                return true;
            }
        }
        match &mut self.mode {
            Mode::Library(browser) => browser.advance(),
            Mode::Book { view, .. } => view.advance(),
            Mode::Welcome { .. } | Mode::Calibration(_) => false,
        }
    }

    fn advance_with_frame(&mut self, frame: &Frame) -> bool {
        #[cfg(feature = "networking")]
        if self.services.is_some() || self.handoff.pending() {
            return self.advance();
        }
        match &mut self.mode {
            Mode::Library(browser) => browser.advance_with_frame(frame),
            Mode::Book { view, .. } => view.advance_with_frame(frame),
            Mode::Welcome { .. } | Mode::Calibration(_) => false,
        }
    }

    fn toggle_statistics(&mut self) -> Change {
        #[cfg(feature = "networking")]
        if self.services.is_some() {
            return Change::None;
        }
        match &mut self.mode {
            Mode::Library(browser) => browser.toggle_statistics(),
            Mode::Book { view, .. } => view.toggle_statistics(),
            Mode::Welcome { .. } | Mode::Calibration(_) => Change::None,
        }
    }

    fn shortcut(&mut self, key: Shortcut, frame: &Frame) -> Change {
        #[cfg(feature = "networking")]
        if let Some(panel) = &self.services {
            return match (key, panel.entry()) {
                (Shortcut::Opds, ServiceEntry::Opds) | (Shortcut::Sync, ServiceEntry::Sync) => {
                    self.close_services(true)
                }
                _ => Change::None,
            };
        }
        match &mut self.mode {
            Mode::Library(browser) => browser.shortcut(key, frame),
            Mode::Book {
                view,
                path,
                book_id,
                ..
            } => {
                #[cfg(feature = "networking")]
                if key == Shortcut::Sync && view.reader_tools().unsaved {
                    return view.shortcut(Shortcut::Rescan, frame);
                }
                #[cfg(feature = "networking")]
                if key == Shortcut::Sync
                    && !view.menu_open()
                    && let Some(book_path) = path
                    && book_path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
                {
                    let has_save = book_id
                        .zip(self.progress_dirs.as_ref())
                        .is_some_and(|(id, dirs)| dirs.has_saved_book(id));
                    let title = book_path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    let ctx = ServiceContext {
                        library_dir: None,
                        active_book: Some(SyncCandidate {
                            expected_id: *book_id,
                            path: book_path.clone(),
                            title,
                            has_save,
                        }),
                        library_epubs: Vec::new(),
                        progress_dirs: self.progress_dirs.clone(),
                    };
                    if !self.window_hidden {
                        view.lifecycle(Cause::Hidden);
                    }
                    let mut panel = ServicesPanel::open_sync(ctx, &self.services_config);
                    if let Some(status) = self.handoff.status(Some(view.as_ref())) {
                        panel.set_sync_status(status.label());
                    }
                    self.services = Some(panel);
                    return Change::Opened;
                }
                let _ = (path, book_id);
                view.shortcut(key, frame)
            }
            Mode::Welcome { .. } | Mode::Calibration(_) => Change::None,
        }
    }

    fn lifecycle(&mut self, cause: Cause) {
        if cause == Cause::Hidden {
            self.window_hidden = true;
        } else if cause == Cause::Shown {
            self.window_hidden = false;
        }
        #[cfg(feature = "networking")]
        if let Some(panel) = &mut self.services {
            if cause == Cause::Close {
                panel.cancel_in_flight();
            }
            if matches!(cause, Cause::Hidden | Cause::Shown) {
                return;
            }
        }
        match &mut self.mode {
            Mode::Library(browser) => browser.lifecycle(cause),
            Mode::Book {
                view,
                path,
                book_id,
                ..
            } => {
                view.lifecycle(cause);
                #[cfg(feature = "networking")]
                if cause == Cause::Close {
                    self.handoff.close(&self.services_config, view.as_ref());
                } else if cause == Cause::Open
                    && let (Some(path), Some(id)) = (path.as_ref(), *book_id)
                {
                    self.handoff.open(
                        &self.services_config,
                        self.progress_dirs.as_ref(),
                        path,
                        id,
                        view.as_ref(),
                    );
                }
                let _ = (path, book_id);
            }
            Mode::Welcome { .. } | Mode::Calibration(_) => {}
        }
    }

    fn command(&mut self, command: Command, frame: &Frame) -> Change {
        #[cfg(feature = "networking")]
        if let Some(panel) = &mut self.services {
            let effect = panel.command(command, &mut self.services_config);
            return self.apply_services_effect(effect);
        }
        match &mut self.mode {
            Mode::Welcome { focus, message } => match command {
                Command::Up | Command::Down => {
                    let next = move_focus(*focus, WELCOME_ROWS.len(), command);
                    if next == *focus {
                        return Change::None;
                    }
                    *focus = next;
                    *message = None;
                    Change::Redraw
                }
                Command::Select => {
                    let row = *focus;
                    self.activate_welcome(row, frame)
                }
                Command::Back => Change::Exit,
                _ => Change::None,
            },
            Mode::Library(browser) => browser.command(command, frame),
            Mode::Book {
                view,
                return_to_welcome,
                ..
            } => {
                let change = view.command(command, frame);
                if change == Change::Exit && *return_to_welcome {
                    if let Some(dir) = self.return_library.take().filter(|d| d.is_dir()) {
                        return self.enter_folder(dir);
                    }
                    self.close_active_book();
                    self.mode = Mode::Welcome {
                        focus: 1,
                        message: None,
                    };
                    Change::Redraw
                } else {
                    change
                }
            }
            Mode::Calibration(card) => {
                let change = card.command(command, frame);
                if change == Change::Exit {
                    self.mode = Mode::Welcome {
                        focus: 2,
                        message: None,
                    };
                    Change::Redraw
                } else {
                    change
                }
            }
        }
    }

    fn touch(&mut self, gesture: Gesture, frame: &Frame) -> Change {
        #[cfg(feature = "networking")]
        if let Some(panel) = &mut self.services {
            let effect = panel.touch(gesture, frame, &mut self.services_config);
            return self.apply_services_effect(effect);
        }
        match &mut self.mode {
            Mode::Welcome { focus, .. } => match gesture {
                Gesture::Tap(x, y) => {
                    let Some(row) = touch::list_row(frame, WELCOME_ROWS.len(), x, y) else {
                        return Change::None;
                    };
                    *focus = row;
                    self.activate_welcome(row, frame)
                }
                _ => Change::None,
            },
            Mode::Library(browser) => browser.touch(gesture, frame),
            Mode::Book {
                view,
                return_to_welcome,
                ..
            } => {
                let change = view.touch(gesture, frame);
                if change == Change::Exit && *return_to_welcome {
                    if let Some(dir) = self.return_library.take().filter(|d| d.is_dir()) {
                        return self.enter_folder(dir);
                    }
                    self.close_active_book();
                    self.mode = Mode::Welcome {
                        focus: 1,
                        message: None,
                    };
                    Change::Redraw
                } else {
                    change
                }
            }
            Mode::Calibration(card) => card.touch(gesture, frame),
        }
    }

    #[cfg(target_os = "macos")]
    fn reopen_last(&mut self, frame: &Frame) -> Change {
        if !std::mem::take(&mut self.pending_restore)
            || self.menu_open()
            || self.current_book().is_some()
            || !matches!(self.mode, Mode::Welcome { .. } | Mode::Library(_))
        {
            return Change::None;
        }
        let Some((path, id)) = resume::last(self.settings.as_deref()) else {
            return Change::None;
        };
        self.enter_book(&path, frame, Some(id))
    }

    fn open_path(&mut self, path: PathBuf, frame: &Frame) -> Change {
        #[cfg(target_os = "macos")]
        {
            self.pending_restore = false;
        }
        if !self.prepare_leave(crate::window::Departure::Open(path.clone())) {
            return Change::Opened;
        }
        if let Mode::Library(browser) = &mut self.mode {
            return browser.open_path(path, frame);
        }
        if path.is_dir() {
            self.enter_folder(path)
        } else {
            self.enter_book(&path, frame, None)
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "macos")]
    mod relaunch;

    use super::*;
    use crate::{library::reader::Options, typography::Typography};
    use sinopia_core::{EpubLimits, controls::Command::*};
    use sinopia_storage::FileProgressStore;
    use std::{
        cell::Cell,
        collections::VecDeque,
        env,
        sync::atomic::{AtomicUsize, Ordering},
    };

    const EPUB: &[u8] = include_bytes!("../tests/fixtures/the-tide-clock.epub");
    const TEXT: &[u8] = include_bytes!("../tests/fixtures/the-tide-clock.txt");

    struct TempEnv {
        root: PathBuf,
        typography: Typography,
    }

    impl TempEnv {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = env::temp_dir().join(format!(
                "sinopia-launcher-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            let typography = Typography::load(
                &Frame::new(480, 800, 384_000).unwrap(),
                24,
                Default::default(),
                Some(root.join("settings")),
            )
            .unwrap();
            Self { root, typography }
        }

        fn settings(&self) -> PathBuf {
            self.root.join("settings")
        }

        fn state(&self) -> PathBuf {
            self.root.join("state")
        }

        fn progress(&self) -> PathBuf {
            self.root.join("progress")
        }

        fn stats(&self) -> PathBuf {
            self.root.join("statistics")
        }

        fn opener<'a>(
            &'a self,
        ) -> impl FnMut(&Path, &Frame, u16, Option<BookId>) -> Result<Opened<'a>> + 'a {
            let progress = self.progress();
            let stats = self.stats();
            move |path: &Path, frame: &Frame, scale: u16, expected| {
                Options {
                    typography: &self.typography,
                    limits: EpubLimits::default(),
                }
                .open_edition(
                    (path, expected),
                    frame,
                    scale,
                    Some(FileProgressStore::new(&progress)),
                    || None,
                    Statistics::new(Some(stats.clone())),
                )
            }
        }
    }

    impl Drop for TempEnv {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn first_add_from_welcome_returns_to_the_selected_library_and_remembers_it() {
        let env = TempEnv::new();
        let frame = Frame::new(480, 800, 384_000).unwrap();
        let root = env.root.join("Books");
        fs::create_dir(&root).unwrap();
        let path = env.root.join("Downloads.epub");
        fs::write(&path, EPUB).unwrap();
        let mut launcher = Launcher::with_test_hooks(
            Some(env.state()),
            Some(env.settings()),
            env.opener(),
            || Picked::Cancelled,
            || Picked::Cancelled,
            || Statistics::new(Some(env.stats())),
        );
        launcher.open_path(path.clone(), &frame);
        let (_, id) = launcher.current_book().unwrap();
        assert!(launcher.library_folder().is_none());
        let copy = crate::library::import::copy_book(&path, id, &root).unwrap();
        launcher.book_added(&copy, id).unwrap();
        assert_eq!(launcher.current_book(), Some((path.as_path(), id)));
        assert_eq!(state::load_library_dir(&env.settings()), Some(root.clone()));
        assert_eq!(launcher.native_back(&frame), Change::Redraw);
        while launcher.advance() {}
        assert_eq!(launcher.library_folder(), Some(root.as_path()));
        assert!(launcher.current_book().is_none());
        launcher.command(Select, &frame);
        assert_eq!(launcher.current_book(), Some((copy.as_path(), id)));
    }

    #[test]
    fn parse_picker_output_strips_newlines_and_trailing_slashes() {
        assert_eq!(
            parse_picker_output(b"/Users/reader/Books/\n"),
            Some(PathBuf::from("/Users/reader/Books"))
        );
        assert_eq!(
            parse_picker_output(b"/Users/reader/My Books/story.epub\r\n"),
            Some(PathBuf::from("/Users/reader/My Books/story.epub"))
        );
        assert_eq!(parse_picker_output(b"/\n"), Some(PathBuf::from("/")));
        assert_eq!(parse_picker_output(b"///\n"), Some(PathBuf::from("/")));
        assert_eq!(parse_picker_output(b"\n"), None);
        assert_eq!(parse_picker_output(b"/a\n/b\n"), None);
        assert_eq!(parse_picker_output(b"/a\0b\n"), None);
        assert_eq!(parse_picker_output(&[0xff, 0xfe]), None);
    }

    #[test]
    fn welcome_navigation_calibration_and_picker_feedback() {
        let env = TempEnv::new();
        let mut frame = Frame::new(480, 800, 384_000).unwrap();
        let mut folder_picks = VecDeque::from([Picked::Cancelled, Picked::Unavailable]);
        let mut book_picks = VecDeque::from([Picked::Unavailable]);
        let stats = env.stats();
        let mut launcher = Launcher::with_test_hooks(
            Some(env.state()),
            Some(env.settings()),
            env.opener(),
            move || folder_picks.pop_front().unwrap_or(Picked::Cancelled),
            move || book_picks.pop_front().unwrap_or(Picked::Cancelled),
            move || Statistics::new(Some(stats.clone())),
        );

        launcher.draw(&mut frame);
        assert!(frame.pixels().iter().any(|&p| p != 255));
        assert!(launcher.library_title().unwrap().contains("Drop a folder"));
        assert_eq!(launcher.command(Up, &frame), Change::None);

        // Cancelled and unavailable folder picks show clean in-app hints.
        assert_eq!(launcher.command(Select, &frame), Change::Redraw);
        assert!(launcher.library_title().unwrap().contains("Cancelled"));
        assert_eq!(launcher.command(Select, &frame), Change::Redraw);
        assert!(launcher.library_title().unwrap().contains("Drop a folder"));

        // Move to "Open a book…", hit unavailable picker hint.
        assert_eq!(launcher.command(Down, &frame), Change::Redraw);
        assert_eq!(launcher.command(Select, &frame), Change::Redraw);
        assert!(launcher.library_title().unwrap().contains("Drop a book"));

        // Move to "Calibration cards", open, turn card, Esc returns to welcome.
        assert_eq!(launcher.command(Down, &frame), Change::Redraw);
        assert_eq!(launcher.command(Down, &frame), Change::None);
        assert_eq!(launcher.command(Select, &frame), Change::Redraw);
        assert!(launcher.library_title().is_none());
        assert_eq!(launcher.command(Right, &frame), Change::Redraw);
        assert_eq!(launcher.command(Back, &frame), Change::Redraw);
        assert!(launcher.library_title().unwrap().contains("Sinopia"));

        // Esc from Welcome exits cleanly.
        assert_eq!(launcher.command(Back, &frame), Change::Exit);
    }

    #[test]
    fn picking_folder_and_book_updates_remembered_library_selectively() {
        let env = TempEnv::new();
        let books_dir = env.root.join("my-library");
        fs::create_dir(&books_dir).unwrap();
        let epub = books_dir.join("story.epub");
        fs::write(&epub, EPUB).unwrap();
        let loose_txt = env.root.join("loose.txt");
        fs::write(&loose_txt, TEXT).unwrap();

        let mut frame = Frame::new(480, 800, 384_000).unwrap();
        let mut folder_picks = VecDeque::from([Picked::Path(books_dir.clone())]);
        let mut book_picks = VecDeque::from([Picked::Path(loose_txt.clone())]);
        let stats = env.stats();
        let mut launcher = Launcher::with_test_hooks(
            Some(env.state()),
            Some(env.settings()),
            env.opener(),
            move || folder_picks.pop_front().unwrap_or(Picked::Cancelled),
            move || book_picks.pop_front().unwrap_or(Picked::Cancelled),
            move || Statistics::new(Some(stats.clone())),
        );

        // Open a book from Welcome: must NOT save a library folder.
        assert!(launcher.reading_status().is_none());
        assert_eq!(launcher.command(Down, &frame), Change::Redraw);
        assert_eq!(launcher.command(Select, &frame), Change::Redraw);
        assert!(state::load_library_dir(&env.settings()).is_none());
        assert_eq!(launcher.content().page_number(), Some(1));
        assert_eq!(launcher.command(Right, &frame), Change::Turned);
        assert_eq!(launcher.reading_status().unwrap().page, 2);

        // Esc returns from book to Welcome and closes the session.
        assert_eq!(launcher.command(Back, &frame), Change::Redraw);
        assert!(launcher.library_title().unwrap().contains("Sinopia"));

        // Now tap "Open Library folder…" (row 0 in 3-row draw_list on 480x800).
        // unit = 24, height = (6+4)*24 = 240, top = 280, first = 280+72 = 352; row 0 = 352..400.
        assert_eq!(
            launcher.touch(Gesture::Tap(240, 376), &frame),
            Change::Redraw
        );
        assert_eq!(
            state::load_library_dir(&env.settings()),
            Some(books_dir.clone())
        );
        while launcher.advance() {}
        assert!(launcher.library_title().unwrap().contains("The Tide Clock"));
        assert!(launcher.reading_status().is_none());
        launcher.draw(&mut frame);
        assert!(frame.pixels().iter().any(|&p| p != 255));

        assert_eq!(launcher.command(Select, &frame), Change::Redraw);
        assert_eq!(launcher.reading_status().unwrap().chapter_number, Some(1));
        #[cfg(feature = "networking")]
        {
            assert_eq!(launcher.shortcut(Shortcut::Sync, &frame), Change::Opened);
            assert!(launcher.reading_status().is_none());
            assert_eq!(launcher.shortcut(Shortcut::Sync, &frame), Change::Closed);
            assert_eq!(launcher.reading_status().unwrap().page, 1);
        }
    }

    #[test]
    fn dropping_book_and_folder_closes_prior_session_cleanly() {
        let env = TempEnv::new();
        let dir_a = env.root.join("folder-a");
        let dir_b = env.root.join("folder-b");
        fs::create_dir(&dir_a).unwrap();
        fs::create_dir(&dir_b).unwrap();
        let book_a = dir_a.join("a.txt");
        let book_b = dir_b.join("b.epub");
        let unsupported = env.root.join("image.png");
        fs::write(&book_a, TEXT).unwrap();
        fs::write(&book_b, EPUB).unwrap();
        fs::write(&unsupported, b"PNG").unwrap();

        let events = Rc::new(RefCell::new(Vec::<(String, Cause)>::new()));
        struct SpyView {
            name: String,
            events: Rc<RefCell<Vec<(String, Cause)>>>,
        }
        impl WindowView for SpyView {
            fn content(&self) -> &dyn View {
                &Card::Cover
            }
            fn command(&mut self, command: Command, _: &Frame) -> Change {
                if command == Command::Back {
                    Change::Exit
                } else {
                    Change::None
                }
            }
            fn lifecycle(&mut self, cause: Cause) {
                self.events.borrow_mut().push((self.name.clone(), cause));
            }
        }

        let count = Rc::new(Cell::new(0u64));
        let spy_events = Rc::clone(&events);
        let spy_count = Rc::clone(&count);
        let stats = env.stats();
        let mut launcher = Launcher::with_test_hooks(
            Some(env.state()),
            Some(env.settings()),
            move |path: &Path, _: &Frame, _: u16, _| {
                let n = spy_count.get() + 1;
                spy_count.set(n);
                let id = sinopia_core::BookId::from_key(&format!("{n:016x}")).unwrap();
                Ok((
                    id,
                    Box::new(SpyView {
                        name: path.file_name().unwrap().to_string_lossy().into_owned(),
                        events: Rc::clone(&spy_events),
                    }) as Box<dyn WindowView>,
                ))
            },
            || Picked::Cancelled,
            || Picked::Cancelled,
            move || Statistics::new(Some(stats.clone())),
        );
        let frame = Frame::new(480, 800, 384_000).unwrap();

        // Unsupported file on Welcome shows hint and opens nothing.
        assert_eq!(
            launcher.open_path(unsupported.clone(), &frame),
            Change::Redraw
        );
        assert!(events.borrow().is_empty());

        // Drop book A -> opens A, does NOT overwrite library-v1.
        assert_eq!(launcher.open_path(book_a.clone(), &frame), Change::Redraw);
        assert_eq!(*events.borrow(), vec![("a.txt".into(), Cause::Open)]);
        assert!(state::load_library_dir(&env.settings()).is_none());

        // Dropping unsupported file while reading keeps A open!
        assert_eq!(launcher.open_path(unsupported, &frame), Change::None);
        assert_eq!(events.borrow().len(), 1);

        // Drop book B -> closes A before opening B!
        assert_eq!(launcher.open_path(book_b.clone(), &frame), Change::Redraw);
        assert_eq!(
            *events.borrow(),
            vec![
                ("a.txt".into(), Cause::Open),
                ("a.txt".into(), Cause::Close),
                ("b.epub".into(), Cause::Open),
            ]
        );

        // Drop folder A -> closes B, switches to Library(dir_a), and saves library-v1!
        assert_eq!(launcher.open_path(dir_a.clone(), &frame), Change::Redraw);
        assert_eq!(
            *events.borrow(),
            vec![
                ("a.txt".into(), Cause::Open),
                ("a.txt".into(), Cause::Close),
                ("b.epub".into(), Cause::Open),
                ("b.epub".into(), Cause::Close),
            ]
        );
        assert_eq!(state::load_library_dir(&env.settings()), Some(dir_a));

        // While inside Library, open book A via drop, then drop folder B -> closes A and saves dir_b!
        assert_eq!(launcher.open_path(book_a, &frame), Change::Redraw);
        assert_eq!(launcher.open_path(dir_b.clone(), &frame), Change::Redraw);
        assert_eq!(state::load_library_dir(&env.settings()), Some(dir_b));
        assert_eq!(
            events.borrow().last(),
            Some(&("a.txt".into(), Cause::Close))
        );
    }

    #[test]
    fn launcher_resize_tracks_hidpi_scale_across_welcome_book_library_and_card() {
        let env = TempEnv::new();
        let books_dir = env.root.join("hidpi-books");
        fs::create_dir(&books_dir).unwrap();
        let epub = books_dir.join("story.epub");
        fs::write(&epub, EPUB).unwrap();

        let opened_scales = Rc::new(RefCell::new(Vec::<u16>::new()));
        let record_scales = Rc::clone(&opened_scales);
        let mut inner_opener = env.opener();
        let stats = env.stats();
        let mut launcher = Launcher::with_test_hooks(
            Some(env.state()),
            Some(env.settings()),
            move |path: &Path, frame: &Frame, scale: u16, expected| {
                record_scales.borrow_mut().push(scale);
                inner_opener(path, frame, scale, expected)
            },
            || Picked::Cancelled,
            || Picked::Cancelled,
            move || Statistics::new(Some(stats.clone())),
        );

        // Tiny frames (< 160 px) are rejected on Welcome without changing scale.
        let tiny = Frame::new(150, 400, 150 * 400).unwrap();
        assert!(!launcher.resize(&tiny, 200));
        assert_eq!(launcher.scale_percent, 100);

        // Resizing Welcome to 200% HiDPI updates scale_percent.
        let mut retina = Frame::new(1280, 1720, 1280 * 1720).unwrap();
        assert!(launcher.resize(&retina, 200));
        assert_eq!(launcher.scale_percent, 200);
        launcher.draw(&mut retina);

        // Dropping a book from Welcome opens it at 200% scale, and TOC title forwards cleanly.
        assert_eq!(launcher.open_path(epub.clone(), &retina), Change::Redraw);
        assert_eq!(*opened_scales.borrow(), vec![200]);
        assert_eq!(
            launcher.shortcut(Shortcut::Contents, &retina),
            Change::Opened
        );
        assert!(
            launcher
                .contents_title()
                .is_some_and(|title| title.starts_with("Contents"))
        );
        assert_eq!(launcher.command(Back, &retina), Change::Closed);
        assert!(launcher.contents_title().is_none());

        // Returning to Welcome and opening Calibration: Card does not fluid-resize.
        assert_eq!(launcher.command(Back, &retina), Change::Redraw);
        assert_eq!(launcher.command(Down, &retina), Change::Redraw);
        assert_eq!(launcher.command(Select, &retina), Change::Redraw);
        assert!(!launcher.resize(&retina, 150));

        // Dropping a folder transitions to Library carrying the 200% scale,
        // and opening a book from that Library uses 200% scale.
        assert_eq!(launcher.open_path(books_dir, &retina), Change::Redraw);
        while launcher.advance() {}
        assert_eq!(launcher.command(Select, &retina), Change::Redraw);
        assert_eq!(*opened_scales.borrow(), vec![200, 200]);

        // Resizing the open book inside Library to 150% updates both Library and Launcher scale.
        let scaled_150 = Frame::new(1200, 900, 1200 * 900).unwrap();
        assert!(launcher.resize(&scaled_150, 150));
        assert_eq!(launcher.scale_percent, 150);
    }
}
