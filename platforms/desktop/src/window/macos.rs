//! AppKit presents controls and reports actions. The existing window view owns
//! all navigation, service state, reading sessions and durable passage changes.
use super::{
    App, Change, Command, Input, NoteEdit, ReaderAction, ReadingStatus, Shortcut, Viewport,
    WindowView,
    appearance::{Preferences, Theme, Width},
};
use crate::library::sources::{Edit, Sources};
use sinopia_core::{BookId, Frame, controls::Cause};
use std::{path::PathBuf, sync::Arc, thread::JoinHandle};

use winit::{dpi::PhysicalSize, event_loop::ActiveEventLoop, window::Window};

mod preservation;
mod settings;

struct Addition {
    book: BookId,
    progress: Arc<crate::library::import::Progress>,
    task: JoinHandle<Result<Option<PathBuf>, String>>,
}

pub(super) struct Mac {
    pub native: sinopia_appkit::Application,
    pub bundled: bool,
    pub prefs: Preferences,
    pub sheet: bool,
    pub occluded: bool,
    document: Option<(PathBuf, BookId)>,
    sources: Option<Sources>,
    addition: Option<Addition>,
    settings_task: Option<JoinHandle<settings::Snapshot>>,
    pub access: super::accessibility::Presentation,
    pub launch_pending: bool,
    pub quit_after_copy: bool,
    pub preservation: preservation::Panel,
}

impl Mac {
    pub fn new(proxy: winit::event_loop::EventLoopProxy<(String, String)>) -> crate::Result<Self> {
        let native =
            sinopia_appkit::Application::install(cfg!(feature = "networking"), move |k, v| {
                let _ = proxy.send_event((k, v));
            })
            .ok_or("could not install Sinopia's native window controls")?;
        Ok(Self {
            bundled: native.has_sample(),
            native,
            prefs: Preferences::load(crate::typography::settings_dir().as_deref()),
            sheet: false,
            occluded: false,
            document: None,
            sources: None,
            addition: None,
            settings_task: None,
            access: super::accessibility::Presentation::default(),
            launch_pending: true,
            quit_after_copy: false,
            preservation: Default::default(),
        })
    }

    pub fn page_size(
        &self,
        mut size: PhysicalSize<u32>,
        scale: u16,
        book: bool,
    ) -> PhysicalSize<u32> {
        let pixels = |points: u16| (u32::from(points) * u32::from(scale) + 50) / 100;
        if book {
            if let Some(width) = self.prefs.width.points() {
                size.width = size.width.min(pixels(width));
            }
            if self.prefs.footer {
                size.height = size.height.saturating_sub(pixels(36)).max(1);
            }
        }
        size
    }

    pub fn adding(&self) -> bool {
        self.addition.is_some()
    }

