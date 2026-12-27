//! One foreground review and one cancellable worker. A folder selection
//! authorizes inspection only. Apply always consumes a specific preview.
mod books;
#[cfg(test)]
mod devices;
mod menu;
mod passages;
#[cfg(feature = "networking")]
mod pending;
mod position;
mod profile;
#[cfg(test)]
mod tests;

use super::*;
use crate::progress::statistics::{HistoryPreview, Statistics as ReaderStats};
use position::Book;
use profile::Profile;
use std::{
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    X4,
    Kindle,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::X4 => "X4 Pro",
            Self::Kindle => "Kindle",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::X4 => "x4-pro",
            Self::Kindle => "kindle",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Pick(Kind),
    Reconnect(Kind),
    Manage(Kind),
    Forget(Kind),
    Position,
    UseReader,
    UseDesktop,
    Marks,
    ChooseDeletions,
    ToggleDeletion(usize),
    ReviewDeletions,
    ApplyMarks(passages::Choice),
    Books,
    Send,
    SendAll,
    Receive,
    ApplyBooks,
    Titles,
    Toggle(usize),
    #[cfg(feature = "networking")]
    ReviewSync,
    #[cfg(feature = "networking")]
    Pending,
    #[cfg(feature = "networking")]
    Reopen(usize),
    Statistics,
    ApplyStatistics,
    Back,
    #[cfg(feature = "networking")]
    Sync,
}

#[derive(Clone)]
struct Folder {
    kind: Kind,
    device: Profile,
    library: PathBuf,
    sources: crate::library::sources::Sources,
    stats: Option<PathBuf>,
    book: Option<Book>,
}
impl Folder {
    fn check(&self) -> io::Result<()> {
        self.device.check()?;
        let root = &self.device.path;
        for path in self.stats.iter().chain(
            self.book
                .iter()
                .flat_map(|b| std::iter::once(&b.local).chain(b.previous.iter())),
        ) {
            profile::separate(root, path)?;
        }
        Ok(())
    }
    fn validate(&self) -> io::Result<()> {
        self.check()?;
        let path = &self.device.path;
        let named = |name: &str| {
            path.file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
        };
        let recognized = match self.kind {
            Kind::X4 => named("Sinopia"),
            Kind::Kindle => named("state"),
        };
        if !recognized
            && (named("Sinopia")
                || named("state")
                || !["annotations", "statistics"]
                    .iter()
                    .any(|s| path.join(s).symlink_metadata().is_ok_and(|m| m.is_dir())))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(())
    }
    fn passages(&self) -> io::Result<passages::Plan> {
        let b = self.book.as_ref().ok_or(io::ErrorKind::InvalidInput)?;
        // v1 recorded only a path. Keep it intact, but require a new
        // confirmed exchange before inferring any deletions on this mount.
        let id = self.device.agreement_id()?;
        let baseline = b
            .local
            .join("reader-exchange-v2")
            .join(self.kind.key())
            .join(id.to_string());
        passages::Plan::preview(&b.local, &self.device.path, &baseline, b.id)
    }
}

#[derive(Default)]
enum Page {
    #[default]
    Picker,
    Manage(Kind),
    Home,
    Positions(position::Plan),
    Marks(Box<passages::Plan>),
    Decisions(Box<passages::Plan>),
    Reviewed(Box<passages::Plan>),
    Books,
    Delivery(Box<books::Plan>, bool),
    History(Box<HistoryPreview>),
    #[cfg(feature = "networking")]
    Sync(position::Passage, position::Passage, &'static str),
    #[cfg(feature = "networking")]
    Pending(Vec<pending::Item>),
    Done([String; 4]),
}

enum Update {
    Connect(Folder, bool),
    Show(Page),
    ImportedPosition,
    Copied(books::Counts, bool),
}
struct Job {
    handle: JoinHandle<io::Result<Update>>,
    cancel: Arc<AtomicBool>,
    message: &'static str,
}
#[derive(Default)]
pub(in crate::library) struct Exchange {
    remembered: [Option<Profile>; 2],
    #[cfg(feature = "networking")]
    pending_count: usize,
    picking: Option<Kind>,
    titles: bool,
    folder: Option<Folder>,
    page: Page,
    pending: Option<Job>,
    error: Option<&'static str>,
}
impl Drop for Exchange {
    fn drop(&mut self) {
        if let Some(job) = &self.pending {
            job.cancel.store(true, Ordering::Relaxed)
        }
    }
}

impl Exchange {
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    fn start(
        &mut self,
        message: &'static str,
        work: impl FnOnce(&AtomicBool) -> io::Result<Update> + Send + 'static,
    ) {
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        self.error = None;
        match thread::Builder::new()
            .name("reader exchange".into())
            .spawn(move || work(&token))
        {
            Ok(handle) => {
                self.pending = Some(Job {
                    handle,
                    cancel,
                    message,
                })
            }
            Err(_) => self.error = Some("Cannot start reader exchange."),
        }
    }
    pub(super) fn back(&mut self) -> bool {
        if let Some(job) = &mut self.pending {
            job.cancel.store(true, Ordering::Relaxed);
            job.message = "Finishing current file…";
            return true;
        }
        self.error = None;
        self.picking = None;
        if self.titles {
            self.titles = false;
            return true;
        }
        self.page = match std::mem::take(&mut self.page) {
            Page::Picker => return false,
            Page::Home => {
                self.folder = None;
                Page::Picker
            }
            Page::Manage(_) => Page::Picker,
            #[cfg(feature = "networking")]
            Page::Sync(..) | Page::Pending(_) => Page::Picker,
            Page::Delivery(..) => Page::Books,
            Page::Decisions(plan) => Page::Marks(plan),
            Page::Reviewed(plan) => Page::Decisions(plan),
            _ => Page::Home,
        };
        true
    }

