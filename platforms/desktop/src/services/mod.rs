//! Protocol-first OPDS Catalog (`O`) and KOReader Sync (`K`) overlays for the
//! standalone Desktop reader, with an optional 1-step BookOrbit quick-setup
//! preset.

#[cfg(target_os = "macos")]
mod accessibility;
pub mod catalog;
pub mod config;
mod desktop;
pub mod field;
pub mod sync;
#[cfg(test)]
mod tests;

use self::{
    catalog::{CatalogItem, CatalogSession},
    config::SessionConfig,
    field::TextField,
    sync::{ProgressDirs, ReviewSummary, SyncCandidate, SyncCommand, SyncEvent, WorkerRequest},
};
use crate::DEFAULT_FONT;
use sinopia::networking::{Cancellation, MAX_URL, Url};
use sinopia_core::{
    BookId, Frame, ReadingPosition,
    controls::{Command, draw_list, move_focus},
    touch::{self, Direction, Gesture},
};
use sinopia_kosync::Service;
use sinopia_reader::sync::manual::Choice;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
};
use winit::keyboard::{Key, NamedKey};

const PAGE_SIZE: usize = 7;
type ServicePage = sinopia_reader::opds::browse::Page<PAGE_SIZE>;

/// Which top-level protocol surface opened the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceEntry {
    Opds,
    Sync,
}

/// Information supplied by the host (`Browser` or `Launcher`) when opening a
/// service overlay.
#[derive(Clone, Default)]
pub struct HostContext {
    pub library_dir: Option<PathBuf>,
    pub active_book: Option<SyncCandidate>,
    pub library_epubs: Vec<SyncCandidate>,
    pub progress_dirs: Option<ProgressDirs>,
}

