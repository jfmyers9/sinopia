//! In-app BookOrbit overlay (OPDS browse/search/download + KOReader manual sync)
//! for the standalone Desktop reader.

pub mod catalog;
pub mod config;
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
use sinopia::networking::{Cancellation, Url};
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

/// Information supplied by the host (`Browser` or `Launcher`) when opening BookOrbit.
#[derive(Clone, Default)]
pub struct HostContext {
    pub library_dir: Option<PathBuf>,
    pub active_book: Option<SyncCandidate>,
    pub library_epubs: Vec<SyncCandidate>,
    pub progress_dirs: Option<ProgressDirs>,
}

/// Side effect returned by `BookOrbitPanel` for the host to apply.
#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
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
        after: PendingTarget,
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
    Hub,
    Settings,
    Catalog,
    ServerInput(String),
}

enum Screen {
    Hub {
        focus: usize,
    },
    Settings {
        focus: usize,
    },
    ServerInput {
        field: TextField,
        focus: usize,
        after: PendingTarget,
    },
    ServerConfirm {
        origin: String,
        focus: usize,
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

struct RenderedList {
    title: String,
    info: Vec<String>,
    actions: Vec<String>,
    selected: Option<usize>,
    page_start: usize,
}

impl RenderedList {
    fn visible_rows(&self) -> (Vec<String>, usize) {
        let mut rows = self.info.clone();
        let info_len = rows.len();
        let end = (self.page_start + PAGE_SIZE).min(self.actions.len());
        rows.extend(self.actions[self.page_start..end].iter().cloned());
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
        let index = self.page_start + action_offset;
        (index < self.actions.len()).then_some(index)
    }
}

pub struct BookOrbitPanel {
    context: HostContext,
    catalog: Option<CatalogSession>,
    screen: Screen,
    worker: Option<InFlight>,
    sync_service: Service,
}

impl BookOrbitPanel {
    pub fn open(context: HostContext, _config: &SessionConfig) -> Self {
        Self {
            context,
            catalog: None,
            screen: Screen::Hub { focus: 0 },
            worker: None,
            sync_service: Service::BookOrbit,
        }
    }

    pub fn open_sync_for(
        target: SyncCandidate,
        context: HostContext,
        config: &SessionConfig,
    ) -> Self {
        let mut panel = Self::open(context, config);
        panel.start_sync_flow(target, config);
        panel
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
            Screen::ServerInput { .. }
                | Screen::AuthUser { .. }
                | Screen::AuthPass { .. }
                | Screen::CatalogSearch { .. }
        )
    }

    pub fn title(&self, config: &SessionConfig) -> String {
        match &self.screen {
            Screen::Hub { .. } => {
                let server = config.origin.as_deref().unwrap_or("Not configured");
                format!("BookOrbit  •  {server}  •  ↑ ↓ select  •  Enter open  •  Esc close")
            }
            Screen::Settings { .. } => {
                "BookOrbit settings  •  ↑ ↓ select  •  Enter open  •  Esc back".into()
            }
            Screen::ServerInput { field, .. } => format!(
                "BookOrbit server “{}”  •  Enter continue  •  Ctrl+U clear  •  Esc cancel",
                field.value()
            ),
            Screen::ServerConfirm { origin, .. } => {
                format!("BookOrbit  •  Save {origin}?  •  Enter select  •  Esc cancel")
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
                format!(
                    "BookOrbit  •  {name}  •  ↑ ↓ select  •  ← → page  •  Enter open  •  Esc back"
                )
            }
            Screen::CatalogSearch { field, .. } => format!(
                "Search catalog “{}”  •  Enter search  •  Ctrl+U clear  •  Esc cancel",
                field.value()
            ),
            Screen::DownloadPrompt { title, .. } => {
                format!("Download “{title}”  •  Enter select  •  Esc cancel")
            }
            Screen::SyncPickBook { .. } => {
                "Review KOReader sync  •  Choose an EPUB  •  Enter check  •  Esc back".into()
            }
            Screen::SyncReview { summary, .. } => format!(
                "KOReader sync  •  {}  •  ↑ ↓ select  •  Enter choose  •  Esc keep",
                summary.book_title
            ),
            Screen::SyncConfirmPush { .. } => {
                "Confirm BookOrbit upload  •  Enter select  •  Esc cancel".into()
            }
            Screen::SyncUndo { book_title, .. } => {
                format!("KOReader sync  •  {book_title} restored  •  Keep or Undo")
            }
            Screen::Busy { title, .. } => format!("BookOrbit  •  {title}  •  Esc cancel"),
            Screen::Note { title, .. } => {
                format!("BookOrbit  •  {title}  •  Enter or Esc continue")
            }
        }
    }

    pub fn draw(&self, frame: &mut Frame, config: &SessionConfig) {
        let view = self.build_view(config);
        let (rows, focus) = view.visible_rows();
        let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
        if let Err(error) = draw_list(frame, DEFAULT_FONT, &view.title, &refs, focus) {
            eprintln!("sinopia: cannot draw BookOrbit panel: {error}");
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
                        next: NoteNext::Hub,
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
                            next: NoteNext::Hub,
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
        let changed = match &mut self.screen {
            Screen::ServerInput { field, .. }
            | Screen::AuthUser { field, .. }
            | Screen::AuthPass { field, .. }
            | Screen::CatalogSearch { field, .. } => field.edit(key),
            _ => false,
        };
        if changed {
            Effect::Redraw
        } else {
            Effect::None
        }
    }

    pub fn touch(&mut self, gesture: Gesture, frame: &Frame, config: &mut SessionConfig) -> Effect {
        match gesture {
            Gesture::Swipe(Direction::Up) => self.command(Command::Right, config),
            Gesture::Swipe(Direction::Down) => self.command(Command::Left, config),
            Gesture::Tap(x, y) => {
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
                    next: if self.catalog.is_some() {
                        NoteNext::Catalog
                    } else {
                        NoteNext::Hub
                    },
                };
                return Effect::Redraw;
            }
            return Effect::None;
        }

        match command {
            Command::Back => self.go_back(config),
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
                if count <= PAGE_SIZE {
                    return Effect::None;
                }
                let current = self.current_focus();
                let page = current / PAGE_SIZE;
                let max_page = (count - 1) / PAGE_SIZE;
                let next_page = if command == Command::Right {
                    (page + 1).min(max_page)
                } else {
                    page.saturating_sub(1)
                };
                if next_page == page {
                    return Effect::None;
                }
                self.set_focus(next_page * PAGE_SIZE);
                Effect::Redraw
            }
            Command::Menu | Command::Turn(_) => Effect::None,
        }
    }

