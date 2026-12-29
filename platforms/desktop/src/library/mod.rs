//! Directory mode keeps the catalog alive while the existing desktop reader
//! owns input. Both views share the window, frame and event loop.
mod actions;
pub(crate) mod artwork;
mod catalog;
mod collections;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod import;
mod marks;
mod overview;
pub mod reader;
pub(crate) mod reading;
mod recent;
mod render;
pub(crate) mod search;
pub(crate) mod shelf;
pub(crate) use shelf::dashboard;
pub(crate) mod sources;
pub(crate) mod state;

use self::{
    actions::{Action, Actions},
    catalog::Catalog,
    marks::Mark,
    overview::AllBooks,
};
#[cfg(feature = "networking")]
use crate::services::{
    Effect as ServiceEffect, HostContext as ServiceContext, ServiceEntry, ServicesPanel,
    config::SessionConfig,
    sync::{ProgressDirs, SyncCandidate},
};
use crate::{
    Result,
    launcher::{self, Picked},
    progress::statistics::Statistics,
    typography,
    window::{Shortcut, WindowView, paste_query},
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

// A notebook snapshot can outlive its preferred path. Only accept a
// replacement from the same indexed edition, verified by the reader.
fn open_copy<'a>(
    open: &mut impl FnMut(&Path, &Frame, u16, Option<BookId>) -> Result<Opened<'a>>,
    catalog: &Catalog,
    preferred: &Path,
    expected: BookId,
    frame: &Frame,
    scale: u16,
) -> Option<(PathBuf, Box<dyn WindowView + 'a>)> {
    let others = catalog
        .books()
        .iter()
        .filter(|b| b.id == Some(expected) && b.availability == Availability::Available)
        .flat_map(|b| &b.locations)
        .map(PathBuf::as_path)
        .filter(|path| *path != preferred);
    std::iter::once(preferred).chain(others).find_map(|path| {
        let (actual, view) = open(path, frame, scale, Some(expected)).ok()?;
        (actual == expected).then(|| (path.to_owned(), view))
    })
}

/// Finder, drag-and-drop and direct starts can precede opening a folder.
/// Store the same content key and optional text stamp as the folder browser.
pub(crate) fn remember_open(state: Option<&Path>, path: &Path, id: BookId) {
    let Some(dir) = state else { return };
    let text = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("txt"));
    if let Err(error) = recent::Recent::load(Some(dir.to_owned())).opened(id, text.then_some(path))
    {
        eprintln!("sinopia: could not save recent books: {error}");
    }
}

const CANNOT_OPEN: &str = "Cannot open. R to rescan";

pub struct Browser<'a, F> {
    catalog: Catalog,
    shelf: shelf::Shelf,
    state: Option<PathBuf>,
    settings: Option<PathBuf>,
    statistics: Statistics,
    overview: Option<AllBooks>,
    notebook: Option<Box<shelf::notebook::Panel>>,
    actions: Option<Actions>,
    reader: Option<Box<dyn WindowView + 'a>>,
    active_book: Option<(PathBuf, String, BookId)>,
    window_hidden: bool,
    next_watch: std::time::Instant,
    #[cfg(feature = "networking")]
    services_config: SessionConfig,
    #[cfg(feature = "networking")]
    handoff: crate::handoff::Handoff,
    #[cfg(feature = "networking")]
    services: Option<ServicesPanel>,
    #[cfg(feature = "networking")]
    progress_dirs: Option<ProgressDirs>,
    #[cfg(feature = "networking")]
    pending_download_open: Option<PathBuf>,
    scale_percent: u16,
    open: F,
    pick_folder: Box<dyn FnMut() -> Picked + 'a>,
}