/// Side effect returned by `ServicesPanel` for the host to apply.
#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    PendingSync,
    None,
    Redraw,
    Closed,
    Downloaded {
        path: PathBuf,
        open_after: bool,
    },
    Restored {
        book: BookId,
        position: ReadingPosition,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AuthService {
    Opds,
    KoReader,
}

impl AuthService {
    fn label(self) -> &'static str {
        match self {
            Self::Opds => "OPDS",
            Self::KoReader => "KOReader",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PresetReturn {
    OpdsSettings,
    SyncSettings,
}

#[derive(Clone)]
enum PendingTarget {
    None,
    StartSync(SyncCandidate),
}

enum WorkerResult {
    OpdsSignIn {
        user: String,
        password: String,
        result: Result<CatalogSession, String>,
    },
    SyncSignIn {
        user: String,
        password: String,
        result: Result<(), String>,
        after: PendingTarget,
    },
    CatalogOpened(Result<CatalogSession, String>),
    CatalogUpdated {
        session: CatalogSession,
        result: Result<(), String>,
    },
    Downloaded {
        session: CatalogSession,
        open_after: bool,
        result: Result<PathBuf, String>,
    },
}

enum InFlight {
    Task {
        cancel: Cancellation,
        rx: Receiver<WorkerResult>,
    },
    Sync {
        cancel: Cancellation,
        tx: Sender<SyncCommand>,
        rx: Receiver<SyncEvent>,
    },
}

impl InFlight {
    fn cancel(&self) {
        match self {
            Self::Task { cancel, .. } | Self::Sync { cancel, .. } => cancel.cancel(),
        }
    }
}

enum NoteNext {
    Close,
    OpdsSettings,
    SyncSettings,
    SyncPickBook,
    Catalog,
    OpdsUrlInput(String),
    SyncServerInput {
        value: String,
        service: Service,
        after: PendingTarget,
    },
    BookOrbitPresetInput {
        value: String,
        return_to: PresetReturn,
        after: PendingTarget,
    },
}

enum Screen {
    OpdsSettings {
        focus: usize,
    },
    OpdsUrlInput {
        field: TextField,
        focus: usize,
    },
    OpdsUrlConfirm {
        url: String,
        focus: usize,
    },
    SyncSettings {
        focus: usize,
        after: PendingTarget,
    },
    SyncServerSettings {
        focus: usize,
    },
    SyncEnable {
        focus: usize,
        return_to: usize,
    },
    SyncServerInput {
        field: TextField,
        service: Service,
        focus: usize,
        after: PendingTarget,
    },
    SyncServerConfirm {
        origin: String,
        service: Service,
        focus: usize,
        after: PendingTarget,
    },
    BookOrbitPresetInput {
        field: TextField,
        focus: usize,
        return_to: PresetReturn,
        after: PendingTarget,
    },
    BookOrbitPresetConfirm {
        origin: String,
        focus: usize,
        return_to: PresetReturn,
        after: PendingTarget,
    },
    AuthUser {
        service: AuthService,
        field: TextField,
        focus: usize,
        after: PendingTarget,
    },
    AuthPass {
        service: AuthService,
        user: String,
        field: TextField,
        focus: usize,
        after: PendingTarget,
    },
    AuthConfirm {
        service: AuthService,
        user: String,
        password: String,
        focus: usize,
        after: PendingTarget,
    },
    Catalog {
        focus: usize,
    },
    CatalogSearch {
        field: TextField,
        focus: usize,
    },
    DownloadPrompt {
        title: String,
        author: String,
        url: Url,
        focus: usize,
    },
    SyncPickBook {
        books: Vec<SyncCandidate>,
        focus: usize,
    },
    SyncReview {
        summary: ReviewSummary,
        focus: usize,
    },
    SyncConfirmPush {
        summary: ReviewSummary,
        choice: Choice,
        focus: usize,
    },
    SyncUndo {
        book_title: String,
        focus: usize,
    },
    Busy {
        title: String,
        message: String,
    },
    Note {
        title: String,
        message: String,
        next: NoteNext,
    },
}

// The catalog keeps all paths of one title adjacent. Check just the two
// neighbors so a page boundary never hides that another copy exists.
fn grouped_copy(books: &[SyncCandidate], i: usize) -> Option<&SyncCandidate> {
    let current = books.get(i)?;
    let id = current.expected_id?;
    let next = books.get(i + 1);
    let previous = i.checked_sub(1).and_then(|index| books.get(index));
    [previous, next]
        .into_iter()
        .flatten()
        .any(|b| b.expected_id == Some(id))
        .then_some(current)
}

struct RenderedList {
    title: String,
    info: Vec<String>,
    // Only the visible page is materialized. Selection and tap indices are global.
    actions: Vec<String>,
    selected: Option<usize>,
    page_start: usize,
}

impl RenderedList {
    fn visible_rows(&self) -> (Vec<String>, usize) {
        let mut rows = self.info.clone();
        let info_len = rows.len();
        let end = self.page_start + self.actions.len();
        rows.extend(self.actions.iter().cloned());
        let focus = match self.selected {
            Some(sel) if sel >= self.page_start && sel < end => info_len + (sel - self.page_start),
            _ => rows.len(),
        };
        (rows, focus)
    }

    fn map_tap(&self, frame: &Frame, x: u16, y: u16) -> Option<usize> {
        let (rows, _) = self.visible_rows();
        let row = touch::list_row(frame, rows.len(), x, y)?;
        let action_offset = row.checked_sub(self.info.len())?;
        (action_offset < self.actions.len()).then_some(self.page_start + action_offset)
    }
}

pub struct ServicesPanel {
    layout: std::cell::RefCell<Option<desktop::Layout>>,
    entry: ServiceEntry,
    context: HostContext,
    catalog: Option<CatalogSession>,
    active_sync_title: Option<String>,
    sync_status: Option<&'static str>,
    pending_count: usize,
    screen: Screen,
    worker: Option<InFlight>,
}

impl ServicesPanel {
    /// Open the OPDS Catalog overlay directly: starts loading the configured
    /// feed immediately, or opens OPDS setup if unconfigured.
    pub fn open_opds(context: HostContext, config: &SessionConfig) -> Self {
        let mut panel = Self {
            layout: Default::default(),
            entry: ServiceEntry::Opds,
            context,
            catalog: None,
            active_sync_title: None,
            sync_status: None,
            pending_count: 0,
            screen: Screen::OpdsSettings { focus: 0 },
            worker: None,
        };
        if config.opds_url.is_some() {
            panel.spawn_open_catalog(config);
        }
        panel
    }

    /// Opening settings must stay offline, even when an account and an
    /// active book are available. Review is the first explicit action.
    pub fn open_sync(context: HostContext, _config: &SessionConfig) -> Self {
        Self {
            layout: Default::default(),
            entry: ServiceEntry::Sync,
            context,
            catalog: None,
            active_sync_title: None,
            sync_status: None,
            pending_count: 0,
            screen: Screen::SyncSettings {
                focus: 0,
                after: PendingTarget::None,
            },
            worker: None,
        }
    }

    pub(crate) fn set_pending_count(&mut self, count: usize) {
        self.pending_count = count;
    }

    pub fn set_sync_status(&mut self, message: &'static str) {
        self.sync_status = Some(message);
    }

    /// Stays true through worker cancellation, review, undo and dismissal.
    /// The host must not apply a stale automatic result after a manual check.
    pub fn reviewed_sync(&self) -> bool {
        self.active_sync_title.is_some()
    }

    /// Open KOReader Sync directly for one specific EPUB candidate.
    pub fn open_sync_for(
        target: SyncCandidate,
        context: HostContext,
        config: &SessionConfig,
    ) -> Self {
        let mut panel = Self::open_sync(context, config);
        panel.start_sync_flow(target, config);
        panel
    }

    /// The host has narrowed the list to copies of one title. Do not
    /// start a worker or pick a fingerprint until a file is selected.
    pub fn choose_sync_copy(context: HostContext, config: &SessionConfig) -> Self {
        let mut panel = Self::open_sync(context, config);
        panel.screen = Screen::SyncPickBook {
            books: panel.context.library_epubs.clone(),
            focus: 0,
        };
        panel
    }

    pub fn entry(&self) -> ServiceEntry {
        self.entry
    }

    pub fn cancel_in_flight(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.cancel();
        }
    }

    pub fn pending_work(&self) -> bool {
        self.worker.is_some()
    }

    pub fn text_input_focused(&self) -> bool {
        matches!(
            self.screen,
            Screen::OpdsUrlInput { .. }
                | Screen::SyncServerInput { .. }
                | Screen::BookOrbitPresetInput { .. }
                | Screen::AuthUser { .. }
                | Screen::AuthPass { .. }
                | Screen::CatalogSearch { .. }
        )
    }

    fn prefix(&self) -> &'static str {
        match self.entry {
            ServiceEntry::Opds => "OPDS",
            ServiceEntry::Sync => "KOReader sync",
        }
    }

    pub fn title(&self, config: &SessionConfig) -> String {
        match &self.screen {
            Screen::OpdsSettings { .. } => {
                let feed = config.opds_url.as_deref().unwrap_or("Not configured");
                let exit = if self.catalog.is_some() {
                    "Esc back"
                } else {
                    "Esc close"
                };
                format!("OPDS catalog  •  {feed}  •  ↑ ↓ select  •  Enter open  •  {exit}")
            }
            Screen::OpdsUrlInput { field, .. } => format!(
                "OPDS feed URL “{}”  •  Enter continue  •  Ctrl+U clear  •  Esc cancel",
                field.value()
            ),
            Screen::OpdsUrlConfirm { url, .. } => {
                format!("OPDS catalog  •  Save {url}?  •  Enter select  •  Esc cancel")
            }
            Screen::SyncSettings { .. } => {
                let server = config.sync_origin.as_deref().unwrap_or("Not configured");
                let mode = config::mode_label(config.sync_service);
                format!(
                    "KOReader sync  •  {server} ({mode})  •  ↑ ↓ select  •  Enter open  •  Esc close"
                )
            }
            Screen::SyncEnable { .. } => "Automatic sync  •  Enter select  •  Esc cancel".into(),
            Screen::SyncServerSettings { .. } => {
                "KOReader sync server  •  Enter select  •  Esc back".into()
            }
            Screen::SyncServerInput { field, .. } => format!(
                "Sync server “{}”  •  Enter continue  •  Ctrl+U clear  •  Esc cancel",
                field.value()
            ),
            Screen::SyncServerConfirm { origin, .. } => {
                format!("KOReader sync  •  Save {origin}?  •  Enter select  •  Esc cancel")
            }
            Screen::BookOrbitPresetInput { field, .. } => format!(
                "Quick setup: BookOrbit “{}”  •  Enter continue  •  Ctrl+U clear  •  Esc cancel",
                field.value()
            ),
            Screen::BookOrbitPresetConfirm { origin, .. } => {
                format!("Quick setup: BookOrbit  •  Save {origin}?  •  Enter select  •  Esc cancel")
            }
            Screen::AuthUser { service, field, .. } => format!(
                "{} username “{}”  •  Enter next  •  Ctrl+U clear  •  Esc cancel",
                service.label(),
                field.value()
            ),
            Screen::AuthPass { service, .. } => format!(
                "{} password (hidden)  •  Enter next  •  Ctrl+U clear  •  Esc cancel",
                service.label()
            ),
            Screen::AuthConfirm { service, .. } => format!(
                "{} sign-in  •  Enter select  •  Esc cancel",
                service.label()
            ),
            Screen::Catalog { .. } => {
                let name = self.catalog.as_ref().map_or("OPDS Catalog", |c| c.title());
                format!("OPDS  •  {name}  •  ↑ ↓ select  •  ← → page  •  Enter open  •  Esc back")
            }
            Screen::CatalogSearch { field, .. } => format!(
                "Search OPDS “{}”  •  Enter search  •  Ctrl+U clear  •  Esc cancel",
                field.value()
            ),
            Screen::DownloadPrompt { title, .. } => {
                format!("Download “{title}”  •  Enter select  •  Esc cancel")
            }
            Screen::SyncPickBook { books, focus } => match grouped_copy(books, *focus) {
                Some(copy) => format!("KOReader sync  •  Choose a copy  •  {}", copy.title),
                None => "KOReader sync  •  Choose an EPUB  •  Enter check  •  Esc back".into(),
            },
            Screen::SyncReview { summary, .. } => format!(
                "KOReader sync  •  {}  •  ↑ ↓ select  •  Enter choose  •  Esc keep",
                summary.book_title
            ),
            Screen::SyncConfirmPush { .. } => {
                "Confirm sync upload  •  Enter select  •  Esc cancel".into()
            }
            Screen::SyncUndo { book_title, .. } => {
                format!("KOReader sync  •  {book_title} restored  •  Keep or Undo")
            }
            Screen::Busy { title, .. } => format!("{}  •  {title}  •  Esc cancel", self.prefix()),
            Screen::Note { title, .. } => {
                format!("{}  •  {title}  •  Enter or Esc continue", self.prefix())
            }
        }
    }

    pub fn draw(&self, frame: &mut Frame, config: &SessionConfig) {
        let view = self.build_view(config);
        let (rows, focus) = view.visible_rows();
        let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
        if let Err(error) = draw_list(frame, DEFAULT_FONT, &view.title, &refs, focus) {
            eprintln!("sinopia: cannot draw service panel: {error}");
        }
    }

    /// Poll any background network or sync worker.
    pub fn advance(&mut self, config: &mut SessionConfig) -> Effect {
        let Some(worker) = self.worker.take() else {
            return Effect::None;
        };
        match worker {
            InFlight::Task { cancel, rx } => match rx.try_recv() {
                Ok(result) => self.handle_worker_result(result, config),
                Err(TryRecvError::Empty) => {
                    self.worker = Some(InFlight::Task { cancel, rx });
                    Effect::None
                }
                Err(TryRecvError::Disconnected) => {
                    self.screen = Screen::Note {
                        title: "Operation interrupted".into(),
                        message: "The background request ended unexpectedly.".into(),
                        next: self.fallback_note_next(),
                    };
                    Effect::Redraw
                }
            },
            InFlight::Sync { cancel, tx, rx } => match rx.try_recv() {
                Ok(event) => self.handle_sync_event(event, cancel, tx, rx),
                Err(TryRecvError::Empty) => {
                    self.worker = Some(InFlight::Sync { cancel, tx, rx });
                    Effect::None
                }
                Err(TryRecvError::Disconnected) => {
                    if matches!(self.screen, Screen::Busy { .. }) {
                        self.screen = Screen::Note {
                            title: "Sync ended".into(),
                            message: "Sync review closed.".into(),
                            next: self.sync_done_next(),
                        };
                        Effect::Redraw
                    } else {
                        Effect::None
                    }
                }
            },
        }
    }

    pub fn text_key(&mut self, key: &Key, config: &mut SessionConfig) -> Effect {
        match key {
            Key::Named(NamedKey::Escape) => return self.command(Command::Back, config),
            Key::Named(NamedKey::Enter) => return self.submit_text_field(),
            Key::Named(NamedKey::ArrowUp) => return self.command(Command::Up, config),
            Key::Named(NamedKey::ArrowDown) => return self.command(Command::Down, config),
            _ => {}
        }
        if self.text_field().is_some_and(|field| field.edit(key)) {
            Effect::Redraw
        } else {
            Effect::None
        }
    }

    pub fn paste_text(&mut self, text: &str) -> Effect {
        if self.text_field().is_some_and(|field| field.insert(text)) {
            Effect::Redraw
        } else {
            Effect::None
        }
    }

    fn text_field(&mut self) -> Option<&mut TextField> {
        match &mut self.screen {
            Screen::OpdsUrlInput { field, .. }
            | Screen::SyncServerInput { field, .. }
            | Screen::BookOrbitPresetInput { field, .. }
            | Screen::AuthUser { field, .. }
            | Screen::AuthPass { field, .. }
            | Screen::CatalogSearch { field, .. } => Some(field),
            _ => None,
        }
    }

    pub fn touch(&mut self, gesture: Gesture, frame: &Frame, config: &mut SessionConfig) -> Effect {
        match gesture {
            Gesture::Swipe(Direction::Up) => self.command(Command::Right, config),
            Gesture::Swipe(Direction::Down) => self.command(Command::Left, config),
            Gesture::Tap(x, y) => {
                if self.layout.get_mut().is_some() {
                    return self.click(x, y, frame, config);
                }
                if matches!(self.screen, Screen::Busy { .. }) {
                    return Effect::None;
                }
                let view = self.build_view(config);
                let Some(index) = view.map_tap(frame, x, y) else {
                    return Effect::None;
                };
                self.set_focus(index);
                self.activate(index, config)
            }
            _ => Effect::None,
        }
    }

    pub fn command(&mut self, command: Command, config: &mut SessionConfig) -> Effect {
        if matches!(self.screen, Screen::Busy { .. }) {
            if command == Command::Back {
                self.cancel_in_flight();
                self.screen = Screen::Note {
                    title: "Cancelled".into(),
                    message: "Operation cancelled.".into(),
                    next: self.fallback_note_next(),
                };
                return Effect::Redraw;
            }
            return Effect::None;
        }

        match command {
            Command::Back => self.go_back(),
            Command::Select => {
                let focus = self.current_focus();
                self.activate(focus, config)
            }
            Command::Up | Command::Down => {
                let count = self.action_count(config);
                if count == 0 {
                    return Effect::None;
                }
                let current = self.current_focus();
                let next = move_focus(current, count, command);
                if next == current {
                    return Effect::None;
                }
                self.set_focus(next);
                Effect::Redraw
            }
            Command::Left | Command::Right => {
                let count = self.action_count(config);
                let page = ServicePage::new(count, self.current_focus());
                let Some(start) = (if command == Command::Right {
                    page.next()
                } else {
                    page.previous()
                }) else {
                    return Effect::None;
                };
                self.set_focus(start);
                Effect::Redraw
            }
            Command::Menu | Command::Turn(_) => Effect::None,
        }
    }

    fn fallback_note_next(&self) -> NoteNext {
        match self.entry {
            ServiceEntry::Opds => {
                if self.catalog.is_some() {
                    NoteNext::Catalog
                } else {
                    NoteNext::OpdsSettings
                }
            }
            ServiceEntry::Sync => NoteNext::SyncSettings,
        }
    }

    fn sync_done_next(&self) -> NoteNext {
        if self.context.active_book.is_none() && !self.context.library_epubs.is_empty() {
            NoteNext::SyncPickBook
        } else {
            NoteNext::Close
        }
    }

    fn go_back(&mut self) -> Effect {
        match &self.screen {
            Screen::OpdsSettings { .. } => {
                if self.catalog.is_some() {
                    self.screen = Screen::Catalog { focus: 0 };
                    Effect::Redraw
                } else {
                    self.cancel_in_flight();
                    Effect::Closed
                }
            }
            Screen::OpdsUrlInput { .. } | Screen::OpdsUrlConfirm { .. } => {
                self.screen = Screen::OpdsSettings { focus: 0 };
                Effect::Redraw
            }
            Screen::SyncSettings { .. } => {
                self.cancel_in_flight();
                Effect::Closed
            }
            Screen::SyncEnable { return_to, .. } => {
                self.screen = Screen::SyncSettings {
                    focus: *return_to,
                    after: PendingTarget::None,
                };
                Effect::Redraw
            }
            Screen::SyncServerSettings { .. } => {
                self.screen = Screen::SyncSettings {
                    focus: 0,
                    after: PendingTarget::None,
                };
                Effect::Redraw
            }
            Screen::SyncServerInput { after, .. } | Screen::SyncServerConfirm { after, .. } => {
                let after = after.clone();
                self.screen = Screen::SyncSettings { focus: 0, after };
                Effect::Redraw
            }
            Screen::BookOrbitPresetInput {
                return_to, after, ..
            }
            | Screen::BookOrbitPresetConfirm {
                return_to, after, ..
            } => {
                let return_to = *return_to;
                let after = after.clone();
                self.screen = match return_to {
                    PresetReturn::OpdsSettings => Screen::OpdsSettings { focus: 0 },
                    PresetReturn::SyncSettings => Screen::SyncSettings { focus: 0, after },
                };
                Effect::Redraw
            }
            Screen::AuthUser { service, .. }
            | Screen::AuthPass { service, .. }
            | Screen::AuthConfirm { service, .. } => {
                self.screen = match service {
                    AuthService::Opds => Screen::OpdsSettings { focus: 0 },
                    AuthService::KoReader => Screen::SyncSettings {
                        focus: 0,
                        after: PendingTarget::None,
                    },
                };
                Effect::Redraw
            }
            Screen::Catalog { .. } => {
                if let Some(session) = &mut self.catalog
                    && session.go_back()
                {
                    self.screen = Screen::Catalog {
                        focus: session.focus,
                    };
                    Effect::Redraw
                } else {
                    self.cancel_in_flight();
                    Effect::Closed
                }
            }
            Screen::CatalogSearch { .. } | Screen::DownloadPrompt { .. } => {
                self.screen = if let Some(session) = &self.catalog {
                    Screen::Catalog {
                        focus: session.focus,
                    }
                } else {
                    Screen::OpdsSettings { focus: 0 }
                };
                Effect::Redraw
            }
            Screen::SyncPickBook { .. } => {
                self.screen = Screen::SyncSettings {
                    focus: 0,
                    after: PendingTarget::None,
                };
                Effect::Redraw
            }
            Screen::SyncReview { .. } | Screen::SyncUndo { .. } => {
                self.send_sync_command(SyncCommand::Keep);
                self.worker = None;
                if self.context.active_book.is_none() && !self.context.library_epubs.is_empty() {
                    self.screen = Screen::SyncPickBook {
                        books: self.context.library_epubs.clone(),
                        focus: 0,
                    };
                    Effect::Redraw
                } else {
                    Effect::Closed
                }
            }
            Screen::SyncConfirmPush { summary, .. } => {
                let summary = summary.clone();
                self.screen = Screen::SyncReview { summary, focus: 0 };
                Effect::Redraw
            }
            Screen::Note { next, .. } => match next {
                NoteNext::Close => {
                    self.cancel_in_flight();
                    Effect::Closed
                }
                NoteNext::OpdsSettings => {
                    self.screen = Screen::OpdsSettings { focus: 0 };
                    Effect::Redraw
                }
                NoteNext::SyncSettings => {
                    self.screen = Screen::SyncSettings {
                        focus: 0,
                        after: PendingTarget::None,
                    };
                    Effect::Redraw
                }
                NoteNext::SyncPickBook => {
                    if !self.context.library_epubs.is_empty() {
                        self.screen = Screen::SyncPickBook {
                            books: self.context.library_epubs.clone(),
                            focus: 0,
                        };
                    } else {
                        self.screen = Screen::SyncSettings {
                            focus: 0,
                            after: PendingTarget::None,
                        };
                    }
                    Effect::Redraw
                }
                NoteNext::Catalog => {
                    self.screen = if self.catalog.is_some() {
                        Screen::Catalog { focus: 0 }
                    } else {
                        Screen::OpdsSettings { focus: 0 }
                    };
                    Effect::Redraw
                }
                NoteNext::OpdsUrlInput(value) => {
                    self.screen = Screen::OpdsUrlInput {
                        field: TextField::new(value.clone(), false, MAX_URL),
                        focus: 0,
                    };
                    Effect::Redraw
                }
                NoteNext::SyncServerInput {
                    value,
                    service,
                    after,
                } => {
                    self.screen = Screen::SyncServerInput {
                        field: TextField::new(value.clone(), false, 512),
                        service: *service,
                        focus: 0,
                        after: after.clone(),
                    };
                    Effect::Redraw
                }
                NoteNext::BookOrbitPresetInput {
                    value,
                    return_to,
                    after,
                } => {
                    self.screen = Screen::BookOrbitPresetInput {
                        field: TextField::new(value.clone(), false, 512),
                        focus: 0,
                        return_to: *return_to,
                        after: after.clone(),
                    };
                    Effect::Redraw
                }
            },
            Screen::Busy { .. } => Effect::None,
        }
    }

    fn current_focus(&self) -> usize {
        match &self.screen {
            Screen::OpdsSettings { focus }
            | Screen::OpdsUrlInput { focus, .. }
            | Screen::OpdsUrlConfirm { focus, .. }
            | Screen::SyncSettings { focus, .. }
            | Screen::SyncEnable { focus, .. }
            | Screen::SyncServerSettings { focus }
            | Screen::SyncServerInput { focus, .. }
            | Screen::SyncServerConfirm { focus, .. }
            | Screen::BookOrbitPresetInput { focus, .. }
            | Screen::BookOrbitPresetConfirm { focus, .. }
            | Screen::AuthUser { focus, .. }
            | Screen::AuthPass { focus, .. }
            | Screen::AuthConfirm { focus, .. }
            | Screen::Catalog { focus }
            | Screen::CatalogSearch { focus, .. }
            | Screen::DownloadPrompt { focus, .. }
            | Screen::SyncPickBook { focus, .. }
            | Screen::SyncReview { focus, .. }
            | Screen::SyncConfirmPush { focus, .. }
            | Screen::SyncUndo { focus, .. } => *focus,
            Screen::Busy { .. } | Screen::Note { .. } => 0,
        }
    }

    fn set_focus(&mut self, value: usize) {
        match &mut self.screen {
            Screen::OpdsSettings { focus }
            | Screen::OpdsUrlInput { focus, .. }
            | Screen::OpdsUrlConfirm { focus, .. }
            | Screen::SyncSettings { focus, .. }
            | Screen::SyncEnable { focus, .. }
            | Screen::SyncServerSettings { focus }
            | Screen::SyncServerInput { focus, .. }
            | Screen::SyncServerConfirm { focus, .. }
            | Screen::BookOrbitPresetInput { focus, .. }
            | Screen::BookOrbitPresetConfirm { focus, .. }
            | Screen::AuthUser { focus, .. }
            | Screen::AuthPass { focus, .. }
            | Screen::AuthConfirm { focus, .. }
            | Screen::Catalog { focus }
            | Screen::CatalogSearch { focus, .. }
            | Screen::DownloadPrompt { focus, .. }
            | Screen::SyncPickBook { focus, .. }
            | Screen::SyncReview { focus, .. }
            | Screen::SyncConfirmPush { focus, .. }
            | Screen::SyncUndo { focus, .. } => *focus = value,
            Screen::Busy { .. } | Screen::Note { .. } => {}
        }
    }

    fn paged_count(&self) -> Option<usize> {
        match &self.screen {
            Screen::SyncPickBook { books, .. } => Some(books.len() + 2),
            Screen::Catalog { .. } => Some(
                self.catalog
                    .as_ref()
                    .map_or(2, |session| session.items().count()),
            ),
            _ => None,
        }
    }

    fn action_count(&self, config: &SessionConfig) -> usize {
        self.paged_count()
            .unwrap_or_else(|| self.build_view(config).actions.len())
    }

    fn submit_text_field(&mut self) -> Effect {
        match &self.screen {
            Screen::OpdsUrlInput { field, .. } => {
                let raw = field.value().trim().to_owned();
                if let Some(url) = config::normalize_opds_url(&raw) {
                    self.screen = Screen::OpdsUrlConfirm { url, focus: 0 };
                } else {
                    self.screen = Screen::Note {
                        title: "Check OPDS URL".into(),
                        message: "Use an https:// feed URL or http://127.0.0.1:port/….".into(),
                        next: NoteNext::OpdsUrlInput(raw),
                    };
                }
                Effect::Redraw
            }
            Screen::SyncServerInput {
                field,
                service,
                after,
                ..
            } => {
                let raw = field.value().trim().to_owned();
                let service = *service;
                let after = after.clone();
                if let Some(origin) = config::normalize_origin(&raw) {
                    self.screen = Screen::SyncServerConfirm {
                        origin,
                        service,
                        focus: 0,
                        after,
                    };
                } else {
                    self.screen = Screen::Note {
                        title: "Check sync server".into(),
                        message: "Use bare https://host[:port] or http://127.0.0.1:port.".into(),
                        next: NoteNext::SyncServerInput {
                            value: raw,
                            service,
                            after,
                        },
                    };
                }
                Effect::Redraw
            }
            Screen::BookOrbitPresetInput {
                field,
                return_to,
                after,
                ..
            } => {
                let raw = field.value().trim().to_owned();
                let return_to = *return_to;
                let after = after.clone();
                if let Some(origin) = config::normalize_origin(&raw)
                    && config::bookorbit_opds_url(&origin).is_some()
                {
                    self.screen = Screen::BookOrbitPresetConfirm {
                        origin,
                        focus: 0,
                        return_to,
                        after,
                    };
                } else {
                    self.screen = Screen::Note {
                        title: "Check BookOrbit address".into(),
                        message: "Use bare https://host[:port] or http://127.0.0.1:port.".into(),
                        next: NoteNext::BookOrbitPresetInput {
                            value: raw,
                            return_to,
                            after,
                        },
                    };
                }
                Effect::Redraw
            }
            Screen::AuthUser {
                service,
                field,
                after,
                ..
            } => {
                let user = field.value().trim().to_owned();
                let service = *service;
                let after = after.clone();
                if user.is_empty() || (service == AuthService::Opds && user.contains(':')) {
                    self.screen = Screen::Note {
                        title: "Username required".into(),
                        message: "Enter a valid username for this service.".into(),
                        next: match service {
                            AuthService::Opds => NoteNext::OpdsSettings,
                            AuthService::KoReader => NoteNext::SyncSettings,
                        },
                    };
                } else {
                    self.screen = Screen::AuthPass {
                        service,
                        user,
                        field: TextField::new("", true, 512),
                        focus: 0,
                        after,
                    };
                }
                Effect::Redraw
            }
            Screen::AuthPass {
                service,
                user,
                field,
                after,
                ..
            } => {
                let password = field.value().to_owned();
                let service = *service;
                let user = user.clone();
                let after = after.clone();
                if password.is_empty() {
                    self.screen = Screen::Note {
                        title: "Password required".into(),
                        message: "Enter the password for this service.".into(),
                        next: match service {
                            AuthService::Opds => NoteNext::OpdsSettings,
                            AuthService::KoReader => NoteNext::SyncSettings,
                        },
                    };
                } else {
                    self.screen = Screen::AuthConfirm {
                        service,
                        user,
                        password,
                        focus: 0,
                        after,
                    };
                }
                Effect::Redraw
            }
            Screen::CatalogSearch { field, .. } => {
                let query = field.value().trim().to_owned();
                if query.is_empty() {
                    self.screen = Screen::Catalog { focus: 0 };
                    return Effect::Redraw;
                }
                self.spawn_catalog_search(query);
                Effect::Redraw
            }
            _ => Effect::None,
        }
    }

    fn activate(&mut self, index: usize, config: &mut SessionConfig) -> Effect {
        match &self.screen {
            Screen::OpdsSettings { .. } => self.activate_opds_settings(index, config),
            Screen::SyncSettings { .. } | Screen::SyncServerSettings { .. } => {
                self.activate_sync_settings(index, config)
            }
            Screen::SyncEnable { .. } => {
                if index == 0 {
                    self.go_back();
                    self.sync_action(config.set_automatic_sync(true))
                } else {
                    self.go_back()
                }
            }
            Screen::OpdsUrlInput { .. }
            | Screen::SyncServerInput { .. }
            | Screen::BookOrbitPresetInput { .. }
            | Screen::AuthUser { .. }
            | Screen::AuthPass { .. }
            | Screen::CatalogSearch { .. } => {
                if index == 0 {
                    self.submit_text_field()
                } else {
                    self.go_back()
                }
            }
            Screen::OpdsUrlConfirm { url, .. } => {
                let url = url.clone();
                match index {
                    0 => {
                        if let Some(dir) = config.settings_dir() {
                            if let Err(error) = config::save_opds_url(dir, &url) {
                                eprintln!("sinopia: could not save opds.url: {error}");
                                self.screen = Screen::Note {
                                    title: "OPDS URL not saved".into(),
                                    message: "Could not write opds.url in settings.".into(),
                                    next: NoteNext::OpdsSettings,
                                };
                                return Effect::Redraw;
                            }
                            config.set_opds(url, true);
                        } else {
                            config.set_opds(url, false);
                        }
                        self.catalog = None;
                        self.screen = Screen::OpdsSettings { focus: 0 };
                        Effect::Redraw
                    }
                    1 => {
                        config.set_opds(url, false);
                        self.catalog = None;
                        self.screen = Screen::OpdsSettings { focus: 0 };
                        Effect::Redraw
                    }
                    _ => self.go_back(),
                }
            }
            Screen::SyncServerConfirm {
                origin,
                service,
                after,
                ..
            } => {
                let origin = origin.clone();
                let service = *service;
                let after = after.clone();
                match index {
                    0 => {
                        if let Some(dir) = config.settings_dir() {
                            if let Err(error) = config::save_sync_config(dir, &origin, service) {
                                eprintln!("sinopia: could not save koreader-sync.conf: {error}");
                                self.screen = Screen::Note {
                                    title: "Sync server not saved".into(),
                                    message: "Could not write koreader-sync.conf in settings."
                                        .into(),
                                    next: NoteNext::SyncSettings,
                                };
                                return Effect::Redraw;
                            }
                            config.set_sync(origin, service, true);
                        } else {
                            config.set_sync(origin, service, false);
                        }
                        self.finish_sync_pending(after, config)
                    }
                    1 => {
                        config.set_sync(origin, service, false);
                        self.finish_sync_pending(after, config)
                    }
                    _ => self.go_back(),
                }
            }
            Screen::BookOrbitPresetConfirm {
                origin,
                return_to,
                after,
                ..
            } => {
                let origin = origin.clone();
                let return_to = *return_to;
                let after = after.clone();
                match index {
                    0 => {
                        let Some(opds) = config::bookorbit_opds_url(&origin) else {
                            self.screen = Screen::Note {
                                title: "Check BookOrbit address".into(),
                                message: "Server address is too long for BookOrbit paths.".into(),
                                next: match return_to {
                                    PresetReturn::OpdsSettings => NoteNext::OpdsSettings,
                                    PresetReturn::SyncSettings => NoteNext::SyncSettings,
                                },
                            };
                            return Effect::Redraw;
                        };
                        if let Some(dir) = config.settings_dir() {
                            if let Err(error) = config::save_opds_url(dir, &opds) {
                                eprintln!("sinopia: could not save opds.url: {error}");
                                self.screen = Screen::Note {
                                    title: "BookOrbit not saved".into(),
                                    message: "Could not write opds.url in settings.".into(),
                                    next: match return_to {
                                        PresetReturn::OpdsSettings => NoteNext::OpdsSettings,
                                        PresetReturn::SyncSettings => NoteNext::SyncSettings,
                                    },
                                };
                                return Effect::Redraw;
                            }
                            if let Err(error) =
                                config::save_sync_config(dir, &origin, Service::BookOrbit)
                            {
                                eprintln!("sinopia: could not save koreader-sync.conf: {error}");
                                config.set_opds(opds, true);
                                self.catalog = None;
                                self.screen = Screen::Note {
                                    title: "Sync server not saved".into(),
                                    message:
                                        "Saved OPDS URL, but could not write koreader-sync.conf."
                                            .into(),
                                    next: match return_to {
                                        PresetReturn::OpdsSettings => NoteNext::OpdsSettings,
                                        PresetReturn::SyncSettings => NoteNext::SyncSettings,
                                    },
                                };
                                return Effect::Redraw;
                            }
                            config.apply_bookorbit_preset(origin, true);
                        } else {
                            config.apply_bookorbit_preset(origin, false);
                        }
                        self.catalog = None;
                        self.finish_preset_pending(return_to, after, config)
                    }
                    1 => {
                        config.apply_bookorbit_preset(origin, false);
                        self.catalog = None;
                        self.finish_preset_pending(return_to, after, config)
                    }
                    _ => self.go_back(),
                }
            }
            Screen::AuthConfirm {
                service,
                user,
                password,
                after,
                ..
            } => {
                if index != 0 {
                    return self.go_back();
                }
                let service = *service;
                let user = user.clone();
                let password = password.clone();
                let after = after.clone();
                self.spawn_sign_in(service, user, password, after, config);
                Effect::Redraw
            }
            Screen::Catalog { .. } => self.activate_catalog(index),
            Screen::DownloadPrompt { title, url, .. } => {
                let title = title.clone();
                let url = url.clone();
                match index {
                    0 => {
                        self.spawn_download(url, title, true);
                        Effect::Redraw
                    }
                    1 => {
                        self.spawn_download(url, title, false);
                        Effect::Redraw
                    }
                    _ => self.go_back(),
                }
            }
            Screen::SyncPickBook { books, .. } => {
                if let Some(book) = books.get(index).cloned() {
                    self.start_sync_flow(book, config);
                    Effect::Redraw
                } else if index == books.len() {
                    self.screen = Screen::SyncSettings {
                        focus: 0,
                        after: PendingTarget::None,
                    };
                    Effect::Redraw
                } else {
                    self.cancel_in_flight();
                    Effect::Closed
                }
            }
            Screen::SyncReview { summary, .. } => {
                let Some(&choice) = summary.choices.get(index) else {
                    return Effect::None;
                };
                match choice {
                    Choice::KeepLocal => {
                        self.send_sync_command(SyncCommand::Keep);
                        self.worker = None;
                        self.screen = Screen::Note {
                            title: "KOReader sync".into(),
                            message: "Kept both positions unchanged.".into(),
                            next: self.sync_done_next(),
                        };
                        Effect::Redraw
                    }
                    Choice::SetNow | Choice::PushLocal => {
                        let summary = summary.clone();
                        self.screen = Screen::SyncConfirmPush {
                            summary,
                            choice,
                            focus: 0,
                        };
                        Effect::Redraw
                    }
                    Choice::UseRemote | Choice::JumpNear => {
                        self.send_sync_command(SyncCommand::Apply(choice));
                        self.screen = Screen::Busy {
                            title: "Applying position…".into(),
                            message: "Verifying passage and saving locally.".into(),
                        };
                        Effect::Redraw
                    }
                }
            }
            Screen::SyncConfirmPush { choice, .. } => {
                let choice = *choice;
                if index == 1 {
                    self.send_sync_command(SyncCommand::Apply(choice));
                    self.screen = Screen::Busy {
                        title: "Updating remote sync…".into(),
                        message: "Rechecking server and pushing local position.".into(),
                    };
                    Effect::Redraw
                } else {
                    self.go_back()
                }
            }
            Screen::SyncUndo { .. } => match index {
                1 => {
                    self.send_sync_command(SyncCommand::Undo);
                    self.screen = Screen::Busy {
                        title: "Undoing restore…".into(),
                        message: "Restoring your previous local save.".into(),
                    };
                    Effect::Redraw
                }
                _ => {
                    self.send_sync_command(SyncCommand::Keep);
                    self.worker = None;
                    self.screen = Screen::Note {
                        title: "KOReader sync".into(),
                        message: "Saved the remote position locally.".into(),
                        next: self.sync_done_next(),
                    };
                    Effect::Redraw
                }
            },
            Screen::Note { .. } => self.go_back(),
            Screen::Busy { .. } => Effect::None,
        }
    }

    fn opds_settings_actions(&self, config: &SessionConfig) -> Vec<OpdsSettingsAction> {
        if config.opds_url.is_none() {
            return vec![
                OpdsSettingsAction::EditUrl,
                OpdsSettingsAction::BookOrbitPreset,
                OpdsSettingsAction::BackOrClose,
            ];
        }
        let mut actions = vec![
            OpdsSettingsAction::BrowseCatalog,
            if config.opds_auth.is_some() {
                OpdsSettingsAction::SignOutOpds
            } else {
                OpdsSettingsAction::SignInOpds
            },
            OpdsSettingsAction::EditUrl,
        ];
        if (!config.opds_remembered || config.opds_from_legacy) && config.settings_dir().is_some() {
            actions.push(OpdsSettingsAction::RememberUrl);
        }
        actions.push(OpdsSettingsAction::ForgetUrl);
        actions.push(OpdsSettingsAction::BookOrbitPreset);
        actions.push(OpdsSettingsAction::BackOrClose);
        actions
    }

    fn activate_opds_settings(&mut self, index: usize, config: &mut SessionConfig) -> Effect {
        let actions = self.opds_settings_actions(config);
        let Some(action) = actions.get(index).copied() else {
            return Effect::None;
        };
        match action {
            OpdsSettingsAction::BrowseCatalog => {
                if self.catalog.is_some() {
                    self.screen = Screen::Catalog { focus: 0 };
                } else {
                    self.spawn_open_catalog(config);
                }
                Effect::Redraw
            }
            OpdsSettingsAction::SignInOpds => {
                self.screen = Screen::AuthUser {
                    service: AuthService::Opds,
                    field: TextField::new("", false, 256),
                    focus: 0,
                    after: PendingTarget::None,
                };
                Effect::Redraw
            }
            OpdsSettingsAction::SignOutOpds => {
                config.sign_out_opds();
                self.catalog = None;
                self.screen = Screen::Note {
                    title: "OPDS signed out".into(),
                    message: "Cleared in-memory OPDS credentials.".into(),
                    next: NoteNext::OpdsSettings,
                };
                Effect::Redraw
            }
            OpdsSettingsAction::EditUrl => {
                let current = config.opds_url.clone().unwrap_or_default();
                self.screen = Screen::OpdsUrlInput {
                    field: TextField::new(current, false, MAX_URL),
                    focus: 0,
                };
                Effect::Redraw
            }
            OpdsSettingsAction::RememberUrl => {
                if let (Some(dir), Some(url)) = (config.settings_dir(), config.opds_url.clone()) {
                    match config::save_opds_url(dir, &url) {
                        Ok(_) => {
                            config.opds_remembered = true;
                            config.opds_from_legacy = false;
                            self.screen = Screen::Note {
                                title: "OPDS URL saved".into(),
                                message: "Saved OPDS feed URL in opds.url.".into(),
                                next: NoteNext::OpdsSettings,
                            };
                        }
                        Err(_) => {
                            self.screen = Screen::Note {
                                title: "OPDS URL unchanged".into(),
                                message: "Could not save opds.url.".into(),
                                next: NoteNext::OpdsSettings,
                            };
                        }
                    }
                }
                Effect::Redraw
            }
            OpdsSettingsAction::ForgetUrl => {
                let mut failed = false;
                if let Some(dir) = config.settings_dir().map(PathBuf::from) {
                    if config::forget_opds_url(&dir).is_err() {
                        failed = true;
                    }
                    if config.opds_from_legacy {
                        if config.sync_from_legacy
                            && config.sync_remembered
                            && let Some(origin) = config.sync_origin.clone()
                        {
                            if config::save_sync_config(&dir, &origin, config.sync_service).is_ok()
                            {
                                config.sync_from_legacy = false;
                            } else {
                                failed = true;
                            }
                        }
                        if !failed && config::forget_legacy_bookorbit_origin(&dir).is_err() {
                            failed = true;
                        }
                    }
                }
                config.clear_opds();
                self.catalog = None;
                self.screen = Screen::Note {
                    title: if failed {
                        "OPDS cleared"
                    } else {
                        "OPDS URL forgotten"
                    }
                    .into(),
                    message: if failed {
                        "Cleared session OPDS settings, but could not remove saved file."
                    } else {
                        "Removed saved OPDS URL and cleared in-memory OPDS login."
                    }
                    .into(),
                    next: NoteNext::OpdsSettings,
                };
                Effect::Redraw
            }
            OpdsSettingsAction::BookOrbitPreset => {
                self.screen = Screen::BookOrbitPresetInput {
                    field: TextField::new("", false, 512),
                    focus: 0,
                    return_to: PresetReturn::OpdsSettings,
                    after: PendingTarget::None,
                };
                Effect::Redraw
            }
            OpdsSettingsAction::BackOrClose => self.go_back(),
        }
    }

    fn sync_settings_actions(&self, config: &SessionConfig) -> Vec<SyncSettingsAction> {
        if config.sync_origin.is_none() {
            return vec![
                SyncSettingsAction::EditServer,
                SyncSettingsAction::ToggleMode,
                SyncSettingsAction::BookOrbitPreset,
                SyncSettingsAction::BackOrClose,
            ];
        }
        // Keep every settings action directly tappable on a single page.
        let pending =
            self.pending_count > 0 && config.automatic_sync() && self.context.active_book.is_none();
        let remember =
            (!config.sync_remembered || config.sync_from_legacy) && config.settings_dir().is_some();
        if matches!(self.screen, Screen::SyncServerSettings { .. }) {
            let mut rows = vec![
                SyncSettingsAction::EditServer,
                SyncSettingsAction::ToggleMode,
                SyncSettingsAction::BookOrbitPreset,
                SyncSettingsAction::ForgetServer,
            ];
            if pending && remember {
                rows.push(SyncSettingsAction::RememberServer);
            }
            rows.push(SyncSettingsAction::BackOrClose);
            return rows;
        }
        let mut actions = Vec::new();
        if let Some(book) = &self.context.active_book {
            actions.push(SyncSettingsAction::SyncBook(book.clone()));
        } else if !self.context.library_epubs.is_empty() {
            actions.push(SyncSettingsAction::PickBook);
        }
        if config.sync_auth.is_some() {
            if pending {
                actions.push(SyncSettingsAction::Pending);
            }
            actions.push(SyncSettingsAction::Automatic);
            if config.login_remembered() {
                actions.push(SyncSettingsAction::ForgetLogin);
            } else if config.can_remember_login() {
                actions.push(SyncSettingsAction::RememberLogin);
            }
            actions.push(SyncSettingsAction::SignOutSync);
        } else {
            actions.push(SyncSettingsAction::SignInSync);
        }
        if !pending && remember {
            actions.push(SyncSettingsAction::RememberServer);
        }
        actions.push(SyncSettingsAction::ServerSettings);
        actions.push(SyncSettingsAction::BackOrClose);
        debug_assert!(actions.len() <= PAGE_SIZE);
        actions
    }

    fn sync_action(&mut self, result: Result<(), &'static str>) -> Effect {
        self.sync_status = None;
        if let Err(message) = result {
            self.screen = Screen::Note {
                title: "Sync settings".into(),
                message: message.into(),
                next: NoteNext::SyncSettings,
            };
        }
        Effect::Redraw
    }

    fn activate_sync_settings(&mut self, index: usize, config: &mut SessionConfig) -> Effect {
        let after = match &self.screen {
            Screen::SyncSettings { after, .. } => after.clone(),
            _ => PendingTarget::None,
        };
        let actions = self.sync_settings_actions(config);
        let Some(action) = actions.get(index).cloned() else {
            return Effect::None;
        };
        match action {
            SyncSettingsAction::Pending => Effect::PendingSync,
            SyncSettingsAction::SyncBook(book) => {
                self.start_sync_flow(book, config);
                Effect::Redraw
            }
            SyncSettingsAction::PickBook => {
                self.screen = Screen::SyncPickBook {
                    books: self.context.library_epubs.clone(),
                    focus: 0,
                };
                Effect::Redraw
            }
            SyncSettingsAction::SignInSync => {
                self.screen = Screen::AuthUser {
                    service: AuthService::KoReader,
                    field: TextField::new("", false, 256),
                    focus: 0,
                    after,
                };
                Effect::Redraw
            }
            SyncSettingsAction::ServerSettings => {
                self.screen = Screen::SyncServerSettings { focus: 0 };
                Effect::Redraw
            }
            SyncSettingsAction::Automatic if config.automatic_sync() => {
                self.sync_action(config.set_automatic_sync(false))
            }
            SyncSettingsAction::Automatic => {
                self.screen = Screen::SyncEnable {
                    focus: 0,
                    return_to: index,
                };
                Effect::Redraw
            }
            SyncSettingsAction::RememberLogin => {
                let was_automatic = config.automatic_sync();
                let result = config.remember_login();
                if result.is_ok() && was_automatic {
                    self.screen = Screen::Note {
                        title: "Saved in Keychain".into(),
                        message: "Automatic sync is off. Turn it on again to use it after restart."
                            .into(),
                        next: NoteNext::SyncSettings,
                    };
                }
                self.sync_action(result)
            }
            SyncSettingsAction::ForgetLogin => self.sync_action(config.forget_login()),
            SyncSettingsAction::SignOutSync => {
                config.sign_out_sync();
                self.sync_status = None;
                self.screen = Screen::Note {
                    title: "KOReader signed out".into(),
                    message: config
                        .account_warning()
                        .unwrap_or("Automatic sync is off.")
                        .into(),
                    next: NoteNext::SyncSettings,
                };
                Effect::Redraw
            }
            SyncSettingsAction::ToggleMode => {
                self.sync_status = None;
                let next_service = config::other_service(config.sync_service);
                if let (Some(dir), Some(origin)) =
                    (config.settings_dir(), config.sync_origin.clone())
                    && config.sync_remembered
                {
                    if config::save_sync_config(dir, &origin, next_service).is_ok() {
                        config.set_sync(origin, next_service, true);
                    } else {
                        self.screen = Screen::Note {
                            title: "Mode unchanged".into(),
                            message: "Could not update koreader-sync.conf.".into(),
                            next: NoteNext::SyncSettings,
                        };
                        return Effect::Redraw;
                    }
                } else {
                    config.set_sync_service(next_service);
                }
                Effect::Redraw
            }
            SyncSettingsAction::EditServer => {
                let current = config.sync_origin.clone().unwrap_or_default();
                self.screen = Screen::SyncServerInput {
                    field: TextField::new(current, false, 512),
                    service: config.sync_service,
                    focus: 0,
                    after,
                };
                Effect::Redraw
            }
            SyncSettingsAction::RememberServer => {
                if let (Some(dir), Some(origin)) =
                    (config.settings_dir(), config.sync_origin.clone())
                {
                    match config::save_sync_config(dir, &origin, config.sync_service) {
                        Ok(_) => {
                            config.set_sync(origin, config.sync_service, true);
                            self.screen = Screen::Note {
                                title: "Sync server saved".into(),
                                message: "Saved sync server in koreader-sync.conf.".into(),
                                next: NoteNext::SyncSettings,
                            };
                        }
                        Err(_) => {
                            self.screen = Screen::Note {
                                title: "Sync server unchanged".into(),
                                message: "Could not save koreader-sync.conf.".into(),
                                next: NoteNext::SyncSettings,
                            };
                        }
                    }
                }
                Effect::Redraw
            }
            SyncSettingsAction::ForgetServer => {
                let mut failed = false;
                if let Some(dir) = config.settings_dir().map(PathBuf::from) {
                    if config::forget_sync_config(&dir).is_err() {
                        failed = true;
                    }
                    if config.sync_from_legacy {
                        if config.opds_from_legacy
                            && config.opds_remembered
                            && let Some(url) = config.opds_url.clone()
                        {
                            if config::save_opds_url(&dir, &url).is_ok() {
                                config.opds_from_legacy = false;
                            } else {
                                failed = true;
                            }
                        }
                        if !failed && config::forget_legacy_bookorbit_origin(&dir).is_err() {
                            failed = true;
                        }
                    }
                }
                config.clear_sync();
                self.sync_status = None;
                if let Some(message) = config.account_warning() {
                    return self.sync_action(Err(message));
                }
                self.screen = Screen::Note {
                    title: if failed {
                        "Signed out"
                    } else {
                        "Sync server forgotten"
                    }
                    .into(),
                    message: if failed {
                        "Cleared session login, but could not remove saved sync config."
                    } else {
                        "Removed the saved sync server and signed out."
                    }
                    .into(),
                    next: NoteNext::SyncSettings,
                };
                Effect::Redraw
            }
            SyncSettingsAction::BookOrbitPreset => {
                self.screen = Screen::BookOrbitPresetInput {
                    field: TextField::new("", false, 512),
                    focus: 0,
                    return_to: PresetReturn::SyncSettings,
                    after,
                };
                Effect::Redraw
            }
            SyncSettingsAction::BackOrClose => self.go_back(),
        }
    }

    fn finish_sync_pending(&mut self, after: PendingTarget, config: &SessionConfig) -> Effect {
        self.sync_status = None;
        if let Some(message) = config.account_warning() {
            return self.sync_action(Err(message));
        }
        match after {
            PendingTarget::None => {
                self.screen = Screen::SyncSettings {
                    focus: 0,
                    after: PendingTarget::None,
                };
                Effect::Redraw
            }
            PendingTarget::StartSync(book) => {
                self.start_sync_flow(book, config);
                Effect::Redraw
            }
        }
    }

    fn finish_preset_pending(
        &mut self,
        return_to: PresetReturn,
        after: PendingTarget,
        config: &SessionConfig,
    ) -> Effect {
        self.sync_status = None;
        if let Some(message) = config.account_warning() {
            self.screen = Screen::Note {
                title: "Sync account".into(),
                message: message.into(),
                next: self.fallback_note_next(),
            };
            return Effect::Redraw;
        }
        match after {
            PendingTarget::StartSync(book) => {
                self.start_sync_flow(book, config);
                Effect::Redraw
            }
            PendingTarget::None => {
                self.screen = match return_to {
                    PresetReturn::OpdsSettings => Screen::OpdsSettings { focus: 0 },
                    PresetReturn::SyncSettings => Screen::SyncSettings {
                        focus: 0,
                        after: PendingTarget::None,
                    },
                };
                Effect::Redraw
            }
        }
    }

    fn start_sync_flow(&mut self, book: SyncCandidate, config: &SessionConfig) {
        if config.sync_origin.is_none() {
            self.screen = Screen::SyncSettings {
                focus: 0,
                after: PendingTarget::StartSync(book),
            };
            return;
        }
        if config.sync_auth.is_none() {
            self.screen = Screen::AuthUser {
                service: AuthService::KoReader,
                field: TextField::new("", false, 256),
                focus: 0,
                after: PendingTarget::StartSync(book),
            };
            return;
        }
        let Some(progress_dirs) = self.context.progress_dirs.clone() else {
            self.screen = Screen::Note {
                title: "Progress unavailable".into(),
                message: "Cannot locate desktop progress directory.".into(),
                next: NoteNext::SyncSettings,
            };
            return;
        };
        let origin = config.sync_origin.clone().unwrap();
        let credentials = config.sync_auth.clone().unwrap();
        let device_id = config.device_id();
        let service = config.sync_service;
        let cancel = Cancellation::default();
        let (tx_event, rx_event) = mpsc::channel();
        let (tx_cmd, rx_cmd) = mpsc::channel();
        let worker_cancel = cancel.clone();
        let title = book.title.clone();
        self.active_sync_title = Some(title.clone());
        let path = book.path;
        thread::spawn(move || {
            sync::run_review_worker(
                WorkerRequest {
                    origin,
                    service,
                    credentials,
                    device_id,
                    expected_id: book.expected_id,
                    epub_path: path,
                    book_title: title,
                    progress_dirs,
                    cancel: worker_cancel,
                },
                tx_event,
                rx_cmd,
            );
        });
        self.worker = Some(InFlight::Sync {
            cancel,
            tx: tx_cmd,
            rx: rx_event,
        });
        self.screen = Screen::Busy {
            title: "Checking KOReader sync…".into(),
            message: format!("Connecting to {}…", config::mode_label(service)),
        };
    }

    fn spawn_sign_in(
        &mut self,
        service: AuthService,
        user: String,
        password: String,
        after: PendingTarget,
        config: &SessionConfig,
    ) {
        let cancel = Cancellation::default();
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::channel();
        match service {
            AuthService::Opds => {
                let Some(feed_url) = config.opds_url.clone() else {
                    self.screen = Screen::OpdsSettings { focus: 0 };
                    return;
                };
                thread::spawn(move || {
                    let result = CatalogSession::connect(
                        &feed_url,
                        Some((user.as_str(), password.as_str())),
                        &worker_cancel,
                    );
                    let _ = tx.send(WorkerResult::OpdsSignIn {
                        user,
                        password,
                        result,
                    });
                });
            }
            AuthService::KoReader => {
                let Some(origin) = config.sync_origin.clone() else {
                    self.screen = Screen::SyncSettings {
                        focus: 0,
                        after: PendingTarget::None,
                    };
                    return;
                };
                let sync_service = config.sync_service;
                thread::spawn(move || {
                    let result = sync::check_credentials(
                        &origin,
                        sync_service,
                        (user.as_str(), password.as_str()),
                        &worker_cancel,
                    );
                    let _ = tx.send(WorkerResult::SyncSignIn {
                        user,
                        password,
                        result,
                        after,
                    });
                });
            }
        }
        self.worker = Some(InFlight::Task { cancel, rx });
        self.screen = Screen::Busy {
            title: format!("Signing in to {}…", service.label()),
            message: "Testing credentials (read-only)…".into(),
        };
    }

    fn spawn_open_catalog(&mut self, config: &SessionConfig) {
        let Some(feed_url) = config.opds_url.clone() else {
            self.screen = Screen::OpdsSettings { focus: 0 };
            return;
        };
        let creds = config.opds_auth.clone();
        let cancel = Cancellation::default();
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let pair = creds.as_ref().map(|(u, p)| (u.as_str(), p.as_str()));
            let result = CatalogSession::connect(&feed_url, pair, &worker_cancel);
            let _ = tx.send(WorkerResult::CatalogOpened(result));
        });
        self.worker = Some(InFlight::Task { cancel, rx });
        self.screen = Screen::Busy {
            title: "Connecting…".into(),
            message: "Loading OPDS catalog…".into(),
        };
    }

    fn activate_catalog(&mut self, index: usize) -> Effect {
        let Some(session) = &mut self.catalog else {
            self.screen = Screen::OpdsSettings { focus: 0 };
            return Effect::Redraw;
        };
        session.focus = index;
        let Some(item) = session.items().nth(index) else {
            return Effect::None;
        };
        match item {
            CatalogItem::Settings => self.screen = Screen::OpdsSettings { focus: 0 },
            CatalogItem::Close => {
                self.cancel_in_flight();
                return Effect::Closed;
            }
            CatalogItem::Search => {
                self.screen = Screen::CatalogSearch {
                    field: TextField::new("", false, 256),
                    focus: 0,
                };
            }
            CatalogItem::Download { entry, url, .. } => {
                self.screen = Screen::DownloadPrompt {
                    title: entry.title.clone(),
                    author: entry.authors.first().cloned().unwrap_or_default(),
                    url: url.clone(),
                    focus: 0,
                };
            }
            CatalogItem::Subsection { url, .. } => {
                let url = url.clone();
                self.spawn_fetch_page(url, true)
            }
            CatalogItem::NextPage(url) | CatalogItem::PreviousPage(url) | CatalogItem::Up(url) => {
                let url = url.clone();
                self.spawn_fetch_page(url, false)
            }
            CatalogItem::Back => return self.go_back(),
            CatalogItem::Home => self.spawn_catalog_home(),
        }
        Effect::Redraw
    }

    fn spawn_fetch_page(&mut self, url: Url, record_history: bool) {
        let Some(mut session) = self.catalog.take() else {
            return;
        };
        let cancel = Cancellation::default();
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let result = session.fetch_page(&url, record_history, &worker_cancel);
            let _ = tx.send(WorkerResult::CatalogUpdated { session, result });
        });
        self.worker = Some(InFlight::Task { cancel, rx });
        self.screen = Screen::Busy {
            title: "Connecting…".into(),
            message: "Loading catalog page…".into(),
        };
    }

    fn spawn_catalog_home(&mut self) {
        let Some(mut session) = self.catalog.take() else {
            return;
        };
        let cancel = Cancellation::default();
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let result = session.go_home(&worker_cancel);
            let _ = tx.send(WorkerResult::CatalogUpdated { session, result });
        });
        self.worker = Some(InFlight::Task { cancel, rx });
        self.screen = Screen::Busy {
            title: "Connecting…".into(),
            message: "Returning to catalog home…".into(),
        };
    }

    fn spawn_catalog_search(&mut self, query: String) {
        let Some(mut session) = self.catalog.take() else {
            return;
        };
        let cancel = Cancellation::default();
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let result = session.search(&query, &worker_cancel);
            let _ = tx.send(WorkerResult::CatalogUpdated { session, result });
        });
        self.worker = Some(InFlight::Task { cancel, rx });
        self.screen = Screen::Busy {
            title: "Searching…".into(),
            message: "Searching OPDS catalog…".into(),
        };
    }

    fn spawn_download(&mut self, url: Url, title: String, open_after: bool) {
        let Some(library_dir) = self.context.library_dir.clone() else {
            self.screen = Screen::Note {
                title: "No library folder".into(),
                message: "Open a library folder to download EPUBs.".into(),
                next: NoteNext::Catalog,
            };
            return;
        };
        let Some(session) = self.catalog.take() else {
            return;
        };
        let cancel = Cancellation::default();
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let result = session.download_epub(&url, &title, &library_dir, &worker_cancel);
            let _ = tx.send(WorkerResult::Downloaded {
                session,
                open_after,
                result,
            });
        });
        self.worker = Some(InFlight::Task { cancel, rx });
        self.screen = Screen::Busy {
            title: "Downloading…".into(),
            message: "Downloading and validating EPUB…".into(),
        };
    }

    fn handle_worker_result(&mut self, result: WorkerResult, config: &mut SessionConfig) -> Effect {
        match result {
            WorkerResult::OpdsSignIn {
                user,
                password,
                result,
            } => match result {
                Ok(session) => {
                    config.opds_auth = Some((user, password));
                    self.catalog = Some(session);
                    self.screen = Screen::Note {
                        title: "OPDS connected".into(),
                        message: "Signed in for this session.".into(),
                        next: NoteNext::OpdsSettings,
                    };
                    Effect::Redraw
                }
                Err(error) => {
                    self.screen = Screen::Note {
                        title: "OPDS sign-in failed".into(),
                        message: error,
                        next: NoteNext::OpdsSettings,
                    };
                    Effect::Redraw
                }
            },
            WorkerResult::SyncSignIn {
                user,
                password,
                result,
                after,
            } => match result {
                Ok(()) => {
                    if let Err(message) = config.set_sync_auth(user, password) {
                        return self.sync_action(Err(message));
                    }
                    self.sync_status = None;
                    match after {
                        PendingTarget::StartSync(book) => {
                            self.start_sync_flow(book, config);
                        }
                        PendingTarget::None => {
                            self.screen = Screen::Note {
                                title: "KOReader connected".into(),
                                message: "Signed in for this session.".into(),
                                next: NoteNext::SyncSettings,
                            };
                        }
                    }
                    Effect::Redraw
                }
                Err(error) => {
                    self.screen = Screen::Note {
                        title: "KOReader sign-in failed".into(),
                        message: error,
                        next: NoteNext::SyncSettings,
                    };
                    Effect::Redraw
                }
            },
            WorkerResult::CatalogOpened(result) => match result {
                Ok(session) => {
                    self.catalog = Some(session);
                    self.screen = Screen::Catalog { focus: 0 };
                    Effect::Redraw
                }
                Err(error) => {
                    self.screen = Screen::Note {
                        title: "Catalog unavailable".into(),
                        message: error,
                        next: NoteNext::OpdsSettings,
                    };
                    Effect::Redraw
                }
            },
            WorkerResult::CatalogUpdated { session, result } => {
                self.catalog = Some(session);
                match result {
                    Ok(()) => {
                        self.screen = Screen::Catalog { focus: 0 };
                    }
                    Err(error) => {
                        self.screen = Screen::Note {
                            title: "Catalog error".into(),
                            message: error,
                            next: NoteNext::Catalog,
                        };
                    }
                }
                Effect::Redraw
            }
            WorkerResult::Downloaded {
                session,
                open_after,
                result,
            } => {
                self.catalog = Some(session);
                match result {
                    Ok(path) => {
                        let name = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        if !open_after {
                            self.screen = Screen::Note {
                                title: "Downloaded to library".into(),
                                message: format!("Saved {name}."),
                                next: NoteNext::Catalog,
                            };
                        }
                        Effect::Downloaded { path, open_after }
                    }
                    Err(error) => {
                        self.screen = Screen::Note {
                            title: "Download failed".into(),
                            message: error,
                            next: NoteNext::Catalog,
                        };
                        Effect::Redraw
                    }
                }
            }
        }
    }

    fn handle_sync_event(
        &mut self,
        event: SyncEvent,
        cancel: Cancellation,
        tx: Sender<SyncCommand>,
        rx: Receiver<SyncEvent>,
    ) -> Effect {
        match event {
            SyncEvent::Ready(summary) => {
                self.worker = Some(InFlight::Sync { cancel, tx, rx });
                self.screen = Screen::SyncReview { summary, focus: 0 };
                Effect::Redraw
            }
            SyncEvent::Applied { book, position } => {
                let book_title = self
                    .active_sync_title
                    .clone()
                    .or_else(|| self.context.active_book.as_ref().map(|b| b.title.clone()))
                    .unwrap_or_else(|| "Book".into());
                self.worker = Some(InFlight::Sync { cancel, tx, rx });
                self.screen = Screen::SyncUndo {
                    book_title,
                    focus: 0,
                };
                Effect::Restored { book, position }
            }
            SyncEvent::Undone { book, position } => {
                self.screen = Screen::Note {
                    title: "KOReader sync".into(),
                    message: "Restored the previous local position.".into(),
                    next: self.sync_done_next(),
                };
                Effect::Restored { book, position }
            }
            SyncEvent::Done(message) => {
                self.screen = Screen::Note {
                    title: "KOReader sync".into(),
                    message,
                    next: self.sync_done_next(),
                };
                Effect::Redraw
            }
            SyncEvent::Failed(message) => {
                self.screen = Screen::Note {
                    title: "KOReader sync failed".into(),
                    message,
                    next: NoteNext::SyncSettings,
                };
                Effect::Redraw
            }
        }
    }

    fn send_sync_command(&self, command: SyncCommand) {
        if let Some(InFlight::Sync { tx, .. }) = &self.worker {
            let _ = tx.send(command);
        }
    }

    fn build_view(&self, config: &SessionConfig) -> RenderedList {
        match &self.screen {
            Screen::OpdsSettings { focus } => {
                let mut info = Vec::new();
                if let Some(url) = &config.opds_url {
                    info.push(truncate_line(url, 44));
                    let scope = if config.opds_from_legacy {
                        "From bookorbit.origin"
                    } else if config.opds_remembered {
                        "Saved in opds.url"
                    } else {
                        "Session only"
                    };
                    let auth = if config.opds_auth.is_some() {
                        "Signed in"
                    } else {
                        "Anonymous"
                    };
                    info.push(format!("{scope} · Auth: {auth}"));
                } else {
                    info.push("No OPDS feed URL configured".into());
                    info.push("Works with any OPDS 1 Atom catalog".into());
                }
                let back_label = if self.catalog.is_some() {
                    "Back"
                } else {
                    "Close"
                };
                let actions: Vec<String> = self
                    .opds_settings_actions(config)
                    .into_iter()
                    .map(|action| match action {
                        OpdsSettingsAction::BrowseCatalog => "Browse OPDS catalog".into(),
                        OpdsSettingsAction::SignInOpds => "OPDS · Sign in".into(),
                        OpdsSettingsAction::SignOutOpds => "OPDS · Sign out".into(),
                        OpdsSettingsAction::EditUrl if config.opds_url.is_some() => {
                            "Change OPDS URL…".into()
                        }
                        OpdsSettingsAction::EditUrl => "Set OPDS feed URL…".into(),
                        OpdsSettingsAction::RememberUrl => "Remember OPDS URL".into(),
                        OpdsSettingsAction::ForgetUrl => "Forget OPDS URL".into(),
                        OpdsSettingsAction::BookOrbitPreset => "Quick setup: BookOrbit…".into(),
                        OpdsSettingsAction::BackOrClose => back_label.into(),
                    })
                    .collect();
                let sel = (*focus).min(actions.len().saturating_sub(1));
                debug_assert!(actions.len() <= PAGE_SIZE);
                RenderedList {
                    title: if config.opds_url.is_some() {
                        "OPDS settings"
                    } else {
                        "OPDS catalog"
                    }
                    .into(),
                    info,
                    actions,
                    selected: Some(sel),
                    page_start: 0,
                }
            }
            Screen::OpdsUrlInput { field, focus } => RenderedList {
                title: "OPDS feed URL".into(),
                info: vec![
                    "Enter full https://… OPDS feed URL".into(),
                    format!("URL: {}", field.display()),
                ],
                actions: vec!["Continue".into(), "Cancel".into()],
                selected: Some(*focus),
                page_start: 0,
            },
            Screen::OpdsUrlConfirm { url, focus } => RenderedList {
                title: "Trust this OPDS catalog?".into(),
                info: vec![
                    truncate_line(url, 44),
                    "Passwords stay in memory only.".into(),
                ],
                actions: vec![
                    "Remember OPDS URL".into(),
                    "Use for this session".into(),
                    "Cancel".into(),
                ],
                selected: Some(*focus),
                page_start: 0,
            },
            Screen::SyncEnable { focus, .. } => {
                let scope = if config.login_remembered() {
                    "Also after restart"
                } else {
                    "Until you quit"
                };
                RenderedList {
                    title: "Sync EPUB progress?".into(),
                    info: vec![
                        truncate_line(config.sync_origin.as_deref().unwrap_or_default(), 24),
                        "All EPUBs from next open".into(),
                        "Resume on open".into(),
                        "Send position on close".into(),
                        "Review conflicts first".into(),
                        scope.into(),
                    ],
                    actions: vec!["Turn on".into(), "Cancel".into()],
                    selected: Some(*focus),
                    page_start: 0,
                }
            }
            Screen::SyncSettings { focus, .. } | Screen::SyncServerSettings { focus } => {
                let server_menu = matches!(self.screen, Screen::SyncServerSettings { .. });
                let mut info = Vec::new();
                let mode = config::mode_label(config.sync_service);
                if let Some(origin) = &config.sync_origin {
                    info.push(truncate_line(origin, 24));
                    if server_menu {
                        info.push(mode.into());
                        if config.sync_auth.is_some() {
                            info.push("Changes sign you out".into());
                        }
                    } else {
                        let auth = if config.login_remembered() {
                            "Keychain"
                        } else if config.sync_auth.is_some() {
                            "Session login"
                        } else {
                            "Signed out"
                        };
                        let protocol = match config.sync_service {
                            Service::BookOrbit => "BookOrbit",
                            Service::KoSync => "KOSync",
                        };
                        info.push(format!("{protocol} · {auth}"));
                    }
                } else {
                    info.push("No sync server configured".into());
                    info.push(mode.into());
                }
                let other_mode = match config.sync_service {
                    Service::BookOrbit => "KOSync",
                    Service::KoSync => "BookOrbit",
                };
                if let Some(message) = config.account_warning() {
                    info.extend(wrap_lines(message, 22, 4));
                } else if let Some(message) = self.sync_status
                    && !self.reviewed_sync()
                    && !server_menu
                {
                    info.extend(wrap_lines(message, 22, 4));
                }
                let actions: Vec<String> = self
                    .sync_settings_actions(config)
                    .into_iter()
                    .map(|action| match action {
                        SyncSettingsAction::SyncBook(book) => {
                            truncate_line(&format!("Review · {}", book.title), 24)
                        }
                        SyncSettingsAction::Pending => {
                            format!("Pending sync ({})…", self.pending_count)
                        }
                        SyncSettingsAction::PickBook => "Review EPUB sync…".into(),
                        SyncSettingsAction::SignInSync => "KOReader · Sign in".into(),
                        SyncSettingsAction::SignOutSync if config.login_remembered() => {
                            "Sign out and forget login".into()
                        }
                        SyncSettingsAction::SignOutSync => "KOReader · Sign out".into(),
                        SyncSettingsAction::ServerSettings => "Server settings…".into(),
                        SyncSettingsAction::Automatic => {
                            let state = if config.automatic_sync() { "On" } else { "Off" };
                            format!("Automatic sync · {state}")
                        }
                        SyncSettingsAction::RememberLogin => "Save login in Keychain".into(),
                        SyncSettingsAction::ForgetLogin => "Forget Keychain login".into(),
                        SyncSettingsAction::ToggleMode if config.sync_origin.is_some() => {
                            format!("Switch to {other_mode}")
                        }
                        SyncSettingsAction::ToggleMode => format!("Use {other_mode}"),
                        SyncSettingsAction::EditServer if config.sync_origin.is_some() => {
                            "Change sync server…".into()
                        }
                        SyncSettingsAction::EditServer => "Set sync server…".into(),
                        SyncSettingsAction::RememberServer => "Remember sync server".into(),
                        SyncSettingsAction::ForgetServer => "Forget sync server".into(),
                        SyncSettingsAction::BookOrbitPreset => "Quick setup: BookOrbit…".into(),
                        SyncSettingsAction::BackOrClose if server_menu => "Back".into(),
                        SyncSettingsAction::BackOrClose => "Close".into(),
                    })
                    .collect();
                let sel = (*focus).min(actions.len().saturating_sub(1));
                debug_assert!(actions.len() <= PAGE_SIZE);
                RenderedList {
                    title: if server_menu {
                        "Sync server"
                    } else if config.sync_origin.is_some() {
                        "KOReader sync settings"
                    } else {
                        "KOReader sync"
                    }
                    .into(),
                    info,
                    actions,
                    selected: Some(sel),
                    page_start: 0,
                }
            }
            Screen::SyncServerInput {
                field,
                service,
                focus,
                ..
            } => RenderedList {
                title: "KOReader sync server".into(),
                info: vec![
                    format!(
                        "Mode: {} · bare https://host[:port]",
                        config::mode_label(*service)
                    ),
                    format!("URL: {}", field.display()),
                ],
                actions: vec!["Continue".into(), "Cancel".into()],
                selected: Some(*focus),
                page_start: 0,
            },
            Screen::SyncServerConfirm {
                origin,
                service,
                focus,
                ..
            } => RenderedList {
                title: "Trust this sync server?".into(),
                info: vec![
                    truncate_line(origin, 44),
                    config::mode_label(*service).into(),
                    "Save only the server".into(),
                ],
                actions: vec![
                    "Remember sync server".into(),
                    "Use for this session".into(),
                    "Cancel".into(),
                ],
                selected: Some(*focus),
                page_start: 0,
            },
            Screen::BookOrbitPresetInput { field, focus, .. } => RenderedList {
                title: "Quick setup: BookOrbit".into(),
                info: vec![
                    "Enter bare https://host[:port]".into(),
                    "Sets OPDS (/api/v1/opds) & KOReader sync".into(),
                    format!("URL: {}", field.display()),
                ],
                actions: vec!["Continue".into(), "Cancel".into()],
                selected: Some(*focus),
                page_start: 0,
            },
            Screen::BookOrbitPresetConfirm { origin, focus, .. } => RenderedList {
                title: "Quick setup: BookOrbit".into(),
                info: vec![
                    truncate_line(
                        &format!("OPDS: {origin}{}", config::BOOKORBIT_OPDS_PATH),
                        44,
                    ),
                    truncate_line(&format!("Sync: {origin} (BookOrbit)"), 44),
                    "Save only the addresses".into(),
                ],
                actions: vec![
                    "Remember both".into(),
                    "Use for this session".into(),
                    "Cancel".into(),
                ],
                selected: Some(*focus),
                page_start: 0,
            },
            Screen::AuthUser {
                service,
                field,
                focus,
                ..
            } => RenderedList {
                title: format!("{} username", service.label()),
                info: vec![format!("User: {}", field.display())],
                actions: vec!["Next".into(), "Cancel".into()],
                selected: Some(*focus),
                page_start: 0,
            },
            Screen::AuthPass {
                service,
                field,
                focus,
                ..
            } => RenderedList {
                title: format!("{} password", service.label()),
                info: vec![format!("Pass: {}", field.display())],
                actions: vec!["Next".into(), "Cancel".into()],
                selected: Some(*focus),
                page_start: 0,
            },
            Screen::AuthConfirm { service, focus, .. } => {
                let target = match service {
                    AuthService::Opds => config.opds_url.as_deref().unwrap_or(""),
                    AuthService::KoReader => config.sync_origin.as_deref().unwrap_or(""),
                };
                RenderedList {
                    title: format!("{} sign-in", service.label()),
                    info: vec![
                        truncate_line(target, 24),
                        "Read-only sign-in test".into(),
                        "Login for this session".into(),
                    ],
                    actions: vec!["Test and sign in".into(), "Cancel".into()],
                    selected: Some(*focus),
                    page_start: 0,
                }
            }
            Screen::Catalog { focus } => {
                let Some(session) = &self.catalog else {
                    return RenderedList {
                        title: "OPDS Catalog".into(),
                        info: vec!["Catalog not loaded.".into()],
                        actions: vec!["OPDS settings…".into(), "Close".into()],
                        selected: Some(0),
                        page_start: 0,
                    };
                };
                let count = session.items().count();
                let sel = (*focus).min(count - 1);
                let page = ServicePage::new(count, sel);
                let page_start = page.start;
                let pages = page.pages;
                let actions = session
                    .items()
                    .skip(page_start)
                    .take(PAGE_SIZE)
                    .map(|item| truncate_line(&item.label(), 44))
                    .collect();
                let title = if pages > 1 {
                    format!(
                        "{} ({}/{})",
                        truncate_line(session.title(), 30),
                        page.number,
                        pages
                    )
                } else {
                    truncate_line(session.title(), 38)
                };
                RenderedList {
                    title,
                    info: Vec::new(),
                    actions,
                    selected: Some(sel),
                    page_start,
                }
            }
            Screen::CatalogSearch { field, focus } => RenderedList {
                title: "Search OPDS catalog".into(),
                info: vec![format!("Query: {}", field.display())],
                actions: vec!["Search".into(), "Cancel".into()],
                selected: Some(*focus),
                page_start: 0,
            },
            Screen::DownloadPrompt {
                title,
                author,
                focus,
                ..
            } => {
                let mut info = vec![truncate_line(title, 44)];
                if !author.is_empty() {
                    info.push(truncate_line(author, 44));
                }
                RenderedList {
                    title: "Download EPUB".into(),
                    info,
                    actions: vec![
                        "Download and open".into(),
                        "Download to library".into(),
                        "Cancel".into(),
                    ],
                    selected: Some(*focus),
                    page_start: 0,
                }
            }
            Screen::SyncPickBook { books, focus } => {
                let count = books.len() + 2;
                let sel = (*focus).min(count - 1);
                let page = ServicePage::new(count, sel);
                let page_start = page.start;
                let actions = (page_start..count)
                    .take(PAGE_SIZE)
                    .map(|index| {
                        if let Some(book) = books.get(index) {
                            let tag = if book.has_save { "Saved" } else { "New" };
                            if grouped_copy(books, index).is_some() {
                                // Put the copy number and path first on narrow displays.
                                truncate_line(&format!("{} · {tag}", book.title), 44)
                            } else {
                                truncate_line(&format!("[{tag}] {}", book.title), 44)
                            }
                        } else if index == books.len() {
                            "Sync settings…".into()
                        } else {
                            "Close".into()
                        }
                    })
                    .collect();
                let pages = page.pages;
                let heading = if grouped_copy(books, sel).is_some() {
                    "Choose EPUB copy"
                } else {
                    "KOReader sync"
                };
                let title = if pages > 1 {
                    format!("{heading} ({}/{})", page.number, pages)
                } else {
                    heading.into()
                };
                RenderedList {
                    title,
                    info: Vec::new(),
                    actions,
                    selected: Some(sel),
                    page_start,
                }
            }
            Screen::SyncReview { summary, focus } => {
                let mut info = vec![
                    truncate_line(&summary.book_title, 44),
                    truncate_line(&summary.local_line, 44),
                    truncate_line(&summary.remote_line, 44),
                    truncate_line(&summary.status_line, 44),
                ];
                if let Some(excerpt) = &summary.local_excerpt {
                    info.push(truncate_line(&format!("Local · {excerpt}"), 44));
                }
                if let Some(excerpt) = &summary.remote_excerpt {
                    info.push(truncate_line(&format!("Remote · {excerpt}"), 44));
                }
                if let Some(note) = &summary.note {
                    info.push(truncate_line(note, 44));
                }
                let actions = summary
                    .choices
                    .iter()
                    .map(|choice| {
                        match choice {
                            Choice::KeepLocal => "Keep",
                            Choice::UseRemote => "Use remote",
                            Choice::JumpNear => "Jump near this % locally",
                            Choice::SetNow => "Set remote to local now",
                            Choice::PushLocal => "Push local",
                        }
                        .to_owned()
                    })
                    .collect();
                RenderedList {
                    title: "KOReader sync".into(),
                    info,
                    actions,
                    selected: Some(*focus),
                    page_start: 0,
                }
            }
            Screen::SyncConfirmPush {
                summary,
                choice,
                focus,
            } => {
                let label = if *choice == Choice::SetNow {
                    "Set remote to local now"
                } else {
                    "Push local"
                };
                RenderedList {
                    title: "Confirm upload".into(),
                    info: vec![
                        truncate_line(&summary.book_title, 44),
                        truncate_line(&summary.local_line, 44),
                        "Replace remote progress with local?".into(),
                    ],
                    actions: vec!["Cancel".into(), label.into()],
                    selected: Some(*focus),
                    page_start: 0,
                }
            }
            Screen::SyncUndo { book_title, focus } => RenderedList {
                title: "Remote position saved".into(),
                info: vec![
                    truncate_line(book_title, 44),
                    "Undo restores your previous local save.".into(),
                ],
                actions: vec!["Keep".into(), "Undo".into()],
                selected: Some(*focus),
                page_start: 0,
            },
            Screen::Busy { title, message } => RenderedList {
                title: title.clone(),
                info: vec![truncate_line(message, 44), "Press Esc to cancel.".into()],
                actions: Vec::new(),
                selected: None,
                page_start: 0,
            },
            Screen::Note { title, message, .. } => RenderedList {
                title: title.clone(),
                info: wrap_lines(message, 22, 5),
                actions: vec!["Continue".into()],
                selected: Some(0),
                page_start: 0,
            },
        }
    }
}