    fn go_back(&mut self, config: &mut SessionConfig) -> Effect {
        match &self.screen {
            Screen::Hub { .. } => {
                self.cancel_in_flight();
                Effect::Closed
            }
            Screen::Settings { .. }
            | Screen::SyncPickBook { .. }
            | Screen::ServerInput { .. }
            | Screen::ServerConfirm { .. } => {
                self.screen = Screen::Hub { focus: 0 };
                Effect::Redraw
            }
            Screen::AuthUser { .. } | Screen::AuthPass { .. } | Screen::AuthConfirm { .. } => {
                self.screen = if config.origin.is_some() {
                    Screen::Settings { focus: 0 }
                } else {
                    Screen::Hub { focus: 0 }
                };
                Effect::Redraw
            }
            Screen::Catalog { .. } => {
                if let Some(session) = &mut self.catalog
                    && session.go_back()
                {
                    self.screen = Screen::Catalog { focus: 0 };
                } else {
                    self.screen = Screen::Hub { focus: 0 };
                }
                Effect::Redraw
            }
            Screen::CatalogSearch { .. } | Screen::DownloadPrompt { .. } => {
                self.screen = if self.catalog.is_some() {
                    Screen::Catalog { focus: 0 }
                } else {
                    Screen::Hub { focus: 0 }
                };
                Effect::Redraw
            }
            Screen::SyncReview { .. } => {
                self.send_sync_command(SyncCommand::Keep);
                self.worker = None;
                self.screen = Screen::Hub { focus: 0 };
                Effect::Redraw
            }
            Screen::SyncConfirmPush { summary, .. } => {
                let summary = summary.clone();
                self.screen = Screen::SyncReview { summary, focus: 0 };
                Effect::Redraw
            }
            Screen::SyncUndo { .. } => {
                self.send_sync_command(SyncCommand::Keep);
                self.worker = None;
                self.screen = Screen::Hub { focus: 0 };
                Effect::Redraw
            }
            Screen::Note { next, .. } => {
                self.screen = match next {
                    NoteNext::Hub => Screen::Hub { focus: 0 },
                    NoteNext::Settings => Screen::Settings { focus: 0 },
                    NoteNext::Catalog if self.catalog.is_some() => Screen::Catalog { focus: 0 },
                    NoteNext::Catalog => Screen::Hub { focus: 0 },
                    NoteNext::ServerInput(value) => Screen::ServerInput {
                        field: TextField::new(value.clone(), false, 256),
                        focus: 0,
                        after: PendingTarget::None,
                    },
                };
                Effect::Redraw
            }
            Screen::Busy { .. } => Effect::None,
        }
    }

