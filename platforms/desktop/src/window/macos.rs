//! AppKit presents controls and reports actions. The existing window view owns
//! all navigation, service state, reading sessions and durable passage changes.
use super::{
    App, Change, Command, Input, ReaderAction, ReadingStatus, Shortcut, Viewport, WindowView,
    appearance::{Preferences, Theme, Width},
};
use sinopia_core::{Frame, controls::Cause};
use std::path::PathBuf;
use winit::{dpi::PhysicalSize, event_loop::ActiveEventLoop, window::Window};

pub(super) struct Mac {
    pub native: sinopia_appkit::Application,
    pub bundled: bool,
    pub prefs: Preferences,
    pub sheet: bool,
    pub occluded: bool,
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

    pub fn refresh(&self, view: &dyn WindowView, window: &Window) -> [u32; 256] {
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
        } else if tools.title.is_some() && view.search_focused() {
            "find"
        } else if library && view.library_title().is_some() && view.search_focused() {
            "shelf-edit"
        } else if view.menu_open() || view.search_focused() {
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
            "{:?} {:?} {} {} {} {} {} {} {} {} {}",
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
            tools.unsaved
        );
        self.native.update(
            context,
            &options,
            &tools
                .notice
                .map(str::to_owned)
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
    let mut line = format!("Page {}", status.page);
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
    Viewport { left, top, w, h }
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
        self.pointer.cancel();
        self.scroll.reset();
        let searching = self.view.search_focused();
        let change = if setting(&mut mac.prefs, action, &value) {
            if let Err(error) = mac.prefs.save(crate::typography::settings_dir().as_deref()) {
                eprintln!("sinopia: could not save appearance: {error}");
                mac.native
                    .error("Couldn’t save settings. Changes apply until you quit.");
            }
            Change::Reflow
        } else if action == "path" {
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
        } else if action == "paste"
            && searching
            && (self.view.reader_tools().title.is_some() || self.view.library_title().is_some())
        {
            let query = value.split_whitespace().collect::<Vec<_>>().join(" ");
            self.view
                .search_key(&winit::keyboard::Key::Character(query.into()), &self.frame)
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
                        "contents" => Shortcut::Contents,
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
        assert_eq!(detail(&status), "Page 4   ·   Ch. 2 of 3   ·   Harbour");
        status.pages = Some(9);
        assert!(detail(&status).starts_with("Page 4 of 9"));
    }
}
