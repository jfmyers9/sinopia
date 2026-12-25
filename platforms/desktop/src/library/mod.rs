//! Directory mode keeps the catalog alive while the existing desktop reader
//! owns input. Both views share the window, frame and event loop.
mod actions;
mod catalog;
mod marks;
mod overview;
pub mod reader;
mod recent;
mod render;
mod search;
pub(crate) mod state;

use self::{
    actions::{Action, Actions},
    catalog::Catalog,
    marks::Mark,
    overview::AllBooks,
};
use crate::{
    Result,
    launcher::{self, Picked},
    progress::statistics::Statistics,
    typography,
    window::{Shortcut, WindowView},
};
use sinopia_core::{
    BookId, Frame, Input, View,
    controls::{Cause, Change, Command},
    touch::{self, Direction, Gesture},
};
use sinopia_reader::app::{self, Intent, Return, Route, Selection, Surface};
use sinopia_storage::library::Availability;
use std::path::{Path, PathBuf};
use winit::keyboard::{Key, NamedKey};

pub type Opened<'a> = (BookId, Box<dyn WindowView + 'a>);

const CANNOT_OPEN: &str = "Cannot open. R to rescan";

pub struct Browser<'a, F> {
    catalog: Catalog,
    state: Option<PathBuf>,
    settings: Option<PathBuf>,
    statistics: Statistics,
    overview: Option<AllBooks>,
    actions: Option<Actions>,
    reader: Option<Box<dyn WindowView + 'a>>,
    scale_percent: u16,
    open: F,
    pick_folder: Box<dyn FnMut() -> Picked + 'a>,
}