    fn add_book(&mut self, view: &dyn WindowView, value: String) -> Result<(), &'static str> {
        if self.adding() {
            return Err("A book is already being added.");
        }
        let (path, book) = view.current_book().ok_or("Open a book first.")?;
        let source = path.to_owned();
        let root = if value.is_empty() {
            view.library_folder()
                .ok_or("Choose a library folder first.")?
                .to_owned()
        } else {
            PathBuf::from(value)
        };
        let progress = Arc::new(crate::library::import::Progress::default());
        let worker = progress.clone();
        let task = std::thread::Builder::new()
            .name("sinopia-add-book".into())
            .spawn(move || worker.run(&source, book, &root))
            .map_err(|_| "Could not start adding this book.")?;
        self.addition = Some(Addition {
            book,
            task,
            progress,
        });
        Ok(())
    }

    pub fn finish_addition(&mut self, view: &mut dyn WindowView) -> bool {
        if self.sheet || !self.addition.as_ref().is_some_and(|a| a.task.is_finished()) {
            return false;
        }
        let Addition { book, task, .. } = self.addition.take().unwrap();
        match task.join() {
            Ok(Ok(None)) => return true, // Cancelled before publication.
            Ok(Ok(Some(path))) => {
                if let Err(message) = view.book_added(&path, book) {
                    self.native.error(message);
                } else if self.quit_after_copy {
                    return true;
                } else {
                    self.native
                        .notice(&format!("In your library\n{}", path.display()));
                }
            }
            Ok(Err(message)) => self.native.error(&message),
            Err(_) => self.native.error("Could not finish adding this book."),
        }
        // Keep failures visible even when the user requested quit mid-copy.
        self.quit_after_copy = false;
        true
    }

    pub fn refresh(&mut self, view: &dyn WindowView, window: &Window) -> [u32; 256] {
        // Register successful transitions only. A redraw after Clear Menu
        // must not silently put the current title back in Open Recent.
        let current = view.current_book();
        if self.document.as_ref().map(|(p, id)| (p.as_path(), *id)) != current {
            let settings = crate::typography::settings_dir();
            if let Err(error) = crate::launcher::resume::record(settings.as_deref(), current) {
                eprintln!("sinopia: could not remember the open book: {error}");
            }
            self.document = current.map(|(path, id)| {
                if let Ok(absolute) = std::path::absolute(path) {
                    self.native.note_recent(&absolute);
                }
                (path.to_owned(), id)
            });
        }
        if self.sources.as_ref() != view.library_sources() {
            self.sources = view.library_sources().cloned();
            match &self.sources {
                Some(s) => self.native.library_sources(s.recursive, &s.folders),
                None => self.native.library_sources(false, &[]),
            }
        }
        let palette = self
            .prefs
            .theme
            .palette(window.theme() == Some(winit::window::Theme::Dark));
        let status = view.reading_status();
        let tools = view.reader_tools();
        let library = view.library_folder().is_some();
        let context = if self.bundled
            && let Some(focus) = view.welcome_focus()
        {
            ["welcome-0", "welcome-1", "welcome-2"][focus]
        } else if view.notebook_open() {
            if view.exporting_notebook() {
                "notebook-export"
            } else if tools.title.is_some() {
                "passages"
            } else if view.search_focused() {
                "notebook-edit"
            } else {
                "notebook"
            }
        } else if tools.title == Some(crate::progress::destination::TITLE) {
            if tools.notice == Some(crate::progress::destination::BUSY) {
                "jump-busy"
            } else if current.is_some_and(|(path, _)| {
                path.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("epub"))
            }) {
                "jump-epub"
            } else {
                "jump"
            }
        } else if tools.title == Some("Edit Note") {
            "note-edit"
        } else if tools.title.is_some() && view.search_focused() {
            "find"
        } else if library && view.library_title().is_some() && view.search_focused() {
            "shelf-edit"
        } else if view.search_focused() {
            "field-edit"
        } else if tools.illustration {
            "illustration"
        } else if view.menu_open() {
            "overlay"
        } else if let Some(status) = &status {
            match (status.chapter_number.is_some(), library) {
                (true, true) => "book-epub-shelf",
                (true, false) => "book-epub",
                (false, true) => "book-text-shelf",
                (false, false) => "book-text",
            }
        } else if library {
            "shelf"
        } else {
            "welcome"
        };
        let footer = status.filter(|_| self.prefs.footer);
        let prefs = self.prefs;
        #[cfg(feature = "networking")]
        let sync = view
            .sync_status()
            .map(|state| state.label())
            .unwrap_or_default();
        #[cfg(not(feature = "networking"))]
        let sync = "";
        let options = format!(
            "{:?} {:?} {} {} {} {} {} {} {} {} {} {}",
            prefs.theme,
            prefs.width,
            prefs.toolbar,
            prefs.footer,
            tools.selection,
            tools.bookmarked,
            tools.previous,
            tools.next,
            tools.matches,
            sync.replace(' ', "_"),
            tools.unsaved,
            self.adding()
        );
        self.native.update(
            context,
            &options,
            &tools
                .notice
                .map(str::to_owned)
                .or_else(|| self.addition.as_ref().map(|copy| copy.progress.label()))
                .or_else(|| footer.as_ref().map(detail))
                .unwrap_or_default(),
            footer.map(|s| s.book_permille),
            palette[255],
            palette[0],
        );
        palette
    }
}