#[derive(Clone, Copy)]
enum OpdsSettingsAction {
    BrowseCatalog,
    SignInOpds,
    SignOutOpds,
    EditUrl,
    RememberUrl,
    ForgetUrl,
    BookOrbitPreset,
    BackOrClose,
}

#[derive(Clone)]
enum SyncSettingsAction {
    Pending,
    SyncBook(SyncCandidate),
    PickBook,
    SignInSync,
    SignOutSync,
    ServerSettings,
    Automatic,
    RememberLogin,
    ForgetLogin,
    ToggleMode,
    EditServer,
    RememberServer,
    ForgetServer,
    BookOrbitPreset,
    BackOrClose,
}

fn truncate_line(text: &str, max_chars: usize) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if cleaned.chars().count() <= max_chars {
        return cleaned;
    }
    let mut out: String = cleaned.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn wrap_lines(text: &str, width: usize, max_lines: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let word_chars = word.chars().count();
        let cur_chars = current.chars().count();
        if !current.is_empty() && cur_chars + 1 + word_chars > width {
            lines.push(std::mem::take(&mut current));
            if lines.len() == max_lines {
                let last = lines.last_mut().unwrap();
                *last = truncate_line(&format!("{last} {word}"), width);
                return lines;
            }
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        lines.push(truncate_line(&current, width));
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}