impl<'a, F: FnMut(&Path, &Frame, u16) -> Result<Opened<'a>>> Browser<'a, F> {
    pub fn new(root: PathBuf, open: F) -> Self {
        let mut browser = Self::with_state(root, state::directory(), Statistics::local(), open);
        browser.settings = typography::settings_dir();
        browser
    }

    pub(crate) fn with_state(
        root: PathBuf,
        state: Option<PathBuf>,
        statistics: Statistics,
        open: F,
    ) -> Self {
        Self {
            catalog: Catalog::new(root, state.clone()),
            state,
            settings: None,
            statistics,
            overview: None,
            actions: None,
            reader: None,
            scale_percent: 100,
            open,
            pick_folder: Box::new(launcher::pick_folder),
        }
    }

    pub(crate) fn set_settings(&mut self, settings: Option<PathBuf>) {
        self.settings = settings;
    }

    pub(crate) fn set_folder_picker(&mut self, picker: impl FnMut() -> Picked + 'a) {
        self.pick_folder = Box::new(picker);
    }

    pub(crate) fn set_scale_percent(&mut self, scale_percent: u16) {
        self.scale_percent = scale_percent;
    }

    fn switch_folder(&mut self, dir: PathBuf) -> Change {
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        if !dir.is_dir() {
            self.catalog.message = Some("Choose an existing folder".into());
            return Change::Redraw;
        }
        if let Some(mut view) = self.reader.take() {
            view.lifecycle(Cause::Close);
        }
        self.actions = None;
        self.overview = None;
        if let Some(settings) = &self.settings
            && let Err(error) = state::save_library_dir(settings, &dir)
        {
            eprintln!("sinopia: could not save library folder: {error}");
        }
        self.catalog = Catalog::new(dir, self.state.clone());
        Change::Redraw
    }

    fn select(&mut self, frame: &Frame) -> Change {
        // Text is deliberately unchecked until the reader decodes it. A
        // missing or broken row needs a new scan before trusting its path.
        let selection = match self.catalog.selected().map(|book| &book.availability) {
            Some(Availability::Available | Availability::Unchecked) => Selection::Book,
            Some(Availability::Missing | Availability::Unreadable(_)) => Selection::Unavailable,
            None => {
                // Enter on the empty folder placeholder retries discovery.
                // Never restart a scan in progress or bypass an empty filter.
                if !self.catalog.scanning
                    && !self.catalog.favourites_only
                    && !self.catalog.finished_only
                    && self.catalog.search.query().is_empty()
                {
                    return self.shortcut(Shortcut::Rescan, frame);
                }
                Selection::Unavailable
            }
        };
        self.navigate(Intent::Open(selection), frame)
    }

    // The folder owns the catalog, but releases the reader on return. A
    // recent book is always opened from disk, never a retained session.
    fn navigate(&mut self, intent: Intent, frame: &Frame) -> Change {
        let surface = if self.reader.is_some() {
            Surface::Reading { library: true }
        } else {
            Surface::Library(Return::Exit)
        };
        match app::navigate(surface, intent) {
            Route::Open => self.open_selected(frame),
            Route::Library => {
                if let Some(mut view) = self.reader.take() {
                    view.lifecycle(Cause::Close);
                }
            }
            Route::Exit => return Change::Exit,
            Route::Stay
                if intent == Intent::Open(Selection::Unavailable)
                    && self.catalog.selected().is_some() =>
            {
                self.catalog.message = Some(CANNOT_OPEN.into());
            }
            Route::Stay | Route::Resume => return Change::None,
        }
        Change::Redraw
    }

    fn open_selected(&mut self, frame: &Frame) {
        let Some(book) = self.catalog.selected() else {
            return;
        };
        // A stale path or damaged chapter in one copy needn't prevent
        // reading another. Re-check the key before accepting a replacement.
        for path in &book.locations {
            match (self.open)(path, frame, self.scale_percent) {
                Ok((id, mut view)) if book.id.is_none_or(|expected| expected == id) => {
                    let path = path.clone();
                    self.catalog.opened(&path, id);
                    view.lifecycle(Cause::Open);
                    self.reader = Some(view);
                    return;
                }
                Ok(_) => eprintln!("sinopia: {} changed since scan", path.display()),
                Err(error) => eprintln!("sinopia: cannot open {}: {error}", path.display()),
            }
        }
        self.catalog.message = Some(CANNOT_OPEN.into());
    }

    fn choose_action(&mut self, index: usize, frame: &Frame) -> Change {
        let mut menu = self.actions.take().unwrap();
        match menu.rows.swap_remove(index).1 {
            Action::Shortcut(key) => self.shortcut(key, frame),
            Action::SwitchFolder => match (self.pick_folder)() {
                Picked::Path(dir) => self.switch_folder(dir),
                Picked::Cancelled => {
                    self.catalog.message = Some("Folder switch cancelled".into());
                    Change::Redraw
                }
                Picked::Unavailable => {
                    self.catalog.message = Some("Drop a folder onto the window".into());
                    Change::Redraw
                }
            },
            Action::Open => self.command(Command::Select, frame),
            Action::Clear => self.command(Command::Back, frame),
            Action::Back => Change::Closed,
        }
    }
}