fn detail(status: &ReadingStatus) -> String {
    let unit = if status.chapter_number.is_some() {
        "Chapter page"
    } else {
        "Page"
    };
    let mut line = format!("{unit} {}", status.page);
    if let Some(total) = status.pages {
        line.push_str(&format!(" of {total}"));
    }
    if let (Some(chapter), Some(total)) = (status.chapter_number, status.chapter_count) {
        line.push_str(&format!("   ·   Ch. {chapter} of {total}"));
    }
    if !status.chapter.is_empty() {
        line.push_str("   ·   ");
        line.push_str(&status.chapter);
    }
    line
}

pub(super) fn paint(
    frame: &Frame,
    output: &mut [u32],
    width: usize,
    height: usize,
    available: PhysicalSize<u32>,
    palette: &[u32; 256],
) -> Viewport {
    let (fw, fh) = (frame.width(), frame.height());
    let (aw, ah) = (
        width.min(available.width as usize),
        height.min(available.height as usize),
    );
    let w = aw.min(ah * fw / fh).max(1);
    let h = ah.min(aw * fh / fw).max(1);
    let (left, top) = ((width - w) / 2, (ah - h) / 2);
    if (w, h) != (width, height) {
        output.fill(palette[255]);
    }
    for y in 0..h {
        let offset = (top + y) * width + left;
        let row = &mut output[offset..offset + w];
        if (w, h) == (fw, fh) && frame.format() == super::PixelFormat::Gray8 {
            for (pixel, byte) in row.iter_mut().zip(&frame.pixels()[y * fw..][..fw]) {
                *pixel = palette[usize::from(*byte)];
            }
        } else {
            for (x, pixel) in row.iter_mut().enumerate() {
                *pixel = palette[usize::from(frame.gray_at(x * fw / w, y * fh / h))];
            }
        }
    }
    Viewport {
        left,
        top,
        w,
        h,
        frame_h: fh,
    }
}

fn setting(prefs: &mut Preferences, action: &str, value: &str) -> bool {
    match action {
        "theme" => {
            prefs.theme = match value {
                "System" => Theme::System,
                "Paper" => Theme::Paper,
                "Sepia" => Theme::Sepia,
                "Dark" => Theme::Dark,
                _ => return false,
            }
        }
        "width" => {
            prefs.width = match value {
                "Narrow" => Width::Narrow,
                "Medium" => Width::Medium,
                "Wide" => Width::Wide,
                "Full" => Width::Full,
                _ => return false,
            }
        }
        "toolbar" => prefs.toolbar = !prefs.toolbar,
        "footer" => prefs.footer = !prefs.footer,
        _ => return false,
    }
    true
}