    fn run(&mut self, action: Action) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        if matches!(action, Action::ChooseDeletions | Action::ReviewDeletions) {
            self.page = match (action, std::mem::take(&mut self.page)) {
                (Action::ChooseDeletions, Page::Marks(p) | Page::Reviewed(p)) => Page::Decisions(p),
                (Action::ReviewDeletions, Page::Decisions(p)) => Page::Reviewed(p),
                (_, page) => page,
            };
            return;
        }
        if action == Action::Books {
            self.page = Page::Books;
            return;
        }
        let page = std::mem::replace(&mut self.page, Page::Home);
        let message = match action {
            Action::Send | Action::SendAll | Action::Receive => "Checking EPUBs… Back to stop",
            Action::ApplyBooks => "Copying books… Back to stop",
            Action::Statistics | Action::ApplyStatistics => "Checking history… Back to stop",
            Action::UseReader | Action::UseDesktop => "Saving position…",
            Action::ApplyMarks(_) => "Updating saved passages…",
            _ => "Comparing passages…",
        };
        self.start(message, move |cancel| {
            folder.check()?;
            if cancel.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let root = &folder.device.path;
            let stats = ReaderStats::new(folder.stats.clone());
            use Action::*;
            let next = match (action, page) {
                (Position, Page::Home) => {
                    Page::Positions(position::Plan::preview(&folder, cancel)?)
                }
                (UseReader | UseDesktop, Page::Positions(p)) => {
                    p.apply(&folder, action == UseReader, cancel)?;
                    if action == UseReader {
                        return Ok(Update::ImportedPosition);
                    }
                    Page::done("Reader position saved", "Open this EPUB on the reader.")
                }
                (Marks, Page::Home) => Page::Marks(Box::new(folder.passages()?)),
                (ApplyMarks(choice), Page::Marks(p) | Page::Reviewed(p)) => {
                    p.apply(choice)?;
                    Page::done("Passages updated", "Review again to compare copies.")
                }
                (Statistics, Page::Home) => {
                    match stats.preview_device(folder.kind.key(), root, cancel) {
                        Ok(preview) => Page::History(Box::new(preview)),
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound
                            ) =>
                        {
                            folder.check()?;
                            let detail = if e.kind() == io::ErrorKind::AlreadyExists {
                                "History linked to another reader"
                            } else {
                                "No reading history found"
                            };
                            Page::Done([
                                "Reading statistics".into(),
                                detail.into(),
                                "Nothing imported.".into(),
                                String::new(),
                            ])
                        }
                        Err(e) => return Err(e),
                    }
                }
                (ApplyStatistics, Page::History(p)) => {
                    stats.apply_device(&p, cancel)?;
                    Page::Done(menu::history(&p, true))
                }
                (Send | SendAll | Receive, Page::Books) => {
                    let selected = if action == Send {
                        let b = folder.book.as_ref().ok_or(io::ErrorKind::InvalidInput)?;
                        Some((b.path.as_path(), b.id))
                    } else {
                        None
                    };
                    let import = action == Receive;
                    let plan = books::Plan::preview_sources(
                        &folder.library,
                        &folder.sources,
                        root,
                        folder.kind == Kind::Kindle,
                        import,
                        selected,
                        cancel,
                    )?;
                    Page::Delivery(Box::new(plan), import)
                }
                (ApplyBooks, Page::Delivery(plan, import)) => {
                    return Ok(Update::Copied(plan.apply(cancel)?, import));
                }
                _ => return Err(io::ErrorKind::InvalidInput.into()),
            };
            Ok(Update::Show(next))
        })
    }
}