    fn current_focus(&self) -> usize {
        match &self.screen {
            Screen::Hub { focus }
            | Screen::Settings { focus }
            | Screen::ServerInput { focus, .. }
            | Screen::ServerConfirm { focus, .. }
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
            Screen::Hub { focus }
            | Screen::Settings { focus }
            | Screen::ServerInput { focus, .. }
            | Screen::ServerConfirm { focus, .. }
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

    fn action_count(&self, config: &SessionConfig) -> usize {
        self.build_view(config).actions.len()
    }

    fn submit_text_field(&mut self) -> Effect {
        match &self.screen {
            Screen::ServerInput { field, after, .. } => {
                let raw = field.value().trim().to_owned();
                let after = after.clone();
                if let Some(origin) = config::normalize_origin(&raw) {
                    self.screen = Screen::ServerConfirm {
                        origin,
                        focus: 0,
                        after,
                    };
                } else {
                    self.screen = Screen::Note {
                        title: "Check server address".into(),
                        message: "Use bare https://host[:port] or http://127.0.0.1:port.".into(),
                        next: NoteNext::ServerInput(raw),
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
                        next: NoteNext::Settings,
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
                        next: NoteNext::Settings,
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
            Screen::Hub { .. } => self.activate_hub(index, config),
            Screen::Settings { .. } => self.activate_settings(index, config),
            Screen::ServerInput { .. }
            | Screen::AuthUser { .. }
            | Screen::AuthPass { .. }
            | Screen::CatalogSearch { .. } => {
                if index == 0 {
                    self.submit_text_field()
                } else {
                    self.go_back(config)
                }
            }
            Screen::ServerConfirm { origin, after, .. } => {
                let origin = origin.clone();
                let after = after.clone();
                match index {
                    0 => {
                        if let Some(dir) = config.settings_dir() {
                            if let Err(error) = config::save_origin(dir, &origin) {
                                eprintln!("sinopia: could not save bookorbit.origin: {error}");
                                self.screen = Screen::Note {
                                    title: "Server not saved".into(),
                                    message: "Could not write bookorbit.origin in settings.".into(),
                                    next: NoteNext::Hub,
                                };
                                return Effect::Redraw;
                            }
                            config.set_server(origin, true);
                        } else {
                            config.set_server(origin, false);
                        }
                        self.catalog = None;
                        self.finish_pending(after, config)
                    }
                    1 => {
                        config.set_server(origin, false);
                        self.catalog = None;
                        self.finish_pending(after, config)
                    }
                    _ => self.go_back(config),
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
                    return self.go_back(config);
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
                    _ => self.go_back(config),
                }
            }
            Screen::SyncPickBook { books, .. } => {
                if let Some(book) = books.get(index).cloned() {
                    self.start_sync_flow(book, config);
                    Effect::Redraw
                } else {
                    self.go_back(config)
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
                            next: NoteNext::Hub,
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
                        title: "Updating BookOrbit…".into(),
                        message: "Rechecking server and pushing local position.".into(),
                    };
                    Effect::Redraw
                } else {
                    self.go_back(config)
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
                        next: NoteNext::Hub,
                    };
                    Effect::Redraw
                }
            },
            Screen::Note { .. } => self.go_back(config),
            Screen::Busy { .. } => Effect::None,
        }
    }

    fn hub_actions(&self, config: &SessionConfig) -> Vec<HubAction> {
        if config.origin.is_none() {
            return vec![HubAction::SetupServer, HubAction::Close];
        }
        let mut actions = Vec::new();
        if self.context.library_dir.is_some() {
            actions.push(HubAction::BrowseCatalog);
        }
        if let Some(book) = &self.context.active_book {
            actions.push(HubAction::SyncBook(book.clone()));
        }
        if self.context.library_dir.is_some() {
            actions.push(HubAction::PickSyncBook);
        }
        actions.push(HubAction::Settings);
        actions.push(HubAction::Close);
        actions
    }

    fn activate_hub(&mut self, index: usize, config: &mut SessionConfig) -> Effect {
        let actions = self.hub_actions(config);
        let Some(action) = actions.get(index).cloned() else {
            return Effect::None;
        };
        match action {
            HubAction::SetupServer => {
                self.screen = Screen::ServerInput {
                    field: TextField::new("", false, 256),
                    focus: 0,
                    after: PendingTarget::None,
                };
                Effect::Redraw
            }
            HubAction::BrowseCatalog => {
                if self.catalog.is_some() {
                    self.screen = Screen::Catalog { focus: 0 };
                } else {
                    self.spawn_open_catalog(config);
                }
                Effect::Redraw
            }
            HubAction::SyncBook(book) => {
                self.start_sync_flow(book, config);
                Effect::Redraw
            }
            HubAction::PickSyncBook => {
                if self.context.library_epubs.is_empty() {
                    self.screen = Screen::Note {
                        title: "No local EPUBs".into(),
                        message: "Download or add an EPUB to your library folder first.".into(),
                        next: NoteNext::Hub,
                    };
                } else {
                    self.screen = Screen::SyncPickBook {
                        books: self.context.library_epubs.clone(),
                        focus: 0,
                    };
                }
                Effect::Redraw
            }
            HubAction::Settings => {
                self.screen = Screen::Settings { focus: 0 };
                Effect::Redraw
            }
            HubAction::Close => {
                self.cancel_in_flight();
                Effect::Closed
            }
        }
    }

    fn settings_actions(&self, config: &SessionConfig) -> Vec<SettingsAction> {
        let mut actions = vec![
            if config.opds.is_some() {
                SettingsAction::SignOutOpds
            } else {
                SettingsAction::SignInOpds
            },
            if config.sync.is_some() {
                SettingsAction::SignOutSync
            } else {
                SettingsAction::SignInSync
            },
            SettingsAction::ChangeServer,
        ];
        if !config.remembered && config.origin.is_some() && config.settings_dir().is_some() {
            actions.push(SettingsAction::RememberServer);
        }
        if config.origin.is_some() {
            actions.push(SettingsAction::ForgetServer);
        }
        actions.push(SettingsAction::Back);
        actions
    }

    fn activate_settings(&mut self, index: usize, config: &mut SessionConfig) -> Effect {
        let actions = self.settings_actions(config);
        let Some(action) = actions.get(index).copied() else {
            return Effect::None;
        };
        match action {
            SettingsAction::SignInOpds => {
                self.screen = Screen::AuthUser {
                    service: AuthService::Opds,
                    field: TextField::new("", false, 256),
                    focus: 0,
                    after: PendingTarget::None,
                };
                Effect::Redraw
            }
            SettingsAction::SignOutOpds => {
                config.sign_out_opds();
                self.catalog = None;
                self.screen = Screen::Note {
                    title: "OPDS signed out".into(),
                    message: "Cleared in-memory OPDS credentials.".into(),
                    next: NoteNext::Settings,
                };
                Effect::Redraw
            }
            SettingsAction::SignInSync => {
                self.screen = Screen::AuthUser {
                    service: AuthService::KoReader,
                    field: TextField::new("", false, 256),
                    focus: 0,
                    after: PendingTarget::None,
                };
                Effect::Redraw
            }
            SettingsAction::SignOutSync => {
                config.sign_out_sync();
                self.screen = Screen::Note {
                    title: "KOReader signed out".into(),
                    message: "Cleared in-memory KOReader credentials.".into(),
                    next: NoteNext::Settings,
                };
                Effect::Redraw
            }
            SettingsAction::ChangeServer => {
                let current = config.origin.clone().unwrap_or_default();
                self.screen = Screen::ServerInput {
                    field: TextField::new(current, false, 256),
                    focus: 0,
                    after: PendingTarget::None,
                };
                Effect::Redraw
            }
            SettingsAction::RememberServer => {
                if let (Some(dir), Some(origin)) = (config.settings_dir(), config.origin.clone()) {
                    match config::save_origin(dir, &origin) {
                        Ok(_) => {
                            config.remembered = true;
                            self.screen = Screen::Note {
                                title: "Server remembered".into(),
                                message: "Saved server origin in bookorbit.origin.".into(),
                                next: NoteNext::Settings,
                            };
                        }
                        Err(_) => {
                            self.screen = Screen::Note {
                                title: "Server unchanged".into(),
                                message: "Could not save bookorbit.origin.".into(),
                                next: NoteNext::Settings,
                            };
                        }
                    }
                }
                Effect::Redraw
            }
            SettingsAction::ForgetServer => {
                let failed = config
                    .settings_dir()
                    .is_some_and(|dir| config::forget_origin(dir).is_err());
                config.clear_server();
                self.catalog = None;
                self.screen = Screen::Note {
                    title: if failed {
                        "Signed out"
                    } else {
                        "Server forgotten"
                    }
                    .into(),
                    message: if failed {
                        "Cleared session logins, but could not remove bookorbit.origin."
                    } else {
                        "Removed saved server origin and cleared in-memory logins."
                    }
                    .into(),
                    next: NoteNext::Hub,
                };
                Effect::Redraw
            }
            SettingsAction::Back => {
                self.screen = Screen::Hub { focus: 0 };
                Effect::Redraw
            }
        }
    }

    fn finish_pending(&mut self, after: PendingTarget, config: &SessionConfig) -> Effect {
        match after {
            PendingTarget::None => {
                self.screen = Screen::Settings { focus: 0 };
                Effect::Redraw
            }
            PendingTarget::StartSync(book) => {
                self.start_sync_flow(book, config);
                Effect::Redraw
            }
        }
    }

    fn start_sync_flow(&mut self, book: SyncCandidate, config: &SessionConfig) {
        if config.origin.is_none() {
            self.screen = Screen::ServerInput {
                field: TextField::new("", false, 256),
                focus: 0,
                after: PendingTarget::StartSync(book),
            };
            return;
        }
        if config.sync.is_none() {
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
                next: NoteNext::Hub,
            };
            return;
        };
        let origin = config.origin.clone().unwrap();
        let credentials = config.sync.clone().unwrap();
        let device_id = config.device_id();
        let service = self.sync_service;
        let cancel = Cancellation::default();
        let (tx_event, rx_event) = mpsc::channel();
        let (tx_cmd, rx_cmd) = mpsc::channel();
        let worker_cancel = cancel.clone();
        let title = book.title.clone();
        let path = book.path;
        thread::spawn(move || {
            sync::run_review_worker(
                WorkerRequest {
                    origin,
                    service,
                    credentials,
                    device_id,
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
            message: "Connecting to BookOrbit…".into(),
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
        let Some(origin) = config.origin.clone() else {
            self.screen = Screen::Hub { focus: 0 };
            return;
        };
        let cancel = Cancellation::default();
        let worker_cancel = cancel.clone();
        let sync_service = self.sync_service;
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let reply = match service {
                AuthService::Opds => {
                    let result = CatalogSession::connect(
                        &origin,
                        Some((user.as_str(), password.as_str())),
                        &worker_cancel,
                    );
                    WorkerResult::OpdsSignIn {
                        user,
                        password,
                        result,
                        after,
                    }
                }
                AuthService::KoReader => {
                    let result = sync::check_credentials(
                        &origin,
                        sync_service,
                        (user.as_str(), password.as_str()),
                        &worker_cancel,
                    );
                    WorkerResult::SyncSignIn {
                        user,
                        password,
                        result,
                        after,
                    }
                }
            };
            let _ = tx.send(reply);
        });
        self.worker = Some(InFlight::Task { cancel, rx });
        self.screen = Screen::Busy {
            title: format!("Signing in to {}…", service.label()),
            message: "Testing credentials (read-only)…".into(),
        };
    }

    fn spawn_open_catalog(&mut self, config: &SessionConfig) {
        let Some(origin) = config.origin.clone() else {
            self.screen = Screen::Hub { focus: 0 };
            return;
        };
        let creds = config.opds.clone();
        let cancel = Cancellation::default();
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let pair = creds.as_ref().map(|(u, p)| (u.as_str(), p.as_str()));
            let result = CatalogSession::connect(&origin, pair, &worker_cancel);
            let _ = tx.send(WorkerResult::CatalogOpened(result));
        });
        self.worker = Some(InFlight::Task { cancel, rx });
        self.screen = Screen::Busy {
            title: "Connecting…".into(),
            message: "Loading BookOrbit OPDS catalog…".into(),
        };
    }

    fn activate_catalog(&mut self, index: usize) -> Effect {
        let Some(session) = &self.catalog else {
            self.screen = Screen::Hub { focus: 0 };
            return Effect::Redraw;
        };
        let items = session.items();
        let Some(item) = items.get(index).cloned() else {
            // Final row is "Menu" (return to BookOrbit hub).
            self.screen = Screen::Hub { focus: 0 };
            return Effect::Redraw;
        };
        match item {
            CatalogItem::Search => {
                self.screen = Screen::CatalogSearch {
                    field: TextField::new("", false, 256),
                    focus: 0,
                };
            }
            CatalogItem::Download {
                title, author, url, ..
            } => {
                self.screen = Screen::DownloadPrompt {
                    title,
                    author,
                    url,
                    focus: 0,
                };
            }
            CatalogItem::Subsection { url, .. } => self.spawn_fetch_page(url, true),
            CatalogItem::NextPage(url) | CatalogItem::PreviousPage(url) | CatalogItem::Up(url) => {
                self.spawn_fetch_page(url, false)
            }
            CatalogItem::Back => {
                if let Some(session) = &mut self.catalog {
                    session.go_back();
                }
                self.screen = Screen::Catalog { focus: 0 };
            }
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
                after,
            } => match result {
                Ok(session) => {
                    config.opds = Some((user, password));
                    self.catalog = Some(session);
                    let _ = after;
                    self.screen = Screen::Note {
                        title: "OPDS connected".into(),
                        message: "Signed in for this session.".into(),
                        next: NoteNext::Settings,
                    };
                    Effect::Redraw
                }
                Err(error) => {
                    self.screen = Screen::Note {
                        title: "OPDS sign-in failed".into(),
                        message: error,
                        next: NoteNext::Settings,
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
                    config.sync = Some((user, password));
                    match after {
                        PendingTarget::StartSync(book) => {
                            self.start_sync_flow(book, config);
                        }
                        _ => {
                            self.screen = Screen::Note {
                                title: "KOReader connected".into(),
                                message: "Signed in for this session.".into(),
                                next: NoteNext::Settings,
                            };
                        }
                    }
                    Effect::Redraw
                }
                Err(error) => {
                    self.screen = Screen::Note {
                        title: "KOReader sign-in failed".into(),
                        message: error,
                        next: NoteNext::Settings,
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
                        next: NoteNext::Hub,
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
                    .context
                    .active_book
                    .as_ref()
                    .map(|b| b.title.clone())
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
                    next: NoteNext::Hub,
                };
                Effect::Restored { book, position }
            }
            SyncEvent::Done(message) => {
                self.screen = Screen::Note {
                    title: "KOReader sync".into(),
                    message,
                    next: NoteNext::Hub,
                };
                Effect::Redraw
            }
            SyncEvent::Failed(message) => {
                self.screen = Screen::Note {
                    title: "KOReader sync failed".into(),
                    message,
                    next: NoteNext::Hub,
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
            Screen::Hub { focus } => {
                let mut info = Vec::new();
                if let Some(origin) = &config.origin {
                    let scope = if config.remembered {
                        "saved"
                    } else {
                        "session"
                    };
                    info.push(truncate_line(&format!("{origin} ({scope})"), 44));
                    let opds = if config.opds.is_some() {
                        "Signed in"
                    } else {
                        "Anonymous"
                    };
                    let sync = if config.sync.is_some() {
                        "Signed in"
                    } else {
                        "Signed out"
                    };
                    info.push(format!("OPDS: {opds} · KOReader: {sync}"));
                } else {
                    info.push("No server configured".into());
                }
                let actions = self
                    .hub_actions(config)
                    .into_iter()
                    .map(|action| match action {
                        HubAction::SetupServer => "Set up server…".into(),
                        HubAction::BrowseCatalog => "Browse OPDS catalog".into(),
                        HubAction::SyncBook(book) => {
                            truncate_line(&format!("Sync · {}", book.title), 40)
                        }
                        HubAction::PickSyncBook => "Review KOReader sync…".into(),
                        HubAction::Settings => "Server & accounts…".into(),
                        HubAction::Close => "Close".into(),
                    })
                    .collect();
                RenderedList {
                    title: "BookOrbit".into(),
                    info,
                    actions,
                    selected: Some(*focus),
                    page_start: 0,
                }
            }
            Screen::Settings { focus } => {
                let mut info = Vec::new();
                if let Some(origin) = &config.origin {
                    info.push(truncate_line(origin, 44));
                    info.push(
                        if config.remembered {
                            "Origin saved in bookorbit.origin"
                        } else {
                            "Origin kept for this session only"
                        }
                        .into(),
                    );
                }
                let actions = self
                    .settings_actions(config)
                    .into_iter()
                    .map(|action| match action {
                        SettingsAction::SignInOpds => "OPDS · Sign in".into(),
                        SettingsAction::SignOutOpds => "OPDS · Sign out".into(),
                        SettingsAction::SignInSync => "KOReader · Sign in".into(),
                        SettingsAction::SignOutSync => "KOReader · Sign out".into(),
                        SettingsAction::ChangeServer => "Change server…".into(),
                        SettingsAction::RememberServer => "Remember server".into(),
                        SettingsAction::ForgetServer => "Forget server".into(),
                        SettingsAction::Back => "Back".into(),
                    })
                    .collect();
                RenderedList {
                    title: "BookOrbit settings".into(),
                    info,
                    actions,
                    selected: Some(*focus),
                    page_start: 0,
                }
            }
            Screen::ServerInput { field, focus, .. } => RenderedList {
                title: "BookOrbit server".into(),
                info: vec![
                    "Enter bare https://host[:port]".into(),
                    format!("URL: {}", field.display()),
                ],
                actions: vec!["Continue".into(), "Cancel".into()],
                selected: Some(*focus),
                page_start: 0,
            },
            Screen::ServerConfirm { origin, focus, .. } => RenderedList {
                title: "Trust this server?".into(),
                info: vec![
                    truncate_line(origin, 44),
                    "Passwords stay in memory only.".into(),
                ],
                actions: vec![
                    "Remember server".into(),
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
            Screen::AuthConfirm { service, focus, .. } => RenderedList {
                title: format!("{} sign-in", service.label()),
                info: vec![
                    truncate_line(config.origin.as_deref().unwrap_or(""), 44),
                    "Read-only check. Password stays in memory.".into(),
                ],
                actions: vec!["Test and sign in".into(), "Cancel".into()],
                selected: Some(*focus),
                page_start: 0,
            },
            Screen::Catalog { focus } => {
                let Some(session) = &self.catalog else {
                    return RenderedList {
                        title: "OPDS Catalog".into(),
                        info: vec!["Catalog not loaded.".into()],
                        actions: vec!["Menu".into()],
                        selected: Some(0),
                        page_start: 0,
                    };
                };
                let mut actions: Vec<String> = session
                    .items()
                    .into_iter()
                    .map(|item| truncate_line(&item.label(), 44))
                    .collect();
                actions.push("Menu".into());
                let sel = (*focus).min(actions.len().saturating_sub(1));
                let page_start = (sel / PAGE_SIZE) * PAGE_SIZE;
                let pages = actions.len().div_ceil(PAGE_SIZE).max(1);
                let title = if pages > 1 {
                    format!(
                        "{} ({}/{})",
                        truncate_line(session.title(), 30),
                        sel / PAGE_SIZE + 1,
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
                let mut actions: Vec<String> = books
                    .iter()
                    .map(|book| {
                        let tag = if book.has_save { "Saved" } else { "New" };
                        truncate_line(&format!("[{tag}] {}", book.title), 44)
                    })
                    .collect();
                actions.push("Back".into());
                let sel = (*focus).min(actions.len().saturating_sub(1));
                let page_start = (sel / PAGE_SIZE) * PAGE_SIZE;
                let pages = actions.len().div_ceil(PAGE_SIZE).max(1);
                let title = if pages > 1 {
                    format!("Sync EPUB ({}/{})", sel / PAGE_SIZE + 1, pages)
                } else {
                    "Review KOReader sync".into()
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
                            Choice::SetNow => "Set BookOrbit to local now",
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
                    "Set BookOrbit to local now"
                } else {
                    "Push local"
                };
                RenderedList {
                    title: "Confirm upload".into(),
                    info: vec![
                        truncate_line(&summary.book_title, 44),
                        truncate_line(&summary.local_line, 44),
                        "Replace BookOrbit progress with local?".into(),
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
                info: wrap_lines(message, 44, 2),
                actions: vec!["Continue".into()],
                selected: Some(0),
                page_start: 0,
            },
        }
    }
}

#[derive(Clone)]
enum HubAction {
    SetupServer,
    BrowseCatalog,
    SyncBook(SyncCandidate),
    PickSyncBook,
    Settings,
    Close,
}

#[derive(Clone, Copy)]
enum SettingsAction {
    SignInOpds,
    SignOutOpds,
    SignInSync,
    SignOutSync,
    ChangeServer,
    RememberServer,
    ForgetServer,
    Back,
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