impl App<'_> {
    pub(super) fn native_action(&mut self, events: &ActiveEventLoop, action: &str, value: String) {
        let Some(mac) = &mut self.mac else { return };
        if action == "quit" {
            return self.request_exit(events);
        }
        if matches!(action, "pause" | "resume") {
            mac.sheet = action == "pause";
            if !mac.occluded {
                self.view.lifecycle(if mac.sheet {
                    Cause::Hidden
                } else {
                    Cause::Shown
                });
            }
            return;
        }
        if action == "review-action" {
            if mac.preservation.press(&mac.native, self.view, &value) {
                self.request_exit(events);
            } else if let Some(screen) = &self.screen {
                screen.window.request_redraw();
            }
            return;
        }
        if mac.preservation.open() {
            return;
        }
        if !mac.sheet && matches!(action, "create-backup" | "inspect-backup" | "recover-notes") {
            self.pointer.cancel();
            self.scroll.reset();
            if mac.adding() || self.view.current_book().is_some() {
                mac.native
                    .error("Finish adding books and close the reader first.");
                return;
            }
            #[cfg(feature = "networking")]
            if self.view.handoff().is_some_and(|state| state.pending()) {
                mac.native
                    .error("Wait for progress sync to finish, then try again.");
                return;
            }
            mac.preservation.begin(&mac.native, action, value);
            return;
        }
        if mac.sheet && mac.settings_action(self.view, action, &value) {
            return;
        }
        self.pointer.cancel();
        self.scroll.reset();
        let searching = self.view.search_focused();
        let change = if action == "jump-submit" || action == "jump-cancel" {
            let tools = self.view.reader_tools();
            if tools.title != Some(crate::progress::destination::TITLE) {
                return;
            }
            if action == "jump-cancel" {
                self.view.command(Command::Back, &self.frame)
            } else {
                if tools.notice == Some(crate::progress::destination::BUSY) {
                    return;
                }
                use winit::keyboard::{Key, NamedKey};
                self.view
                    .search_key(&Key::Named(NamedKey::Clear), &self.frame);
                self.view.paste_text(&value, &self.frame);
                self.view.command(Command::Select, &self.frame)
            }
        } else if setting(&mut mac.prefs, action, &value) {
            if let Err(error) = mac.prefs.save(crate::typography::settings_dir().as_deref()) {
                eprintln!("sinopia: could not save appearance: {error}");
                mac.native
                    .error("Couldn’t save settings. Changes apply until you quit.");
            }
            Change::Reflow
        } else if action == "launch-ready" {
            if !std::mem::take(&mut mac.launch_pending)
                || mac.sheet
                || self.view.current_book().is_some()
            {
                return;
            }
            self.view.reopen_last(&self.frame)
        } else if action == "path" {
            mac.launch_pending = false;
            let path = PathBuf::from(value);
            let file = !path.is_dir();
            let result = self.view.open_path(path, &self.frame);
            if file && (result == Change::None || self.view.content().page_number().is_none()) {
                mac.native
                    .error("Couldn’t open this book. Choose a readable EPUB or UTF-8 text file.");
            }
            result
        } else if mac.sheet {
            return;
        } else if action == "cancel-notebook-export" && self.view.exporting_notebook() {
            self.view.command(Command::Back, &self.frame)
        } else if action == "ax-open"
            && !self.view.exporting_notebook()
            && mac.access.page.export(self.view, &self.frame, &value)
        {
            mac.native.export_notebook();
            return;
        } else if action.starts_with("ax-") {
            mac.access
                .page
                .action(self.view, &self.frame, action, &value)
        } else if action == "export-notebook"
            && self.view.notebook_open()
            && !self.view.exporting_notebook()
        {
            mac.native.export_notebook();
            return;
        } else if action == "save-notebook" && self.view.notebook_open() {
            match self
                .view
                .start_notebook_export(std::path::Path::new(&value))
            {
                Ok(None) => (),
                Ok(Some(count)) => mac
                    .native
                    .notice(&format!("Exported {count} saved passages to {value}")),
                Err(error) => mac
                    .native
                    .error(&format!("Couldn’t export notebook. {error}")),
            }
            Change::Redraw
        } else if action == "cancel-add-book" {
            if let Some(copy) = &mac.addition {
                copy.progress.cancel();
            }
            Change::Redraw
        } else if action == "add-book" {
            if let Err(message) = mac.add_book(self.view, value) {
                mac.native.error(message);
            }
            Change::Redraw
        } else if matches!(action, "watch-folder" | "unwatch-folder" | "recursive") {
            let edit = match action {
                "watch-folder" => Edit::Watch(value.into()),
                "unwatch-folder" => Edit::Remove(value.into()),
                _ => Edit::ToggleSubfolders,
            };
            if let Err(message) = self.view.edit_sources(edit) {
                mac.native.error(message);
            }
            Change::Redraw
        } else if searching
            && self.view.reader_tools().title == Some("Edit Note")
            && let Some(edit) = match action {
                "copy" => Some(NoteEdit::Copy),
                "cut" => Some(NoteEdit::Cut),
                "selectquery" => Some(NoteEdit::SelectAll),
                "undo" => Some(NoteEdit::Undo),
                "redo" => Some(NoteEdit::Redo),
                _ => None,
            }
        {
            self.view
                .shortcut(Shortcut::Reader(ReaderAction::EditNote(edit)), &self.frame)
        } else if action == "paste" {
            super::handle_key(
                self.view,
                &winit::keyboard::Key::Named(winit::keyboard::NamedKey::Paste),
                &self.frame,
            )
        } else {
            match action {
                "back" => self.view.native_back(&self.frame),
                "type" => self.view.command(Command::Menu, &self.frame),
                "next" => self.view.command(Command::Turn(Input::Next), &self.frame),
                "previous" => self
                    .view
                    .command(Command::Turn(Input::Previous), &self.frame),
                _ => {
                    let key = match action {
                        "notebook" | "annotate" => Shortcut::Notebook,
                        "goto" => Shortcut::GoTo,
                        "contents" => Shortcut::Contents,
                        "references" => Shortcut::References,
                        "lookup" => Shortcut::Dictionary,
                        "stats" => Shortcut::Statistics,
                        "larger" => Shortcut::ZoomIn,
                        "smaller" => Shortcut::ZoomOut,
                        "reset" => Shortcut::ZoomReset,
                        "search" | "selectquery" => Shortcut::Search,
                        "copy" => Shortcut::Reader(ReaderAction::Copy),
                        "bookmark" => Shortcut::Reader(ReaderAction::Bookmark),
                        "marks" => Shortcut::Reader(ReaderAction::Marks),
                        "advanced" => Shortcut::Reader(ReaderAction::Advanced),
                        "selecttext" => Shortcut::Reader(ReaderAction::Select),
                        "highlight" => Shortcut::Reader(ReaderAction::Highlight),
                        "goback" => Shortcut::Reader(ReaderAction::History(Input::Previous)),
                        "goforward" => Shortcut::Reader(ReaderAction::History(Input::Next)),
                        "findprevious" => Shortcut::Reader(ReaderAction::Match(Input::Previous)),
                        "findnext" => Shortcut::Reader(ReaderAction::Match(Input::Next)),
                        "grid" => Shortcut::Grid,
                        "list" => Shortcut::List,
                        "details" => Shortcut::Details,
                        "collections" => Shortcut::Collections,
                        "devices" => Shortcut::Devices,
                        #[cfg(feature = "networking")]
                        "pending-epub" => Shortcut::PendingFile(PathBuf::from(value)),
                        "reader-folder" => Shortcut::ReaderFolder(PathBuf::from(value)),
                        "continue" => Shortcut::Continue,
                        "retry" | "rescan" => Shortcut::Rescan,
                        "opds" => Shortcut::Opds,
                        "sync" => Shortcut::Sync,
                        _ => return,
                    };
                    self.view.shortcut(key, &self.frame)
                }
            }
        };
        self.changed(events, searching, change);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::dpi::PhysicalPosition;
    #[test]
    fn page_gutters_and_status_bar_are_outside_the_book() {
        let frame = Frame::new(4, 3, 12).unwrap();
        let mut output = vec![0; 8 * 5];
        let palette = Theme::Dark.palette(false);
        let viewport = paint(&frame, &mut output, 8, 5, PhysicalSize::new(4, 3), &palette);
        for (x, y, expected) in [
            (1., 0., None),
            (2., 0., Some((0, 0))),
            (5., 2., Some((3, 2))),
            (6., 2., None),
            (3., 3., None),
        ] {
            assert_eq!(
                viewport.point(&frame, PhysicalPosition::new(x, y)),
                expected
            );
        }
        assert_eq!(output[0], palette[255]);
    }
    #[test]
    fn settings_and_status_do_not_invent_page_counts() {
        let mut prefs = Preferences::default();
        assert!(setting(&mut prefs, "theme", "Dark"));
        assert!(setting(&mut prefs, "width", "Narrow"));
        assert!(!setting(&mut prefs, "width", "Unknown"));
        assert_eq!((prefs.theme, prefs.width), (Theme::Dark, Width::Narrow));
        let mut status = ReadingStatus {
            chapter: "Harbour".into(),
            chapter_number: Some(2),
            chapter_count: Some(3),
            page: 4,
            pages: None,
            book_permille: 400,
        };
        assert_eq!(
            detail(&status),
            "Chapter page 4   ·   Ch. 2 of 3   ·   Harbour"
        );
        status.pages = Some(9);
        assert!(detail(&status).starts_with("Chapter page 4 of 9"));
        status.chapter_number = None;
        assert!(detail(&status).starts_with("Page 4 of 9"));
    }
}