impl<'a, F: FnMut(&Path, &Frame, u16, Option<BookId>) -> Result<Opened<'a>>> Browser<'a, F> {
    pub fn new(root: PathBuf, open: F) -> Self {
        let mut browser = Self::with_state(root, state::directory(), Statistics::local(), open);
        browser.set_settings(typography::settings_dir());
        browser
    }

    pub(crate) fn with_state(
        root: PathBuf,
        state: Option<PathBuf>,
        statistics: Statistics,
        open: F,
    ) -> Self {
        #[cfg(feature = "networking")]
        let progress_dirs = crate::progress::progress_dirs()
            .map(|(current, previous)| ProgressDirs { current, previous });
        Self {
            catalog: Catalog::new(root, state.clone()),
            shelf: Default::default(),
            state,
            settings: None,
            statistics,
            overview: None,
            notebook: None,
            actions: None,
            reader: None,
            active_book: None,
            window_hidden: false,
            next_watch: std::time::Instant::now(),
            #[cfg(feature = "networking")]
            services_config: SessionConfig::load(None),
            #[cfg(feature = "networking")]
            handoff: Default::default(),
            #[cfg(feature = "networking")]
            services: None,
            #[cfg(feature = "networking")]
            progress_dirs,
            #[cfg(feature = "networking")]
            pending_download_open: None,
            scale_percent: 100,
            open,
            pick_folder: Box::new(launcher::pick_folder),
        }
    }

    pub(crate) fn set_settings(&mut self, settings: Option<PathBuf>) {
        self.settings = settings.clone();
        #[cfg(feature = "networking")]
        {
            self.services_config = SessionConfig::load(settings);
            self.handoff
                .resume(&self.services_config, self.progress_dirs.as_ref());
        }
    }

    #[cfg(feature = "networking")]
    pub(crate) fn inherit_services(
        &mut self,
        settings: Option<PathBuf>,
        config: SessionConfig,
        handoff: crate::handoff::Handoff,
        dirs: Option<ProgressDirs>,
    ) {
        self.settings = settings;
        self.services_config = config;
        self.handoff = handoff;
        self.progress_dirs = dirs;
        self.handoff
            .resume(&self.services_config, self.progress_dirs.as_ref());
    }

    #[cfg(all(test, feature = "networking"))]
    pub(crate) fn set_progress_dir(&mut self, dir: PathBuf) {
        self.progress_dirs = Some(ProgressDirs {
            current: dir,
            previous: None,
        });
    }

    #[cfg(all(test, feature = "networking"))]
    pub(crate) fn services_config_mut(&mut self) -> &mut SessionConfig {
        &mut self.services_config
    }

    #[cfg(all(test, feature = "networking"))]
    pub(crate) fn services_panel_mut(&mut self) -> Option<&mut ServicesPanel> {
        self.services.as_mut()
    }

    pub(crate) fn set_folder_picker(&mut self, picker: impl FnMut() -> Picked + 'a) {
        self.pick_folder = Box::new(picker);
    }

    pub(crate) fn set_scale_percent(&mut self, scale_percent: u16) {
        self.scale_percent = scale_percent;
    }

    fn pending_books(&self) -> &[BookId] {
        #[cfg(feature = "networking")]
        {
            self.handoff.pending_books()
        }
        #[cfg(not(feature = "networking"))]
        {
            &[]
        }
    }

    fn close_reader(&mut self) {
        #[cfg(feature = "networking")]
        self.close_services_panel(false);
        if let Some(mut view) = self.reader.take() {
            view.lifecycle(Cause::Close);
            #[cfg(feature = "networking")]
            self.handoff.close(&self.services_config, view.as_ref());
        }
        if let Some((path, _, id)) = self.active_book.take() {
            self.shelf.cache.forget(&path, id);
        }
    }

    pub(crate) fn adopt_book(&mut self, path: PathBuf, id: BookId, view: Box<dyn WindowView + 'a>) {
        self.actions = None;
        self.overview = None;
        self.notebook = None;
        self.shelf.reset();
        self.catalog.opened(&path, id);
        let title = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.begin_reader(path, title, id, view);
    }

    fn begin_reader(
        &mut self,
        path: PathBuf,
        title: String,
        id: BookId,
        mut view: Box<dyn WindowView + 'a>,
    ) {
        self.close_reader();
        self.shelf.cache.stop();
        view.lifecycle(Cause::Open);
        #[cfg(feature = "networking")]
        self.handoff.open(
            &self.services_config,
            self.progress_dirs.as_ref(),
            &path,
            id,
            view.as_ref(),
        );
        self.active_book = Some((path, title, id));
        self.reader = Some(view);
    }

    fn switch_folder(&mut self, dir: PathBuf) -> Change {
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        if !dir.is_dir() {
            self.catalog.message = Some("Choose an existing folder".into());
            return Change::Redraw;
        }
        #[cfg(feature = "networking")]
        {
            self.pending_download_open = None;
        }
        self.close_reader();
        self.actions = None;
        self.overview = None;
        self.notebook = None;
        if let Some(settings) = &self.settings
            && let Err(error) = state::save_library_dir(settings, &dir)
        {
            eprintln!("sinopia: could not save library folder: {error}");
        }
        self.shelf.reset();
        self.catalog = Catalog::new(dir, self.state.clone());
        Change::Redraw
    }

    #[cfg(feature = "networking")]
    fn services_context(&self) -> ServiceContext {
        let has_save = |id: Option<BookId>| {
            id.zip(self.progress_dirs.as_ref())
                .is_some_and(|(id, dirs)| dirs.has_saved_book(id))
        };
        let active_book = self.active_book.as_ref().and_then(|(path, title, id)| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("epub"))
                .then(|| SyncCandidate {
                    expected_id: Some(*id),
                    path: path.clone(),
                    title: title.clone(),
                    has_save: has_save(Some(*id)),
                })
        });
        // Grouped copies share a local save. Check it only once per title,
        // and skip the shelf altogether when reviewing an open EPUB.
        let mut last = None;
        let library_epubs = if active_book.is_some() {
            Vec::new()
        } else {
            self.catalog
                .epub_books()
                .into_iter()
                .map(|(path, title, id)| {
                    let saved = match last {
                        Some((previous, saved)) if previous == id => saved,
                        _ => has_save(id),
                    };
                    last = Some((id, saved));
                    SyncCandidate {
                        expected_id: id,
                        path,
                        title,
                        has_save: saved,
                    }
                })
                .collect()
        };
        ServiceContext {
            library_dir: Some(self.catalog.root().to_path_buf()),
            active_book,
            library_epubs,
            progress_dirs: self.progress_dirs.clone(),
        }
    }

    #[cfg(feature = "networking")]
    fn open_services_panel(&mut self, mut panel: ServicesPanel) -> Change {
        if self.reader.is_none() && self.shelf.enabled {
            panel.set_pending_count(self.pending_books().len());
        }
        if let Some(status) = self.sync_status() {
            panel.set_sync_status(status.label());
        }
        self.handoff.panel_changed(&panel, &self.services_config);
        if let Some(view) = &mut self.reader
            && !self.window_hidden
        {
            view.lifecycle(Cause::Hidden);
        }
        self.services = Some(panel);
        Change::Opened
    }

    #[cfg(feature = "networking")]
    fn close_services_panel(&mut self, resume_reader: bool) -> Change {
        if let Some(mut panel) = self.services.take() {
            self.handoff.panel_changed(&panel, &self.services_config);
            self.handoff
                .resume(&self.services_config, self.progress_dirs.as_ref());
            panel.cancel_in_flight();
            if resume_reader
                && let Some(view) = &mut self.reader
                && !self.window_hidden
            {
                view.lifecycle(Cause::Shown);
            }
            Change::Closed
        } else {
            Change::None
        }
    }

    #[cfg(feature = "networking")]
    fn open_downloaded(&mut self, path: &Path, frame: &Frame) -> Change {
        match (self.open)(path, frame, self.scale_percent, None) {
            Ok((id, view)) => {
                let title = path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                self.catalog.opened(path, id);
                self.begin_reader(path.to_owned(), title, id, view);
                Change::Redraw
            }
            Err(error) => {
                eprintln!("sinopia: cannot open {}: {error}", path.display());
                self.catalog.message = Some("Downloaded, but cannot open book".into());
                Change::Redraw
            }
        }
    }

    #[cfg(feature = "networking")]
    fn apply_services_effect(&mut self, effect: ServiceEffect, frame: Option<&Frame>) -> Change {
        if let Some(panel) = &self.services {
            self.handoff.panel_changed(panel, &self.services_config);
        }
        match effect {
            ServiceEffect::None => Change::None,
            ServiceEffect::Redraw => Change::Redraw,
            ServiceEffect::PendingSync => {
                self.close_services_panel(true);
                self.open_pending_sync()
            }
            ServiceEffect::Closed => self.close_services_panel(true),
            ServiceEffect::Downloaded { path, open_after } => {
                self.shelf.cache.clear();
                self.catalog.rescan();
                if open_after {
                    self.close_services_panel(false);
                    if let Some(frame) = frame {
                        self.open_downloaded(&path, frame);
                    } else {
                        self.pending_download_open = Some(path);
                    }
                    Change::Closed
                } else {
                    Change::Redraw
                }
            }
            ServiceEffect::Restored { book, position } => {
                self.shelf.cache.clear();
                if let Some(view) = &mut self.reader
                    && view.restore_position(book, position)
                {
                    view.confirm_restore();
                }
                Change::Redraw
            }
        }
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
                    && !self.catalog.continue_only
                    && self.catalog.active_collection().is_none()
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
            Route::Library => self.close_reader(),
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
        #[cfg(feature = "networking")]
        if self.shelf.enabled
            && self.services_config.automatic_sync()
            && let Some(id) = book.id
            && catalog::epub_copies(book).nth(1).is_some()
        {
            self.choose_reading_copy(id, frame);
            return;
        }
        let title = book.title.clone();
        // A stale path or damaged chapter in one copy needn't prevent
        // reading another. Re-check the key before accepting a replacement.
        for path in &book.locations {
            // Reject a replaced EPUB before opening its progress or cache.
            // Explicit TXT opens retain the ordinary user-selected file policy.
            let expected = book.id.filter(|_| {
                path.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("epub"))
            });
            match (self.open)(path, frame, self.scale_percent, expected) {
                Ok((id, view)) if book.id.is_none_or(|expected| expected == id) => {
                    let path = path.clone();
                    self.catalog.opened(&path, id);
                    self.begin_reader(path, title, id, view);
                    return;
                }
                Ok(_) => eprintln!("sinopia: {} changed since scan", path.display()),
                Err(error) => eprintln!("sinopia: cannot open {}: {error}", path.display()),
            }
        }
        self.catalog.message = Some(CANNOT_OPEN.into());
    }

    #[cfg(feature = "networking")]
    pub(in crate::library) fn review_copy(&mut self, path: &Path, id: BookId) -> Change {
        self.review_candidates(Some((path, id)))
    }

    #[cfg(feature = "networking")]
    fn review_candidates(&mut self, chosen: Option<(&Path, BookId)>) -> Change {
        let book = match chosen {
            Some((_, id)) => self.catalog.books().iter().find(|b| b.id == Some(id)),
            None => self.catalog.selected(),
        };
        let Some(book) = book.filter(|book| book.availability == Availability::Available) else {
            self.catalog.message = Some("Book changed. Rescan the library.".into());
            return Change::Closed;
        };
        let has_save = book
            .id
            .zip(self.progress_dirs.as_ref())
            .is_some_and(|(id, dirs)| dirs.has_saved_book(id));
        let copies: Vec<_> = catalog::epub_copies(book)
            .filter(|(path, _)| chosen.is_none_or(|(p, _)| p == *path))
            .map(|(path, title)| SyncCandidate {
                expected_id: book.id,
                path: path.clone(),
                title,
                has_save,
            })
            .collect();
        let ctx = ServiceContext {
            library_dir: Some(self.catalog.root().to_owned()),
            library_epubs: copies,
            progress_dirs: self.progress_dirs.clone(),
            active_book: None,
        };
        let panel = match ctx.library_epubs.as_slice() {
            [] => {
                self.catalog.message = Some("Copy changed. Rescan the library.".into());
                return Change::Closed;
            }
            [one] => ServicesPanel::open_sync_for(one.clone(), ctx, &self.services_config),
            _ => ServicesPanel::choose_sync_copy(ctx, &self.services_config),
        };
        self.open_services_panel(panel)
    }

    fn choose_action(&mut self, index: usize, frame: &Frame) -> Change {
        let mut menu = self.actions.take().unwrap();
        match menu.rows.swap_remove(index).1 {
            Action::Shortcut(key) => self.shortcut(key, frame),
            #[cfg(feature = "networking")]
            Action::SyncProgress => self.review_candidates(None),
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

impl<'a, F: FnMut(&Path, &Frame, u16, Option<BookId>) -> Result<Opened<'a>>> WindowView
    for Browser<'a, F>
{
    #[cfg(target_os = "macos")]
    fn accessible_page(&self, frame: &Frame) -> crate::window::accessibility::Page {
        use crate::window::accessibility::{Page, label};
        if let Some(panel) = &self.notebook {
            return panel.accessible();
        }
        #[cfg(feature = "networking")]
        if let Some(panel) = &self.services {
            return panel.accessible(&self.services_config);
        }
        if let Some(view) = &self.reader {
            return view.accessible_page(frame);
        }
        if let Some(menu) = &self.actions {
            let mut page = Page::overlay("actions", "Book actions");
            for (i, (name, _)) in menu.rows.iter().enumerate() {
                page.choice(*name, i, menu.focus);
            }
            page.close();
            return page;
        }
        if let Some(overview) = &self.overview {
            let mut page = Page::overlay("overview", overview.title());
            page.close();
            return page;
        }
        if self.shelf.modal() {
            return self.shelf.accessible_panel(&self.catalog);
        }
        let nav = self.catalog.navigation();
        let total = self.catalog.len();
        if self.catalog.search.focused() {
            let mut page =
                Page::overlay("library-search", format!("Search library, {total} books"));
            page.field(
                "Search library",
                self.catalog.search.accessible(),
                None,
                true,
            );
            page.command("Show results", Command::Select);
            page.command("Clear search", Command::Back);
            for book in self.catalog.page() {
                page.text(label(shelf::display_title(book)));
            }
            return page;
        }
        let visible = nav.visible();
        let mut page = Page {
            context: "shelf",
            heading: if visible.is_empty() {
                "Library, no books shown".into()
            } else {
                format!(
                    "Library, books {} to {} of {total}",
                    visible.start + 1,
                    visible.end
                )
            },
            selected: nav.focus_in_page().unwrap_or(usize::MAX),
            ..Page::default()
        };
        for (index, book) in self.catalog.page().enumerate() {
            let mut text = label(shelf::display_title(book));
            if !book.author.is_empty() {
                text.push_str(", ");
                text.push_str(&label(&book.author));
            }
            if book.id.is_some_and(|id| self.pending_books().contains(&id)) {
                text.push_str(", sync pending");
            }
            if self.catalog.is_favourite(book) {
                text.push_str(", favourite");
            }
            if self.catalog.is_finished(book) {
                text.push_str(", finished");
            }
            match book.availability {
                Availability::Missing => text.push_str(", missing"),
                Availability::Unreadable(_) => text.push_str(", unreadable"),
                _ => {}
            }
            text.push_str(&format!(", {} of {total}", visible.start + index + 1));
            page.items.push(text);
            page.books.push((book.locations[0].clone(), book.id));
            page.frames.push(self.shelf.book_frame(index, frame));
        }
        page
    }

    #[cfg(target_os = "macos")]
    fn accessible_open(&mut self, index: usize, frame: &Frame) -> Change {
        if self.reader.is_none()
            && !self.menu_open()
            && !self.search_focused()
            && self.catalog.focus_row(index)
        {
            self.select(frame)
        } else {
            Change::None
        }
    }

    #[cfg(target_os = "macos")]
    fn library_folder(&self) -> Option<&std::path::Path> {
        Some(self.catalog.root())
    }

    #[cfg(target_os = "macos")]
    fn book_name(&self) -> Option<String> {
        self.reader
            .as_ref()?
            .book_name()
            .or_else(|| self.active_book.as_ref().map(|(_, title, _)| title.clone()))
    }

    #[cfg(any(target_os = "macos", test))]
    fn reading_status(&self) -> Option<crate::window::ReadingStatus> {
        #[cfg(feature = "networking")]
        if self.services.is_some() {
            return None;
        }
        self.reader.as_ref()?.reading_status()
    }

    fn edit_sources(&mut self, edit: sources::Edit) -> std::result::Result<(), &'static str> {
        if self.reader.is_some()
            || self.notebook.is_some()
            || self.overview.is_some()
            || self.actions.is_some()
            || self.service_title().is_some()
            || (self.shelf.modal() && !self.shelf.folders_open())
        {
            return Err("Return to the library first");
        }
        self.catalog.edit_sources(edit)?;
        self.shelf.cache.clear();
        self.shelf.folders_changed();
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn library_sources(&self) -> Option<&sources::Sources> {
        Some(&self.catalog.sources)
    }

    #[cfg(target_os = "macos")]
    fn current_book(&self) -> Option<(&Path, BookId)> {
        self.active_book
            .as_ref()
            .map(|(path, _, id)| (path.as_path(), *id))
    }

    #[cfg(target_os = "macos")]
    fn book_added(&mut self, path: &Path, id: BookId) -> std::result::Result<(), &'static str> {
        if path.parent() == Some(self.catalog.root()) {
            if self
                .active_book
                .as_ref()
                .is_some_and(|(_, _, active)| *active == id)
            {
                self.catalog.opened(path, id);
            }
            self.shelf.cache.clear();
            self.catalog.rescan();
        }
        Ok(())
    }

    fn layout_shelf(&mut self, frame: &Frame, scale: u16) {
        if self.reader.is_none() {
            self.scale_percent = scale;
            self.shelf
                .layout(frame, scale, &mut self.catalog, self.state.as_deref());
        }
    }
    fn paint_color(
        &self,
        frame: &Frame,
        output: &mut [u32],
        stride: usize,
        viewport: (usize, usize, usize, usize),
    ) {
        if let Some(view) = &self.reader
            && self.service_title().is_none()
        {
            view.paint_color(frame, output, stride, viewport);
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

        if let Some(view) = &self.reader
            && self.service_title().is_none()
        {
            return view.paint_window(pixels, width, paper, ink, page);
        }
        if self.shelf.enabled
            && let Some(overview) = &self.overview
        {
            overview.paint(pixels, width, self.shelf.scale, paper, ink);
            return if overview.dashboard.visible() {
                InputSpace::window(pixels, width)
            } else {
                InputSpace::Page
            };
        }
        if self.shelf.enabled
            && let Some(panel) = &self.notebook
        {
            panel.draw(pixels, width, self.shelf.scale, paper, ink);
            return InputSpace::window(pixels, width);
        }
        if self.shelf.enabled
            && self.reader.is_none()
            && self.overview.is_none()
            && self.actions.is_none()
            && self.service_title().is_none()
        {
            self.shelf.draw(
                &self.catalog,
                pixels,
                width,
                paper,
                ink,
                self.pending_books(),
            );
            return InputSpace::window(pixels, width);
        }
        InputSpace::Page
    }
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
            #[cfg(feature = "networking")]
            if !ok && self.services.is_some() && frame.width().min(frame.height()) >= 160 {
                self.scale_percent = scale_percent;
                return true;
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
        } else if let Some(panel) = &self.notebook {
            if !self.shelf.enabled {
                panel.draw_fixed(frame);
            }
        } else if let Some(overview) = &self.overview {
            overview.draw(frame);
        } else {
            if !self.shelf.enabled || self.actions.is_some() || self.service_title().is_some() {
                self.catalog.render(frame);
            }
            if let Some(actions) = &self.actions {
                actions.draw(frame);
            }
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
        None
    }

    fn library_title(&self) -> Option<String> {
        #[cfg(feature = "networking")]
        if self.services.is_some() {
            return None;
        }
        if let Some(panel) = &self.notebook {
            return Some(panel.title());
        }
        (self.reader.is_none() && self.overview.is_none()).then(|| {
            if let Some(title)=self.shelf.title(){return title;}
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

    #[cfg(feature = "networking")]
    fn handoff(&mut self) -> Option<&mut crate::handoff::Handoff> {
        Some(&mut self.handoff)
    }

    #[cfg(feature = "networking")]
    fn sync_status(&self) -> Option<crate::handoff::Status> {
        self.handoff.status(self.reader.as_deref())
    }

    fn watch_library(&mut self, now: std::time::Instant) -> Option<std::time::Instant> {
        if self.window_hidden
            || self.reader.is_some()
            || self.menu_open()
            || self.catalog.scanning
            || self.catalog.searching()
            || self.search_focused()
        {
            return None;
        }
        if now >= self.next_watch {
            self.next_watch = now + std::time::Duration::from_millis(500);
            if self.catalog.changed_on_disk() {
                self.shelf.cache.clear();
                self.catalog.rescan();
                return Some(now);
            }
        }
        Some(self.next_watch)
    }

    fn pending_work(&self) -> bool {
        if let Some(panel) = &self.notebook {
            return panel.pending();
        }
        #[cfg(feature = "networking")]
        if let Some(panel) = &self.services {
            return panel.pending_work();
        }
        if self.reader.is_none() && !self.menu_open() && self.catalog.pending_work() {
            return true;
        }
        if self.reader.as_ref().is_some_and(|v| v.pending_work()) || self.shelf.exchange.busy() {
            return true;
        }
        if self.shelf.enabled
            && self.shelf.cache.busy()
            && self.reader.is_none()
            && self.overview.is_none()
        {
            return true;
        }
        #[cfg(feature = "networking")]
        {
            !self.window_hidden
                && (!self.menu_open() || self.shelf.exchange.showing_pending())
                && self.handoff.pending()
        }
        #[cfg(not(feature = "networking"))]
        {
            false
        }
    }

    fn advance(&mut self) -> bool {
        if let Some(panel) = &mut self.notebook {
            return panel.advance(&mut self.catalog);
        }
        if self.shelf.exchange.busy() {
            return self.advance_exchange();
        }
        #[cfg(feature = "networking")]
        if let Some(panel) = &mut self.services {
            let effect = panel.advance(&mut self.services_config);
            return self.apply_services_effect(effect, None) != Change::None;
        }
        #[cfg(feature = "networking")]
        if !self.window_hidden
            && self
                .handoff
                .poll(&self.services_config, self.reader.as_deref_mut())
        {
            self.pending_changed();
            return true;
        }
        // Hold the folder cursor and its current selection for the entire modal.
        if let Some(overview) = &mut self.overview {
            return overview.advance();
        }
        if let Some(view) = &mut self.reader {
            return view.advance();
        }
        if self.actions.is_some() {
            return false;
        }
        if !self.shelf.modal() && self.catalog.advance() {
            return true;
        }
        self.shelf.enabled && self.shelf.cache.advance(&self.catalog)
    }

    fn advance_with_frame(&mut self, frame: &Frame) -> bool {
        #[cfg(feature = "networking")]
        {
            if let Some(path) = self.pending_download_open.take() {
                self.open_downloaded(&path, frame);
                return true;
            }
            if let Some(panel) = &mut self.services {
                let effect = panel.advance(&mut self.services_config);
                return self.apply_services_effect(effect, Some(frame)) != Change::None;
            }
        }
        let _ = frame;
        // Amortize a window redraw across short folder batches. Stop at a
        // batch boundary so input and cancellation run between frames.
        let start = std::time::Instant::now();
        let changed = self.advance();
        if changed && self.reader.is_none() && !self.menu_open() && !self.shelf.exchange.busy() {
            for _ in 1..16 {
                if !self.catalog.scanning
                    || self.catalog.searching()
                    || start.elapsed() >= std::time::Duration::from_millis(4)
                {
                    break;
                }
                self.catalog.advance();
            }
        }
        changed
    }

    fn toggle_statistics(&mut self) -> Change {
        #[cfg(feature = "networking")]
        if self.services.is_some() {
            return Change::None;
        }
        if let Some(view) = &mut self.reader {
            return view.toggle_statistics();
        }
        if self.notebook.is_some()
            || self.search_focused()
            || self.actions.is_some()
            || self.shelf.modal()
        {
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
        #[cfg(feature = "networking")]
        if self.services.is_some() {
            return true;
        }
        self.shelf.modal()
            || self.actions.is_some()
            || self.notebook.is_some()
            || self.overview.is_some()
            || self.reader.as_ref().is_some_and(|view| view.menu_open())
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
        if let Some(view) = &mut self.reader {
            view.lifecycle(cause);
            #[cfg(feature = "networking")]
            if cause == Cause::Close {
                self.handoff.close(&self.services_config, view.as_ref());
            }
        }
    }

    fn prepare_leave(&mut self, why: crate::window::Departure) -> bool {
        self.reader.as_mut().is_none_or(|v| v.prepare_leave(why))
    }
    fn take_departure(&mut self) -> Option<crate::window::Departure> {
        self.reader.as_mut()?.take_departure()
    }
    fn cancel_leave(&mut self) {
        if let Some(v) = &mut self.reader {
            v.cancel_leave();
        }
    }
    fn reader_tools(&self) -> crate::window::ReaderTools {
        #[cfg(feature = "networking")]
        if self.services.is_some() {
            return Default::default();
        }
        self.reader
            .as_ref()
            .map(|view| view.reader_tools())
            .unwrap_or_default()
    }

    #[cfg(any(target_os = "macos", test))]
    fn notebook_open(&self) -> bool {
        self.notebook.is_some() || self.reader.as_ref().is_some_and(|v| v.notebook_open())
    }
    #[cfg(any(target_os = "macos", test))]
    fn exporting_notebook(&self) -> bool {
        self.notebook.as_ref().is_some_and(|p| p.exporting())
    }
    #[cfg(any(target_os = "macos", test))]
    fn start_notebook_export(&mut self, path: &Path) -> std::io::Result<Option<usize>> {
        if let Some(view) = &mut self.reader {
            return view.start_notebook_export(path);
        }
        let panel = self
            .notebook
            .as_mut()
            .ok_or_else(|| std::io::Error::other("Open the notebook first."))?;
        panel.start_export(path)?;
        Ok(None)
    }
    #[cfg(any(target_os = "macos", test))]
    fn notebook_export(&self, file: &mut std::fs::File) -> std::io::Result<usize> {
        if let Some(view) = &self.reader {
            return view.notebook_export(file);
        }
        self.notebook
            .as_ref()
            .ok_or_else(|| std::io::Error::other("Open the notebook first."))?
            .write(file)
    }
    #[cfg(target_os = "macos")]
    fn recovery_title(&self, id: BookId) -> Option<&str> {
        self.catalog
            .books()
            .iter()
            .find(|b| b.id == Some(id))
            .map(|b| b.title.as_str())
    }
    #[cfg(target_os = "macos")]
    fn notes_recovered(&mut self) {
        self.shelf.cache.clear();
        if self.notebook.is_some() {
            self.show_notebook();
        }
    }
    #[cfg(target_os = "macos")]
    fn take_notebook_export(&mut self) -> bool {
        self.notebook
            .as_mut()
            .is_some_and(|p| std::mem::take(&mut p.export))
            || self
                .reader
                .as_mut()
                .is_some_and(|v| v.take_notebook_export())
    }
    fn search_focused(&self) -> bool {
        if let Some(panel) = &self.notebook {
            return panel.search.focused();
        }
        #[cfg(feature = "networking")]
        if let Some(panel) = &self.services {
            return panel.text_input_focused();
        }
        self.reader.as_ref().map_or_else(
            || self.catalog.search.focused() || self.shelf.editing(),
            |view| view.search_focused(),
        )
    }

    fn search_key(&mut self, key: &Key, frame: &Frame) -> Change {
        if let Some(panel) = &mut self.notebook {
            return panel
                .key(key)
                .map_or(Change::Redraw, |c| self.notebook_command(c, frame));
        }
        #[cfg(feature = "networking")]
        if let Some(panel) = &mut self.services {
            let effect = panel.text_key(key, &mut self.services_config);
            return self.apply_services_effect(effect, Some(frame));
        }
        if let Some(view) = &mut self.reader {
            return view.search_key(key, frame);
        }
        if self.shelf.editing() {
            return self.shelf_key(key, frame);
        }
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

    fn paste_text(&mut self, text: &str, frame: &Frame) -> Change {
        #[cfg(feature = "networking")]
        if let Some(panel) = &mut self.services {
            let effect = panel.paste_text(text);
            return self.apply_services_effect(effect, Some(frame));
        }
        if let Some(view) = &mut self.reader {
            return view.paste_text(text, frame);
        }
        self.search_key(&paste_query(text), frame)
    }

    fn shortcut(&mut self, key: Shortcut, frame: &Frame) -> Change {
        if let Some(panel) = &mut self.notebook {
            return match key {
                Shortcut::Notebook => self.notebook_command(Command::Back, frame),
                Shortcut::Search | Shortcut::Reader(crate::window::ReaderAction::Find) => {
                    panel.search.focus();
                    Change::Redraw
                }
                _ => Change::None,
            };
        }
        #[cfg(feature = "networking")]
        if let Some(panel) = &self.services {
            return match (key, panel.entry()) {
                (Shortcut::Opds, ServiceEntry::Opds) | (Shortcut::Sync, ServiceEntry::Sync) => {
                    self.close_services_panel(true)
                }
                _ => Change::None,
            };
        }
        #[cfg(target_os = "macos")]
        if let Shortcut::ReaderFolder(ref path) = key {
            return self.review_reader(path);
        }
        #[cfg(all(target_os = "macos", feature = "networking"))]
        if let Shortcut::PendingFile(path) = key {
            return self.located_pending(path);
        }
        if self.actions.is_some() || self.shelf.modal() {
            return Change::None;
        }
        if let Some(view) = &mut self.reader {
            return match key {
                #[cfg(feature = "networking")]
                Shortcut::Opds | Shortcut::Sync if view.reader_tools().unsaved => {
                    view.shortcut(Shortcut::Rescan, frame)
                }
                #[cfg(feature = "networking")]
                Shortcut::Opds if !view.menu_open() => {
                    let ctx = self.services_context();
                    let panel = ServicesPanel::open_opds(ctx, &self.services_config);
                    self.open_services_panel(panel)
                }
                #[cfg(feature = "networking")]
                Shortcut::Sync if !view.menu_open() => {
                    let ctx = self.services_context();
                    let panel = ServicesPanel::open_sync(ctx, &self.services_config);
                    self.open_services_panel(panel)
                }
                Shortcut::Reader(_)
                | Shortcut::Order
                | Shortcut::Rescan
                | Shortcut::Search
                | Shortcut::GoTo
                | Shortcut::Filter
                | Shortcut::Statistics
                | Shortcut::Dictionary
                | Shortcut::Contents
                | Shortcut::Notebook
                | Shortcut::References
                | Shortcut::ZoomIn
                | Shortcut::ZoomOut
                | Shortcut::ZoomReset => view.shortcut(key, frame),
                _ => Change::None,
            };
        }
        if self.shelf.enabled
            && self.overview.is_none()
            && let Some(change) = self.shelf_shortcut(&key, frame)
        {
            return change;
        }
        match key {
            #[cfg(target_os = "macos")]
            Shortcut::ReaderFolder(_) => return Change::None,
            #[cfg(all(target_os = "macos", feature = "networking"))]
            Shortcut::PendingFile(_) => return Change::None,
            Shortcut::Grid | Shortcut::List | Shortcut::Devices => return Change::None,
            Shortcut::Details
            | Shortcut::Collections
            | Shortcut::Continue
            | Shortcut::Reader(_) => return Change::None,
            Shortcut::Statistics => return self.toggle_statistics(),
            _ if self.overview.is_some() => return Change::None,
            Shortcut::Notebook => return self.show_notebook(),
            #[cfg(feature = "networking")]
            Shortcut::Opds => {
                let ctx = self.services_context();
                let panel = ServicesPanel::open_opds(ctx, &self.services_config);
                return self.open_services_panel(panel);
            }
            #[cfg(feature = "networking")]
            Shortcut::Sync => {
                let ctx = self.services_context();
                let panel = ServicesPanel::open_sync(ctx, &self.services_config);
                return self.open_services_panel(panel);
            }
            #[cfg(not(feature = "networking"))]
            Shortcut::Opds | Shortcut::Sync => return Change::None,
            Shortcut::Search => self.catalog.search.focus(),
            Shortcut::Favourite => self.catalog.toggle_mark(Mark::Favourite, frame),
            Shortcut::Finished => self.catalog.toggle_mark(Mark::Finished, frame),
            Shortcut::Filter => self.catalog.toggle_filter(Mark::Favourite),
            Shortcut::FinishedFilter => self.catalog.toggle_filter(Mark::Finished),
            Shortcut::Order => self.catalog.cycle(),
            Shortcut::Rescan => {
                self.shelf.cache.clear();
                self.catalog.rescan()
            }
            Shortcut::Dictionary
            | Shortcut::GoTo
            | Shortcut::Contents
            | Shortcut::References
            | Shortcut::ZoomIn
            | Shortcut::ZoomOut
            | Shortcut::ZoomReset => {
                return Change::None;
            }
        }
        Change::Redraw
    }

    fn touch(&mut self, gesture: Gesture, frame: &Frame) -> Change {
        if self.notebook.is_some() {
            return self.notebook_touch(gesture, frame);
        }
        #[cfg(feature = "networking")]
        if let Some(panel) = &mut self.services {
            let effect = panel.touch(gesture, frame, &mut self.services_config);
            return self.apply_services_effect(effect, Some(frame));
        }
        if let Some(view) = &mut self.reader {
            let change = view.touch(gesture, frame);
            return match change {
                Change::Exit => self.navigate(Intent::Library, frame),
                _ => change,
            };
        }
        if let Some(overview) = &mut self.overview {
            if overview.dashboard.visible() {
                return match gesture {
                    Gesture::Tap(x, y) => match overview.dashboard.tap(x, y) {
                        dashboard::Action::Pick => Change::Redraw,
                        dashboard::Action::Back => self.toggle_statistics(),
                        _ => Change::None,
                    },
                    _ => Change::None,
                };
            }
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
        if self.shelf.enabled {
            return self.shelf_touch(gesture, frame);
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
        if self.notebook.is_some() {
            return self.notebook_command(command, frame);
        }
        #[cfg(feature = "networking")]
        if let Some(panel) = &mut self.services {
            let effect = panel.command(command, &mut self.services_config);
            return self.apply_services_effect(effect, Some(frame));
        }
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
        if let Some(overview) = &mut self.overview {
            return match command {
                Command::Back | Command::Select => self.toggle_statistics(),
                _ => overview.dashboard.navigate(command),
            };
        }
        if let Some(view) = &mut self.reader {
            let change = view.command(command, frame);
            return match change {
                Change::Exit => self.navigate(Intent::Back, frame),
                _ => change,
            };
        }
        if self.shelf.modal() {
            return self.panel_command(command, frame);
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
        if self.shelf.enabled {
            if command == Command::Back
                && (self.catalog.active_collection().is_some()
                    || self.catalog.continue_only
                    || self.catalog.favourites_only
                    || self.catalog.finished_only)
            {
                self.catalog.clear_filters();
                return Change::Redraw;
            }
            if matches!(
                command,
                Command::Left | Command::Right | Command::Up | Command::Down | Command::Turn(_)
            ) {
                return self.shelf_move(command);
            }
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
        if !self.prepare_leave(crate::window::Departure::Open(path.clone())) {
            return Change::Opened;
        }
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
        match (self.open)(&path, frame, self.scale_percent, None) {
            Ok((id, view)) => {
                self.adopt_book(path, id, view);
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