impl<'a, F: FnMut(&Path, &Frame, u16) -> Result<Opened<'a>>> WindowView for Browser<'a, F> {
    fn content(&self) -> &dyn View {
        match &self.reader {
            Some(view) => view.content(),
            None => &self.catalog,
        }
    }

    fn resize(&mut self, frame: &Frame, scale_percent: u16) -> bool {
        if let Some(view) = &mut self.reader {
            let ok = view.resize(frame, scale_percent);
            if ok {
                self.scale_percent = scale_percent;
            }
            return ok;
        }
        // Library drawing requires unit = min(w, h) / 20 >= 8 to fit five rows.
        if frame.width().min(frame.height()) < 160 {
            return false;
        }
        self.scale_percent = scale_percent;
        true
    }

    fn draw(&self, frame: &mut Frame) {
        if let Some(view) = &self.reader {
            view.draw(frame);
        } else if let Some(overview) = &self.overview {
            overview.draw(frame);
        } else {
            self.catalog.render(frame);
            if let Some(actions) = &self.actions {
                actions.draw(frame);
            }
        }
    }

    fn library_title(&self) -> Option<String> {
        (self.reader.is_none() && self.overview.is_none()).then(|| {
            if self.actions.is_some() {
                return "Tap an action   •   ↑ ↓ focus   •   Enter select   •   Esc cancel".into();
            }
            let search = &self.catalog.search;
            if search.focused() {
                return format!(
                    "Search “{}”  •  Enter results  •  Ctrl+U clear  •  Esc cancel",
                    search.query()
                );
            }
            let name = self.catalog.selected().map_or("Library", |b| &b.title);
            format!("↑ ↓ select  •  ← → page  •  Enter open  •  S statistics  •  Tab sort  •  R rescan  •  {name}")
        })
    }

    fn advance(&mut self) -> bool {
        // Hold the folder cursor and its current selection for the entire modal.
        if let Some(overview) = &mut self.overview {
            return overview.advance();
        }
        self.reader.is_none() && self.actions.is_none() && self.catalog.advance()
    }

    fn toggle_statistics(&mut self) -> Change {
        if let Some(view) = &mut self.reader {
            return view.toggle_statistics();
        }
        if self.search_focused() || self.actions.is_some() {
            return Change::None;
        }
        if self.overview.take().is_some() {
            return Change::Closed;
        }
        self.overview = Some(AllBooks::open(self.statistics.overview()));
        Change::Opened
    }

    fn statistics_title(&self) -> Option<String> {
        if let Some(overview) = &self.overview {
            return Some(overview.title());
        }
        self.reader.as_ref()?.statistics_title()
    }

    fn dictionary_title(&self) -> Option<String> {
        self.reader.as_ref()?.dictionary_title()
    }

    fn contents_title(&self) -> Option<String> {
        self.reader.as_ref()?.contents_title()
    }

    fn menu_open(&self) -> bool {
        self.actions.is_some()
            || self.overview.is_some()
            || self.reader.as_ref().is_some_and(|view| view.menu_open())
    }

    fn lifecycle(&mut self, cause: Cause) {
        if let Some(view) = &mut self.reader {
            view.lifecycle(cause);
        }
    }

    fn search_focused(&self) -> bool {
        self.reader.is_none() && self.catalog.search.focused()
    }

    fn search_key(&mut self, key: &Key, frame: &Frame) -> Change {
        match key {
            Key::Named(NamedKey::Escape) => return self.command(Command::Back, frame),
            Key::Named(NamedKey::Enter | NamedKey::Tab) => {
                return self.command(Command::Select, frame);
            }
            _ => {
                if self.catalog.search.edit(key) {
                    self.catalog.refilter();
                }
            }
        }
        Change::Redraw
    }

    fn shortcut(&mut self, key: Shortcut, frame: &Frame) -> Change {
        if self.actions.is_some() {
            return Change::None;
        }
        if let Some(view) = &mut self.reader {
            return match key {
                Shortcut::Statistics
                | Shortcut::Dictionary
                | Shortcut::Contents
                | Shortcut::ZoomIn
                | Shortcut::ZoomOut
                | Shortcut::ZoomReset => view.shortcut(key, frame),
                _ => Change::None,
            };
        }
        match key {
            Shortcut::Statistics => return self.toggle_statistics(),
            _ if self.overview.is_some() => return Change::None,
            Shortcut::Search => self.catalog.search.focus(),
            Shortcut::Favourite => self.catalog.toggle_mark(Mark::Favourite, frame),
            Shortcut::Finished => self.catalog.toggle_mark(Mark::Finished, frame),
            Shortcut::Filter => self.catalog.toggle_filter(Mark::Favourite),
            Shortcut::FinishedFilter => self.catalog.toggle_filter(Mark::Finished),
            Shortcut::Order => self.catalog.cycle(),
            Shortcut::Rescan => self.catalog.rescan(),
            Shortcut::Dictionary
            | Shortcut::Contents
            | Shortcut::ZoomIn
            | Shortcut::ZoomOut
            | Shortcut::ZoomReset => {
                return Change::None;
            }
        }
        Change::Redraw
    }

    fn touch(&mut self, gesture: Gesture, frame: &Frame) -> Change {
        if let Some(view) = &mut self.reader {
            let change = view.touch(gesture, frame);
            return match change {
                Change::Exit => self.navigate(Intent::Library, frame),
                _ => change,
            };
        }
        if let Some(overview) = &self.overview {
            return match gesture {
                Gesture::Tap(x, y) if overview.back_at(frame, x, y) => self.toggle_statistics(),
                _ => Change::None,
            };
        }
        if let Some(menu) = &self.actions {
            return match gesture {
                Gesture::Tap(x, y)
                    if let Some(row) = touch::list_row(frame, menu.rows.len(), x, y) =>
                {
                    self.choose_action(row, frame)
                }
                _ => Change::None,
            };
        }
        if self.search_focused() {
            return match gesture {
                Gesture::Tap(..) => self.command(Command::Select, frame),
                _ => Change::None,
            };
        }
        let unit = frame.width().min(frame.height()) / 20;
        match gesture {
            Gesture::Swipe(Direction::Up) => self.command(Command::Right, frame),
            Gesture::Swipe(Direction::Down) => self.command(Command::Left, frame),
            Gesture::Swipe(_) => Change::None,
            Gesture::Tap(x, y)
                if unit >= 8
                    && usize::from(x) < frame.width()
                    && usize::from(y) < frame.height()
                    && (usize::from(y) < 2 * unit
                        || usize::from(y) >= frame.height() - 2 * unit) =>
            {
                self.actions = Some(Actions::library(&self.catalog));
                Change::Opened
            }
            Gesture::Tap(x, y) | Gesture::Hold(x, y) => {
                let count = self.catalog.navigation().visible().len();
                let Some(row) = touch::library_row(frame, count, x, y) else {
                    return Change::None;
                };
                if !self.catalog.focus_row(row) {
                    return Change::None;
                }
                if matches!(gesture, Gesture::Hold(..)) {
                    self.actions = Some(Actions::book(&self.catalog));
                    Change::Opened
                } else {
                    self.command(Command::Select, frame)
                }
            }
        }
    }

    fn command(&mut self, command: Command, frame: &Frame) -> Change {
        if let Some(menu) = &mut self.actions {
            let focus = menu.focus;
            return match command {
                Command::Select => self.choose_action(focus, frame),
                Command::Back => {
                    self.actions = None;
                    Change::Closed
                }
                Command::Up | Command::Down => {
                    menu.focus =
                        sinopia_core::controls::move_focus(focus, menu.rows.len(), command);
                    Change::Redraw
                }
                _ => Change::None,
            };
        }
        if self.overview.is_some() {
            return match command {
                Command::Back | Command::Select => self.toggle_statistics(),
                _ => Change::None,
            };
        }
        if let Some(view) = &mut self.reader {
            let change = view.command(command, frame);
            return match change {
                Change::Exit => self.navigate(Intent::Back, frame),
                _ => change,
            };
        }
        if command == Command::Back
            && (self.search_focused() || !self.catalog.search.query().is_empty())
        {
            self.catalog.search = Default::default();
            self.catalog.refilter();
            return Change::Redraw;
        }
        if self.search_focused() {
            if command == Command::Select {
                self.catalog.search.finish();
                return Change::Redraw;
            }
            return Change::None;
        }
        match command {
            Command::Back => return self.navigate(Intent::Back, frame),
            Command::Select => return self.select(frame),
            Command::Menu => self.catalog.cycle(),
            Command::Up => {
                self.catalog.step(Input::Previous);
            }
            Command::Down => {
                self.catalog.step(Input::Next);
            }
            Command::Left => {
                self.catalog.turn_page(Input::Previous);
            }
            Command::Right => {
                self.catalog.turn_page(Input::Next);
            }
            Command::Turn(input) => {
                self.catalog.handle(input);
            }
        }
        Change::Redraw
    }
    fn open_path(&mut self, path: PathBuf, frame: &Frame) -> Change {
        if path.is_dir() {
            return self.switch_folder(path);
        }
        if !launcher::is_supported_book(&path) {
            if self.reader.is_none() {
                self.catalog.message = Some("Drop a folder, EPUB or TXT".into());
                return Change::Redraw;
            }
            return Change::None;
        }
        match (self.open)(&path, frame, self.scale_percent) {
            Ok((_id, mut view)) => {
                if let Some(mut old) = self.reader.take() {
                    old.lifecycle(Cause::Close);
                }
                self.actions = None;
                self.overview = None;
                view.lifecycle(Cause::Open);
                self.reader = Some(view);
                Change::Redraw
            }
            Err(error) => {
                eprintln!("sinopia: cannot open {}: {error}", path.display());
                if self.reader.is_none() {
                    self.catalog.message = Some("Cannot open dropped book".into());
                    Change::Redraw
                } else {
                    Change::None
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