impl<'a, F: FnMut(&Path, &Frame, u16, Option<sinopia_core::BookId>) -> Result<Opened<'a>>>
    Browser<'a, F>
{
    pub(super) fn show_exchange(&mut self) -> Change {
        self.shelf.show(Some(Panel::Devices));
        #[cfg(feature = "networking")]
        {
            self.shelf.exchange.pending_count = self.pending_books().len();
        }
        if let Some(state) = &self.state {
            self.shelf.exchange.remembered =
                [Kind::X4, Kind::Kindle].map(|kind| Profile::load(state, kind));
        }
        Change::Redraw
    }

    fn exchange_book(&self) -> Option<Book> {
        let b = self.catalog.selected()?;
        let path = b.locations.iter().find(|p| {
            p.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("epub"))
        })?;
        #[cfg(test)]
        let (local, previous) = (self.shelf.cache.progress.clone()?, None);
        #[cfg(not(test))]
        let (local, previous) = crate::progress::progress_dirs()?;
        Some(Book {
            id: b.id?,
            path: path.clone(),
            local,
            previous,
        })
    }

    pub(in crate::library) fn review_reader(&mut self, path: &Path) -> Change {
        let Some(kind) = self.shelf.exchange.picking.take() else {
            return Change::None;
        };
        self.connect(kind, path.to_owned(), None)
    }

    fn connect(&mut self, kind: Kind, path: PathBuf, expected: Option<Profile>) -> Change {
        if self.shelf.panel != Some(Panel::Devices) || self.shelf.exchange.busy() {
            return Change::None;
        }
        let book = self.exchange_book();
        let stats = self.statistics.directory();
        let library = self.catalog.root().to_path_buf();
        let sources = self.catalog.sources.clone();
        let state = self.state.clone();
        self.shelf.focus = 0;
        self.shelf
            .exchange
            .start("Checking reader folder…", move |cancel| {
                let device = Profile::inspect(&path)?;
                if expected.as_ref().is_some_and(|p| *p != device) {
                    return Err(io::ErrorKind::NotFound.into());
                }
                let folder = Folder {
                    kind,
                    device,
                    library,
                    sources,
                    stats,
                    book,
                };
                folder.validate()?;
                let mut remembered = false;
                if let Some(dir) = state {
                    profile::separate(&folder.device.path, &dir)?;
                    if let Some(other) = Profile::load(
                        &dir,
                        if kind == Kind::X4 {
                            Kind::Kindle
                        } else {
                            Kind::X4
                        },
                    ) && other.path == folder.device.path
                    {
                        return Err(io::ErrorKind::AlreadyExists.into());
                    }
                    if cancel.load(Ordering::Relaxed) {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                    remembered = expected.is_some() || folder.device.remember(&dir, kind).is_ok();
                }
                Ok(Update::Connect(folder, remembered))
            });
        Change::Redraw
    }

    pub(in crate::library) fn advance_exchange(&mut self) -> bool {
        let ex = &mut self.shelf.exchange;
        if !ex.pending.as_ref().is_some_and(|j| j.handle.is_finished()) {
            return false;
        }
        let job = ex.pending.take().unwrap();
        let outcome = job
            .handle
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("worker stopped")));
        self.shelf.focus = 0;
        match outcome {
            Ok(Update::Connect(folder, remembered)) => {
                if remembered {
                    ex.remembered[folder.kind as usize] = Some(folder.device.clone())
                } else {
                    ex.error = Some("Connected once · path not saved")
                }
                ex.folder = Some(folder);
                ex.page = Page::Home;
            }
            Ok(Update::Show(page)) => ex.page = page,
            Ok(Update::Copied(counts, import)) => {
                ex.page = Page::Done(menu::books(counts, import, true));
                if import {
                    self.shelf.cache.clear();
                    self.catalog.rescan()
                }
            }
            Ok(Update::ImportedPosition) => {
                if let Some(b) = ex.folder.as_ref().and_then(|f| f.book.as_ref()) {
                    self.shelf.cache.forget(&b.path, b.id);
                    self.catalog.opened(&b.path, b.id);
                }
                ex.page = Page::done("Desktop position saved", "Open the book to resume here.");
            }
            Err(e) => {
                use io::ErrorKind::*;
                ex.error = Some(match e.kind() {
                    Interrupted => "Stopped · review again to finish",
                    WouldBlock => "Busy or pending save · reopen book",
                    AlreadyExists if ex.folder.is_none() => "Already linked to another reader",
                    AlreadyExists => "Save changed · review again",
                    FileTooLarge => "Too many files · use a smaller folder",
                    InvalidData => "Data changed or invalid · review again",
                    Unsupported => "This transfer is unavailable",
                    NotConnected => "Reconnect watched folders to receive",
                    NotFound | NotADirectory => "Folder missing or changed · reselect",
                    InvalidInput => "Check the reader and library folders",
                    PermissionDenied => "Check folder permissions",
                    _ => "Transfer incomplete · review again",
                });
                if ex.folder.is_some() {
                    ex.page = Page::Home;
                    self.shelf.cache.clear();
                    self.catalog.rescan();
                }
            }
        }
        true
    }

    pub(super) fn exchange_action(&mut self, action: Action, _frame: &Frame) -> Change {
        #[cfg(feature = "networking")]
        let frame = _frame;
        if self.shelf.exchange.busy() {
            return Change::None;
        }
        if let Action::ToggleDeletion(i) = action
            && let Page::Decisions(plan) = &mut self.shelf.exchange.page
        {
            if plan.toggle_deletion(i) {
                self.shelf.focus = i + 1;
            }
            return Change::Redraw;
        }
        if let Action::Toggle(i) = action
            && let Page::Delivery(plan, ..) = &mut self.shelf.exchange.page
        {
            plan.toggle(i);
            self.shelf.focus = i;
            return Change::Redraw;
        }
        self.shelf.focus = 0;
        let ex = &mut self.shelf.exchange;
        ex.error = None;
        ex.picking = None;
        match action {
            Action::Back => return self.panel_back(),
            Action::Titles => ex.titles = true,
            Action::Manage(kind) => ex.page = Page::Manage(kind),
            Action::Forget(kind) => {
                if self
                    .state
                    .as_ref()
                    .is_some_and(|dir| Profile::forget(dir, kind).is_ok())
                {
                    ex.remembered[kind as usize] = None;
                    ex.page = Page::Picker;
                } else {
                    ex.error = Some("Cannot forget reader folder.")
                }
            }
            Action::Reconnect(kind) => {
                let Some(profile) = ex.remembered[kind as usize].clone() else {
                    return Change::None;
                };
                return self.connect(kind, profile.path.clone(), Some(profile));
            }
            Action::Pick(kind) => {
                ex.picking = Some(kind);
                #[cfg(target_os = "macos")]
                if !sinopia_appkit::choose_reader_folder() {
                    ex.error = Some("Cannot open folder picker.")
                }
                #[cfg(not(target_os = "macos"))]
                match (self.pick_folder)() {
                    crate::launcher::Picked::Path(path) => return self.review_reader(&path),
                    crate::launcher::Picked::Cancelled => (),
                    _ => ex.error = Some("Cannot open folder picker."),
                }
            }
            #[cfg(feature = "networking")]
            Action::Pending => {
                return self.show_pending();
            }
            #[cfg(feature = "networking")]
            Action::Reopen(index) => {
                return self.reopen_pending(index, frame);
            }
            #[cfg(feature = "networking")]
            Action::Sync => {
                let Some(book) = self.exchange_book() else {
                    self.shelf.exchange.error = Some("Select an EPUB to see sync status.");
                    return Change::Redraw;
                };
                let config = &self.services_config;
                let account = config
                    .sync_origin
                    .as_ref()
                    .zip(config.sync_auth.as_ref())
                    .map(|(origin, (user, _))| position::Account {
                        origin: origin.clone(),
                        service: config.sync_service,
                        user: user.clone(),
                        automatic: config.automatic_sync(),
                    });
                self.shelf
                    .exchange
                    .start("Checking saved positions…", move |cancel| {
                        let (a, b, msg) = position::sync(&book, account, cancel)?;
                        Ok(Update::Show(Page::Sync(a, b, msg)))
                    })
            }
            _ => ex.run(action),
        }
        Change::Redraw
    }
}
