//! Offline X4 Pro controls shared by the desktop device simulator and ESP-IDF.
//! A menu suspends reading while retaining the acknowledged frame. Deep
//! sleep is a host effect. The next boot opens a new reader from the card.
#[cfg(feature = "catalog")]
pub mod catalog;
pub(crate) mod cover;
mod device;
pub mod diagnostics;
mod marks;
mod notes;
mod reading;
mod selection;
mod statistics;
mod usb;
use crate::sdcard::appearance;
pub(crate) mod footer;
mod home;
mod review;
mod transfer;
use super::connect;
use alloc::boxed::Box;
use diagnostics::{Kind, Save};
pub use review::{Check, Outcome, Reviewer, Transfer};
mod settings;
use super::{App, Event, Result, ShelfLabels, State, UI_FONT, light, menu};
use crate::waveshare::Button;
use sinopia_core::{
    Display, Frame, PixelFormat,
    controls::{TypeLabels, draw_list},
    touch::{self, Gesture, PageAction},
};
use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};

const LABELS: ShelfLabels = ShelfLabels {
    daily: true,
    browse: ShelfLabels::DAILY_BROWSE,
    actions: "",
    empty: "Add EPUBs to Books",
    scan_error: "Check the card and restart",
    open_error: "Cannot open this book",
};

/// One explicitly opened USB session. Reads never wait for input.
/// Replies are short ASCII lines. The host must bound write time.
pub trait UsbSerial {
    fn open(&mut self) -> io::Result<()>;
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize>;
    fn send(&mut self, reply: &[u8]) -> io::Result<()>;
    fn close(&mut self);
}

/// Hosts provide peripheral access without sharing device handles with the reader.
pub trait Host {
    fn now(&self) -> Instant {
        Instant::now()
    }
    /// Total and free bytes on the mounted book volume, requested only
    /// on the storage page because FAT may need to count free clusters.
    fn storage(&self) -> Option<(u64, u64)> {
        None
    }
    /// The host can hand the unmounted card to a computer exclusively.
    fn supports_usb_drive(&self) -> bool {
        false
    }
    fn usb(&mut self) -> Option<&mut dyn UsbSerial> {
        None
    }
    /// Room for a spare mono page, glyph masks and decoder scratch.
    fn prerender_memory_available(&self) -> bool {
        true
    }
    /// Skip optional artwork when the device cannot comfortably hold a JPEG.
    fn cover_memory_available(&self) -> bool {
        true
    }
    fn has_catalog(&self) -> bool {
        false
    }
    /// Offline profiles never expose setup or request a connection.
    fn reviewer(&mut self) -> Option<&mut dyn Reviewer> {
        None
    }
    fn light(&mut self, brightness: u8, warmth: u8) -> io::Result<()>;
    fn battery(&mut self) -> Option<(u8, bool)>;
    fn check_frame(&self, _pixels: &[u8]) -> io::Result<()> {
        Ok(())
    }
}

fn copy_page(frame: &mut Frame, app: &App<'_>) {
    let page = app.frame();
    for (row, source) in frame
        .rows_mut()
        .zip(page.pixels().chunks_exact(page.stride()))
    {
        row.copy_from_slice(source);
    }
}

fn frame(host: &impl Host) -> Result<Frame> {
    let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000)?;
    host.check_frame(frame.pixels())?;
    Ok(frame)
}

mod sleep;

enum View {
    Device(device::Panel),
    Usb(Box<usb::Panel>),
    Appearance(appearance::Editor, bool),
    Finding(Box<connect::Form>),
    Home(home::Home),
    Statistics(Box<statistics::Panel>),
    Marks(Box<marks::Panel>),
    Selection(Box<selection::Panel>),
    #[cfg(feature = "catalog")]
    Catalog(Box<catalog::Browser>),
    Menu(menu::Menu),
    Note(Box<sinopia_reader::notes::Panel>),
    Contents(menu::Contents),
    ChapterUnavailable,
    Setup(Box<connect::Form>),
    Checking(review::Pending),
    Review(transfer::Menu),
    Result(Outcome),
    Light(settings::Settings, Option<(u8, bool)>),
    Warning(&'static str),
}

enum Shortcut {
    None,
    Sync,
    Matched(Instant),
}

struct Overlay {
    // Keep the Home destination while settings or a save warning is visible.
    from_home: bool,
    shortcut: Shortcut,
    view: View,
    frame: Frame,
}

impl Overlay {
    fn cancel_review(&mut self, worker: &mut dyn Reviewer) {
        worker.cancel();
        // Once joined, retire the old controls even if waking the reader
        // fails. A cancelled PUT may already have reached the server.
        let sending = matches!(
            &self.view,
            View::Checking(review::Pending {
                confirmed: Some(Transfer::Publish | Transfer::SetNow),
                ..
            })
        );
        self.view = View::Result(if sending {
            Outcome::Unverified
        } else {
            Outcome::Unavailable
        });
        self.frame.clear();
    }
}

pub struct Reader<'a> {
    diagnostics: diagnostics::Log,
    root: &'a Path,
    app: App<'a>,
    cover: cover::Cache,
    zones: touch::TapZones,
    hit: notes::Hit,
    options: device::Options,
    lookup: bool,
    drive_requested: bool,
    overlay: Option<Overlay>,
    light: light::Setting,
    saved: light::Setting,
    battery: Option<(u8, bool)>,
    battery_turns: u8,
    in_settings: bool,
    resume_service: Option<Box<connect::Form>>,
    // Never hold the password after handing the request to the worker.
    pending_network: Option<alloc::string::String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Home,
    ToggleFrontlight,
    Settings,
    Sleep,
    Reader(Event),
}

impl Input {
    /// The GT911 key and held Previous share the legacy Back code. Only
    /// a key reported by the touch controller is the dedicated Home pad.
    pub fn from_touch(event: Event) -> Self {
        match event {
            Event::Button(Button::HoldMiddle) => Self::Home,
            event => Self::Reader(event),
        }
    }
}

impl<'a> Reader<'a> {
    pub fn open(root: &'a Path, host: &mut impl Host) -> Result<Self> {
        let battery = host.battery();
        let app = App::mounted_daily(root, frame(host)?, footer::BOTTOM_INSET, battery, || {
            TypeLabels {
                smaller: "−",
                larger: "+",
                apply: "Apply",
                cancel: "Cancel",
            }
        })?;
        let light = light::Setting::load(root).unwrap_or_default();
        let levels = light.levels();
        if levels != light::DEFAULT && host.light(levels.0, levels.1).is_err() {
            std::println!("X4 frontlight restore failed");
        }
        // No book has ever reached the panel. Defer the shelf scan and
        // first shelf refresh until the reader explicitly chooses Library.
        let overlay = if app.state == State::ColdShelf {
            Some(Overlay {
                view: View::Home(
                    home::Home::new(false)
                        .connected(host.has_catalog())
                        .status(battery, None),
                ),
                frame: frame(host)?,
                from_home: true,
                shortcut: Shortcut::None,
            })
        } else {
            None
        };
        Ok(Self {
            diagnostics: diagnostics::Log::open(root),
            root,
            app,
            overlay,
            cover: cover::Cache::default(),
            zones: device::load_zones(root),
            hit: Default::default(),
            options: device::Options::load(root),
            lookup: device::load_lookup(root),
            light,
            saved: light,
            battery,
            battery_turns: 0,
            in_settings: false,
            resume_service: None,
            drive_requested: false,
            pending_network: None,
        })
    }

    pub fn start(&mut self, panel: &mut impl Display<Error = io::Error>) -> Result<()> {
        if self.app.state == State::ColdShelf {
            self.redraw(panel)?;
            return Ok(());
        }
        self.app.start_with_labels(panel, &LABELS)
    }

    /// The board checks that the RTC ticks during the first refresh.
    /// Date the first displayed page as soon as that check completes.
    pub fn clock_ready(&mut self) {
        if self.reading() {
            let progress = self.app.session.reader().progress().book_permille;
            self.app
                .session
                .time_log
                .record(super::time_log::utc(), progress, 0);
        }
    }

    pub fn reading(&self) -> bool {
        self.app.state == State::Awake && self.overlay.is_none() && self.plain_page()
    }

    /// The panel may only use a differential transition between reading
    /// pages. Menu presses, held words and shelf taps always need a full draw.
    pub fn is_page_turn(&self, input: Input) -> bool {
        if self.turn_direction(self.map_input(input)).is_none() {
            return false;
        }
        if matches!(input, Input::Reader(Event::Touch(Gesture::Tap(..)))) {
            // A link on the outer third gets an overlay refresh, even if
            // the user reversed the tap zones. Reuse this hit in step().
            let hit = self.link_at(input);
            let turn = hit.is_none();
            self.hit.set(Some((input, hit)));
            return turn;
        }
        true
    }

    pub fn sleep_minutes(&self) -> u8 {
        self.options.minutes
    }
    pub fn refresh_pages(&self) -> u8 {
        self.options.refresh
    }

    fn map_input(&self, input: Input) -> Input {
        if self.options.reverse
            && let Input::Reader(Event::Button(Button::Page(direction))) = input
        {
            use sinopia_core::Input::{Next, Previous};
            return Input::Reader(Event::Button(Button::Page(if direction == Next {
                Previous
            } else {
                Next
            })));
        }
        if self.reading()
            && let Input::Reader(Event::Touch(g)) = input
        {
            if self.app.session().shows_footer() && matches!(g, Gesture::Tap(0..480, 752..800)) {
                return input;
            }
            return Input::Reader(Event::Touch(self.zones.map(self.app.frame(), g)));
        }
        input
    }

    fn turn_direction(&self, input: Input) -> Option<sinopia_core::Input> {
        if !self.reading() {
            return None;
        }
        match input {
            Input::Reader(Event::Button(Button::Page(key))) => Some(key),
            Input::Reader(Event::Touch(Gesture::Tap(0..480, 752..800)))
                if self.app.session().shows_footer() =>
            {
                None
            }
            Input::Reader(Event::Touch(g)) => match touch::page(self.app.frame(), g) {
                Some(PageAction::Turn(key)) => Some(key),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn app(&self) -> &App<'a> {
        &self.app
    }
    pub fn levels(&self) -> (u8, u8) {
        self.light.levels()
    }

    /// Allows the board to poll serial more often than ordinary input.
    pub fn usb_active(&self) -> bool {
        matches!(self.overlay.as_ref().map(|o| &o.view), Some(View::Usb(panel)) if panel.active())
    }

    /// One cancellable slice between input polls. Prioritize the likely
    /// next turn, then finish the chapter count, even when RAM is tight.
    pub fn idle(&mut self, host: &impl Host) -> bool {
        if !self.reading() || self.loading() {
            return false;
        }
        self.app.session.prerender_next(|| {
            if host.prerender_memory_available() {
                frame(host).ok()
            } else {
                None
            }
        }) || self.app.session.index_chapter_idle()
    }

    /// Run only between input polls. Never present solely to update a total.
    /// A later page render or an explicit progress request uses the result.
    pub fn idle_chapter(&mut self) -> bool {
        self.reading() && !self.loading() && self.app.session.index_chapter_idle()
    }

    pub fn loading(&self) -> bool {
        if self
            .overlay
            .as_ref()
            .is_some_and(|o| matches!(o.shortcut, Shortcut::Matched(_)))
        {
            return true;
        }
        #[cfg(feature = "catalog")]
        if let Some(View::Catalog(browser)) = self.overlay.as_ref().map(|o| &o.view) {
            return browser.loading();
        }
        matches!(
            self.overlay.as_ref().map(|o| &o.view),
            Some(View::Finding(_))
        ) || self.usb_active()
            || self.checking()
            || self.scanning()
            || (self.overlay.is_none()
                && (self.app.session().tools().loading()
                    || self.app.session().collection_loading()))
    }

    /// Inspect input before dispatch. All non-editor transitions require
    /// the regular display path, including masking or revealing a password.
    pub fn is_fast_key(&self, input: Input) -> bool {
        matches!((self.overlay.as_ref().map(|o| &o.view), input),
            (Some(View::Setup(form)), Input::Reader(event)) if form.fast_key(event))
    }

    /// Revealed drafts still accept buffered input while the panel is busy,
    /// but require full redraws to avoid leaving discarded text on screen.
    pub fn can_buffer_key(&self, input: Input) -> bool {
        matches!((self.overlay.as_ref().map(|o| &o.view), input),
            (Some(View::Setup(form)), Input::Reader(event)) if form.can_buffer(event))
    }

    fn scanning(&self) -> bool {
        match self.overlay.as_ref().map(|o| &o.view) {
            Some(View::Setup(form)) => form.scanning(),
            Some(View::Device(menu)) => menu.scanning(),
            _ => false,
        }
    }

    fn finish_scan(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        networks: Option<connect::Networks>,
    ) -> Result<bool> {
        match self.overlay.as_mut().map(|o| &mut o.view) {
            Some(View::Setup(form)) => form.finish_scan(networks),
            Some(View::Device(menu)) => menu.finish_scan(networks)?,
            _ => return Ok(false),
        }
        self.redraw(panel)
    }

    fn checking(&self) -> bool {
        matches!(
            self.overlay.as_ref().map(|o| &o.view),
            Some(View::Checking(_))
        )
    }

    fn save_light(&mut self) -> io::Result<()> {
        if self.light != self.saved {
            if let Err(err) = self.light.save(self.root) {
                self.save_failed(Save::Frontlight);
                return Err(err);
            }
            self.saved = self.light;
        }
        Ok(())
    }

    fn change_light(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        (brightness, warmth): (u8, u8),
    ) -> Result<bool> {
        let applied = host.light(brightness, warmth).is_ok();
        if applied {
            self.light = self.light.applied(brightness, warmth);
        }
        match self.overlay.as_mut().map(|o| &mut o.view) {
            Some(View::Light(settings, _)) => {
                if applied {
                    settings.set_levels(brightness, warmth);
                } else {
                    let (level, warmth) = self.light.levels();
                    *settings = settings::Settings::new(level, warmth);
                }
            }
            Some(View::Device(menu)) if applied => {
                if !menu.update_frontlight(brightness) {
                    return Ok(false);
                }
            }
            _ => return Ok(false),
        }
        self.redraw(panel)
    }

    fn open_setup(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        catalog: bool,
    ) -> Result<bool> {
        let worker = host.reviewer().ok_or("missing connection host")?;
        let mut form = if worker.tailnet() {
            connect::Form::tailnet()
        } else {
            connect::Form::default()
        };
        form.catalog = catalog;
        form.persistent_tailnet = worker.persistent_tailnet();
        super::profile::restore(self.root, &mut form, worker.profile_device());
        if worker.discovery() {
            form.enable_discovery();
        }
        self.show(panel, host, View::Setup(Box::new(form)))
    }

    /// Draw over the acknowledged page, retaining its links, saved
    /// underlines and footer. Only arm targets after a successful refresh.
    fn show_on_page(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        draw: impl FnOnce(&mut Frame, &App<'_>) -> Result<View>,
    ) -> Result<bool> {
        if let Some(overlay) = &mut self.overlay {
            let view = draw(&mut overlay.frame, &self.app)?;
            panel.present(&overlay.frame)?;
            overlay.view = view;
        } else {
            let mut image = frame(host)?;
            let view = draw(&mut image, &self.app)?;
            panel.present(&image)?;
            self.app.step(panel, Event::Sleep, &LABELS)?;
            self.overlay = Some(Overlay {
                view,
                frame: image,
                from_home: false,
                shortcut: Shortcut::None,
            });
        }
        Ok(false)
    }

    fn show(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        view: View,
    ) -> Result<bool> {
        self.stage(panel, host, view)?;
        self.redraw(panel)
    }

    // A ready sync shortcut goes straight to the cancellable wait screen.
    // Suspend the page and allocate its overlay without painting the form.
    fn stage(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        view: View,
    ) -> Result<()> {
        if let Some(current) = &mut self.overlay {
            current.from_home |= matches!(view, View::Home(_));
            if current.from_home || matches!(current.shortcut, Shortcut::Matched(_)) {
                current.shortcut = Shortcut::None;
            }
            current.view = view;
        } else {
            let frame = frame(host)?;
            self.app.step(panel, Event::Sleep, &LABELS)?;
            self.overlay = Some(Overlay {
                from_home: matches!(view, View::Home(_)),
                shortcut: Shortcut::None,
                view,
                frame,
            });
        }
        Ok(())
    }

    fn redraw(&mut self, panel: &mut impl Display<Error = io::Error>) -> Result<bool> {
        let overlay = self.overlay.as_mut().ok_or("missing overlay")?;
        match &mut overlay.view {
            View::Appearance(editor, book) => {
                let passage = if *book {
                    self.app.session().reader().page_text()
                } else {
                    ""
                };
                editor.draw_with_passage(
                    &mut overlay.frame,
                    appearance::catalog(self.root),
                    passage,
                )?
            }
            View::Selection(s) => s.draw(&mut overlay.frame, &self.app)?,
            View::Marks(marks) => marks.draw(&mut overlay.frame, self.app.session().reader())?,
            View::Usb(usb) => usb.draw(&mut overlay.frame, self.root)?,
            View::Device(menu) => menu.draw(&mut overlay.frame)?,
            View::Finding(_) => {
                let mut page = review::screen::Screen::new(&mut overlay.frame, "Wi-Fi")?;
                page.center(270, 26, "Finding saved networks…")?;
                page.button(review::screen::Target::Cancel, "Cancel", true)?;
            }
            View::Statistics(stats) => stats.draw(&mut overlay.frame)?,
            View::Home(home) => {
                let session = self.app.session();
                let title = session.path().map(|path| {
                    session
                        .reader()
                        .title()
                        .or_else(|| path.file_stem()?.to_str())
                        .unwrap_or("Current book")
                });
                let totals = session.tools().totals();
                home.draw(
                    &mut overlay.frame,
                    title,
                    totals.active_ms,
                    totals.turns,
                    session.reader().author(),
                )?;
            }
            #[cfg(feature = "catalog")]
            View::Catalog(browser) => {
                browser.present(&mut overlay.frame, panel)?;
                return Ok(false);
            }
            View::Note(note) => {
                notes::draw(note, &mut overlay.frame, &self.app);
            }
            View::Contents(toc) => {
                toc.draw(self.app.session().reader(), &mut overlay.frame, UI_FONT)?;
            }
            View::ChapterUnavailable => {
                let mut page = review::screen::Screen::new(&mut overlay.frame, "Contents")?;
                page.center(270, 29, "Couldn’t open this chapter.")?;
                page.button(review::screen::Target::Dismiss, "Back", true)?;
            }
            View::Menu(menu) => menu.draw_on(
                &mut overlay.frame,
                self.app.frame(),
                self.app.session().reader(),
            )?,
            View::Setup(form) => form.draw(&mut overlay.frame)?,
            View::Checking(pending) => pending.draw(&mut overlay.frame)?,
            View::Review(menu) => {
                menu.present(&mut overlay.frame, |frame| panel.present(frame))?;
                return Ok(false);
            }
            View::Result(result) => review::notice(&mut overlay.frame, *result)?,
            View::Light(settings, battery) => settings.draw_on(
                &mut overlay.frame,
                *battery,
                (!self.in_settings && self.app.session().displayed().is_some())
                    .then_some(self.app.frame()),
            )?,
            View::Warning(title) => draw_list(
                &mut overlay.frame,
                UI_FONT,
                title,
                &["Check SD card", "Dismiss"],
                1,
            )?,
        }
        panel.present(&overlay.frame)?;
        Ok(false)
    }

    fn home(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
    ) -> Result<bool> {
        self.in_settings = false;
        self.resume_service = None;
        self.pending_network = None;
        let session = self.app.session();
        let has_book = session.displayed().is_some();
        let cover = session.path().filter(|_| has_book).and_then(|path| {
            self.cover
                .get(session.reader(), path, host.cover_memory_available())
        });
        if let Some(reason) = self.cover.failure.take() {
            self.record_diagnostic(Kind::Cover, [1, reason, 0, 0]);
        }
        self.show(
            panel,
            host,
            View::Home(
                home::Home::new(has_book)
                    .connected(host.has_catalog())
                    .status(self.battery, has_book.then(|| self.app.session().reader()))
                    .with_cover(cover),
            ),
        )
    }

    // Home retains either the shelf or a book. Return to that exact frame
    // when possible, otherwise swap surfaces without a redundant repaint.
    fn leave_home(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        library: bool,
    ) -> Result<bool> {
        self.overlay = None;
        if self.app.state == State::ColdShelf {
            self.app.start_with_labels(panel, &LABELS)?;
        } else {
            let session = self.app.session();
            let switching = session.library_open() != library;
            let nested = session.shelf_actions_open()
                || session.tools().active()
                || session.screen().menu_open();
            if switching && nested {
                // Home hides the modal. Cancel it without
                // flashing a page or reporting a spurious reading interval.
                self.app.session.dismiss_hidden_modal(&self.app.frame)?;
            }
            if switching || nested {
                self.replace(panel, Button::HoldMiddle)?;
            } else {
                if !library && self.app.session.set_battery(self.battery) {
                    self.app.session.refresh_footer(&mut self.app.frame)?;
                }
                self.app.step(panel, Event::Wake, &LABELS)?;
            }
        }
        Ok(false)
    }

    fn replace(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        button: Button,
    ) -> Result<()> {
        self.overlay = None;
        self.app.session.resume_reading();
        self.app.state = State::Awake;
        self.app.step(panel, Event::Button(button), &LABELS)
    }

    fn light_panel(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
    ) -> Result<bool> {
        let battery = host.battery();
        self.battery = battery;
        let (level, warmth) = self.light.levels();
        let view = View::Light(settings::Settings::new(level, warmth), battery);
        self.show(panel, host, view)
    }

    fn close(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
    ) -> Result<bool> {
        if matches!(
            self.overlay.as_ref().map(|o| &o.view),
            Some(View::Light(..))
        ) && self.save_light().is_err()
        {
            return self.show(panel, host, View::Warning("Light not saved"));
        }
        if self.overlay.as_ref().is_some_and(|o| o.from_home) {
            return self.home(panel, host);
        }
        if self.plain_page() && self.app.session.set_battery(self.battery) {
            self.app.session.refresh_footer(&mut self.app.frame)?;
        }
        self.app.step(panel, Event::Wake, &LABELS)?;
        self.overlay = None;
        Ok(false)
    }

    fn sleep(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
    ) -> Result<bool> {
        if self.app.state == State::Awake {
            self.app.step(panel, Event::Sleep, &LABELS)?;
        }
        if self.app.session.checkpoint().is_err() {
            self.save_failed(Save::Checkpoint);
            return self.show(panel, host, View::Warning("Save failed"));
        }
        if self.save_light().is_err() {
            return self.show(panel, host, View::Warning("Save failed"));
        }
        Ok(true)
    }

    fn plain_page(&self) -> bool {
        let s = self.app.session();
        !s.library_open() && !s.screen().menu_open() && !s.tools().active()
    }

    // Only replace the previous view once Cancel actually reached the panel.
    // Move the boxed form directly into the worker without allocating an
    // empty replacement and keep the same overlay frame across every phase.
    fn start_request(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        event: Event,
        check: Check,
    ) -> Result<bool> {
        #[cfg(feature = "catalog")]
        if matches!(self.overlay.as_ref().map(|o| &o.view),Some(View::Setup(f)) if f.catalog)
            && check == Check::Progress
        {
            return self.browse(panel, host, event);
        }
        let View::Setup(form) = self.show_wait(panel, None, event)? else {
            unreachable!("only setup starts a check");
        };
        let session = self.app.session();
        // Account tests have no document, even when launched over a suspended book.
        let check = match (check, form.mode) {
            (Check::Progress, connect::Mode::Account) => Check::Account,
            (Check::Progress, connect::Mode::Enroll) => Check::Tailscale,
            _ => check,
        };
        if check != Check::Progress {
            self.pending_network = None;
        }
        let start = match (host.reviewer(), session.path(), session.displayed()) {
            (Some(worker), _, _) if check != Check::Progress => worker.begin(
                check,
                form,
                self.root,
                sinopia_core::ReadingPosition {
                    chapter: None,
                    byte_offset: 0,
                },
            ),
            (Some(worker), Some(path), Some(position)) => worker.begin_at(
                self.root,
                check,
                form,
                path,
                session.reader().book_id(),
                position,
            ),
            _ => Err(Outcome::NoBook),
        };
        if let Err(failure) = start {
            return self.show(panel, host, View::Result(failure));
        }
        Ok(false)
    }

    fn show_wait(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        confirmed: Option<Transfer>,
        event: Event,
    ) -> Result<View> {
        let overlay = self.overlay.as_mut().ok_or("missing review")?;
        let pending = review::Pending::new(confirmed, event);
        pending.draw(&mut overlay.frame)?;
        panel.present(&overlay.frame)?;
        Ok(core::mem::replace(
            &mut overlay.view,
            View::Checking(pending),
        ))
    }

    fn confirm_transfer(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        action: Transfer,
        event: Event,
    ) -> Result<bool> {
        // Present the cancel control before starting any I/O. The held
        // review owns the original form and cannot retarget a different host.
        self.show_wait(panel, Some(action), event)?;
        let session = self.app.session();
        let worker = host.reviewer().ok_or("review host unavailable")?;
        let result = match (session.path(), session.displayed()) {
            (Some(path), Some(position)) => {
                worker.confirm(action, path, session.reader().book_id(), position)
            }
            _ => Err(Outcome::NoBook),
        };
        if let Err(reason) = result {
            worker.cancel();
            return self.show(panel, host, View::Result(reason));
        }
        Ok(false)
    }

    fn finish_review(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        outcome: Outcome,
        confirmed: Option<Transfer>,
    ) -> Result<bool> {
        let worker = host.reviewer().ok_or("review host unavailable")?;
        if let Some(name) = self.pending_network.take()
            && matches!(
                outcome,
                Outcome::Same
                    | Outcome::Ahead
                    | Outcome::Behind
                    | Outcome::Missing
                    | Outcome::MissingPointer
                    | Outcome::Unmapped
                    | Outcome::LocalUnmapped
            )
        {
            device::promote(self.root, worker.profile_device(), &name);
        }
        if confirmed.is_none()
            && matches!(outcome, Outcome::Ahead | Outcome::Behind | Outcome::Missing)
            && let Some(upload @ (Transfer::Publish | Transfer::SetNow)) = worker.upload()
        {
            let session = self.app.session();
            let menu = transfer::Menu::new(outcome, upload).with_positions(
                session.reader(),
                session.displayed(),
                worker.server_position(),
            );
            return self.show(panel, host, View::Review(menu));
        }
        // A plain check can never move the reader. While checking, all
        // book navigation is suspended and only the worker can read the file.
        if let Outcome::Restore(target) = outcome {
            if confirmed != Some(Transfer::Restore) {
                return self.show(panel, host, View::Result(Outcome::Changed));
            }
            let session = &mut self.app.session;
            let previous = session.displayed().ok_or("missing shown passage")?;
            if session
                .restore_sync(&mut self.app.frame, panel, previous, target)
                .is_err()
            {
                return self.show(panel, host, View::Result(Outcome::SaveFailed));
            }
            self.app.state = State::Awake;
            self.overlay = None;
            return Ok(false);
        }
        if let (Some(mut form), Some(message)) = (worker.take_form(), review::correction(outcome)) {
            if form.mode == connect::Mode::Enroll {
                return self.private(panel, host, Some(message));
            }
            form.message = Some(if form.catalog && outcome == Outcome::WifiOk {
                "Wi-Fi connected."
            } else {
                message
            });
            return self.show(panel, host, View::Setup(form));
        }
        self.show(panel, host, View::Result(outcome))?;
        if outcome == Outcome::Same
            && confirmed.is_none()
            && let Some(overlay) = &mut self.overlay
            && matches!(overlay.shortcut, Shortcut::Sync)
        {
            // Start the notice timer after the e-ink refresh completes.
            overlay.shortcut = Shortcut::Matched(host.now());
        }
        Ok(false)
    }

    /// True means all saves succeeded. Drop Reader and unmount before sleep.
    pub fn step(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        input: Input,
        host: &mut impl Host,
    ) -> Result<bool> {
        if self.drive_requested {
            return Ok(false);
        }
        let before = self.app.session.pending_saves();
        let hit = match self.hit.take() {
            Some((raw, hit)) if raw == input => hit,
            _ => self.link_at(input),
        };
        let mapped = self.map_input(input);
        if hit.is_some() || self.turn_direction(mapped) != Some(sinopia_core::Input::Next) {
            self.app.session.discard_prerender();
        }
        let result = if let Some(note) = hit {
            self.open_note(panel, host, note)
        } else {
            self.dispatch(panel, mapped, host)
        };
        if self.diagnostics_enabled() {
            // Observe new failures only. Idle polls must never flood the log.
            let after = self.app.session.pending_saves();
            if after.0 && !before.0 {
                self.save_failed(Save::Position);
            }
            if after.1 && !before.1 {
                self.save_failed(Save::Typography);
            }
        }
        let mut failures = self.app.session.take_cover_failures();
        while failures != 0 {
            self.record_diagnostic(Kind::Cover, [3, failures.trailing_zeros(), 0, 0]);
            failures &= failures - 1;
        }
        if result.is_err() && self.usb_active() {
            self.abort_usb(host);
        }
        #[cfg(feature = "catalog")]
        if result.is_err()
            && let Some(overlay) = &mut self.overlay
            && matches!(overlay.view, View::Catalog(_))
        {
            if let Some(worker) = host.reviewer() {
                worker.cancel();
            }
            // Drop credentials, paths and stale controls even on a rejected
            // refresh. Keep the overlay until a safe return to Home. The
            // underlying book is suspended and a cold shelf has no page.
            overlay.view = View::Warning("Catalog closed");
            overlay.frame.clear();
        }
        // A rejected approval, wait screen or transfer choice must not
        // strand a job or leave a detached review available for retry.
        if result.is_err()
            && let Some(overlay) = &mut self.overlay
            && matches!(overlay.view, View::Checking(_) | View::Review(_))
            && let Some(worker) = host.reviewer()
        {
            overlay.cancel_review(worker);
        }
        result
    }

    fn dispatch(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        input: Input,
        host: &mut impl Host,
    ) -> Result<bool> {
        use home::Action as H;
        use menu::Action as M;
        use settings::Action as L;
        if input == Input::Reader(Event::HoldHome) {
            if self.reading()
                && self.app.session().displayed().is_some()
                && host.reviewer().is_some()
            {
                if let Err(error) = self.account(panel, host, false, true, Event::HoldHome) {
                    // A failed first refresh must not leave invisible setup or
                    // submit controls on top of the last acknowledged page.
                    if self.overlay.is_some() {
                        self.close(panel, host)?;
                    }
                    return Err(error);
                }
                if let Some(overlay) = &mut self.overlay {
                    overlay.shortcut = Shortcut::Sync;
                }
            }
            return Ok(false);
        }
        if input == Input::Reader(Event::Poll)
            && let Some(Overlay {
                shortcut: Shortcut::Matched(since),
                ..
            }) = &self.overlay
            && host.now().saturating_duration_since(*since) >= Duration::from_millis(1500)
        {
            return self.close(panel, host);
        }
        if input == Input::ToggleFrontlight {
            return self.change_light(panel, host, self.light.toggled());
        }
        if matches!(self.overlay.as_ref().map(|o| &o.view), Some(View::Usb(_))) {
            match input {
                Input::Home | Input::Sleep | Input::Reader(Event::Sleep) => self.abort_usb(host),
                Input::Reader(event) => return self.usb_input(panel, host, event),
                _ => return Ok(false),
            }
        }
        #[cfg(feature = "catalog")]
        if self
            .overlay
            .as_ref()
            .is_some_and(|o| matches!(o.view, View::Catalog(_)))
        {
            if matches!(
                input,
                Input::Home | Input::Sleep | Input::Reader(Event::Sleep)
            ) {
                if let Some(worker) = host.reviewer() {
                    worker.cancel();
                }
            } else {
                return self.catalog_step(panel, input, host);
            }
        }
        if matches!(
            self.overlay.as_ref().map(|o| &o.view),
            Some(View::Finding(_))
        ) {
            let worker = host.reviewer().ok_or("missing scanner")?;
            match input {
                Input::Reader(Event::Poll) => {
                    return match worker.poll_scan() {
                        Some(answer) => self.find_network(panel, host, answer.ok()),
                        None => Ok(false),
                    };
                }
                Input::Home | Input::Sleep | Input::Reader(Event::Sleep) => worker.cancel(),
                Input::Settings => return Ok(false),
                Input::Reader(Event::Button(Button::HoldMiddle | Button::Middle)) => {
                    worker.cancel();
                    return self.close(panel, host);
                }
                Input::Reader(Event::Touch(Gesture::Tap(x, y)))
                    if review::screen::Target::Cancel.contains(x, y) =>
                {
                    worker.cancel();
                    return self.close(panel, host);
                }
                _ => return Ok(false),
            }
        }
        if self.scanning() {
            let worker = host.reviewer().ok_or("missing Wi-Fi scanner")?;
            match input {
                Input::Reader(Event::Poll) => {
                    return match worker.poll_scan() {
                        None => Ok(false),
                        Some(result) => self.finish_scan(panel, result.ok()),
                    };
                }
                Input::Home | Input::Sleep | Input::Reader(Event::Sleep) => worker.cancel(),
                _ => {}
            }
        }
        // Never access saved state, leave the overlay or drop the card
        // while the worker may still be reading the selected EPUB.
        if let Some(overlay) = &mut self.overlay {
            if let View::Checking(job) = &mut overlay.view {
                let worker = host.reviewer().ok_or("review host unavailable")?;
                match input {
                    Input::Reader(Event::Poll) => {
                        if let Some(outcome) = worker.poll() {
                            let confirmed = job.confirmed;
                            return self.finish_review(panel, host, outcome, confirmed);
                        }
                        if job.update(&mut overlay.frame, worker)? {
                            panel.present(&overlay.frame)?;
                        }
                        return Ok(false);
                    }
                    Input::Reader(Event::Sleep) | Input::Home | Input::Sleep => {
                        overlay.cancel_review(worker)
                    }
                    Input::Reader(event) if job.should_cancel(&overlay.frame, event) => {
                        overlay.cancel_review(worker);
                        if matches!(overlay.view, View::Result(Outcome::Unverified)) {
                            return self.redraw(panel);
                        }
                        return self.close(panel, host);
                    }
                    _ => return Ok(false),
                }
            } else if matches!(overlay.view, View::Review(_))
                && matches!(
                    input,
                    Input::Home | Input::Sleep | Input::Reader(Event::Sleep)
                )
            {
                overlay.cancel_review(host.reviewer().ok_or("review host unavailable")?);
            }
        }
        let event = match input {
            Input::Sleep | Input::Reader(Event::Sleep) => return self.sleep(panel, host),
            Input::Reader(Event::Wake) => return Ok(false),
            Input::Home => {
                if self
                    .overlay
                    .as_ref()
                    .is_some_and(|o| matches!(o.view, View::Home(_)))
                {
                    return Ok(false);
                }
                if self.save_light().is_err() {
                    return self.show(panel, host, View::Warning("Light not saved"));
                }
                return self.home(panel, host);
            }
            Input::Settings
                if self.overlay.as_ref().is_some_and(|o| {
                    matches!(o.view, View::Setup(_) | View::Result(_) | View::Review(_))
                }) =>
            {
                return Ok(false);
            }
            Input::Settings => {
                return if self
                    .overlay
                    .as_ref()
                    .is_some_and(|o| matches!(o.view, View::Light(..) | View::Warning(_)))
                {
                    self.close(panel, host)
                } else {
                    self.light_panel(panel, host)
                };
            }
            Input::ToggleFrontlight => unreachable!("handled before navigation"),
            Input::Reader(event) => event,
        };
        let event = match self.overlay.as_mut().map(|o| (&mut o.view, &o.frame)) {
            None => {
                if let Event::Touch(g) = event
                    && let Some(selection) = self
                        .app
                        .session
                        .begin_dictionary_highlight(&mut self.app.frame, g)?
                {
                    return self.show_selection(panel, host, selection);
                }
                let session = self.app.session();
                let shelf = session.library_open() && !session.shelf_actions_open();
                let tap_home = matches!(event, Event::Touch(Gesture::Tap(x, y))
                    if touch::portrait_shelf(x, y) == Some(touch::ShelfTarget::Home));
                if (shelf && tap_home)
                    || ((shelf || self.plain_page()) && event == Event::Button(Button::HoldMiddle))
                {
                    return self.home(panel, host);
                }
                if self.reading()
                    && session.shows_footer()
                    && matches!(event, Event::Touch(Gesture::Tap(0..480, 752..800)))
                {
                    return self.open_marks(panel, host, true);
                }
                if self.reading()
                    && let Event::Touch(Gesture::Hold(x, y)) = event
                {
                    return if self.lookup {
                        self.select_at(panel, host, x, y)
                    } else {
                        Ok(false)
                    };
                }
                let open = match event {
                    Event::Touch(g) => {
                        touch::page(self.app.frame(), g) == Some(PageAction::Typography)
                    }
                    Event::Button(Button::Middle) => true,
                    _ => false,
                };
                if open && self.plain_page() {
                    let menu = self.reading_menu(host);
                    return self.show(panel, host, View::Menu(menu));
                }
                event
            }
            #[cfg(feature = "catalog")]
            Some((View::Catalog(_), _)) => return Ok(false),
            Some((View::Checking(_), _)) => return Ok(false),
            Some((View::Review(menu), frame)) => {
                use transfer::Action;
                return match menu.input(frame, event) {
                    Action::None => Ok(false),
                    Action::Redraw => self.redraw(panel),
                    Action::Keep => {
                        self.overlay
                            .as_mut()
                            .ok_or("missing review")?
                            .cancel_review(host.reviewer().ok_or("review host unavailable")?);
                        self.close(panel, host)
                    }
                    Action::Confirm(action) => self.confirm_transfer(panel, host, action, event),
                };
            }
            Some((View::Result(_), frame)) => {
                return if review::dismiss(frame, event) {
                    self.close(panel, host)
                } else {
                    Ok(false)
                };
            }
            Some((View::Appearance(_, _), _)) => return self.reading_input(panel, host, event),
            Some((View::Device(_), _)) => return self.device_input(panel, host, event),
            Some((View::Finding(_) | View::Usb(_), _)) => return Ok(false),
            Some((View::Setup(form), _)) => {
                use connect::Action;
                let mode = form.mode;
                let was_scanning = form.scanning();
                let action = form.input(event);
                if mode == connect::Mode::Session
                    && action == Action::Redraw
                    && form.saved
                    && !form.remember()
                {
                    match super::profile::forget_account(self.root, form.catalog) {
                        Ok(()) => {
                            form.saved = false;
                            form.message = Some("Saved setup removed from card.");
                        }
                        Err(_) => {
                            form.remember = true;
                            form.save_passwords = form.can_save_passwords;
                            form.message = Some("Could not forget setup. Check card.");
                        }
                    }
                }
                if was_scanning && !form.scanning() {
                    host.reviewer().ok_or("missing Wi-Fi scanner")?.cancel();
                }
                let check = match action {
                    Action::TestService => return self.run_service(panel, host, event),
                    Action::ForgetAccount => return self.forget_prompt(panel, host),
                    Action::Close if mode == connect::Mode::Network => {
                        return self.networks(panel, host, None);
                    }
                    Action::Close if mode == connect::Mode::Account => {
                        return self.preferences(panel, host, None);
                    }
                    Action::Check if mode != connect::Mode::Session => {
                        return self.save_setup(panel, host, event);
                    }
                    Action::ForgetTailnet => {
                        form.message =
                            Some(if host.reviewer().is_some_and(|w| w.forget_tailnet()) {
                                "Signed out of Tailscale on this reader."
                            } else {
                                "Sign-out failed. Restart and retry."
                            });
                        return self.redraw(panel);
                    }
                    Action::Scan => {
                        self.redraw(panel)?;
                        if host.reviewer().is_some_and(|w| w.start_scan().is_ok()) {
                            return Ok(false);
                        }
                        return self.finish_scan(panel, None);
                    }
                    Action::None => return Ok(false),
                    Action::Redraw => return self.redraw(panel),
                    Action::Close => return self.close(panel, host),
                    Action::Wifi => Check::Wifi,
                    Action::Check => Check::Progress,
                };
                if check == Check::Progress && form.remember() {
                    let device = host.reviewer().and_then(|w| w.profile_device());
                    if super::profile::save_form(self.root, form, device).is_err() {
                        form.message = Some("Check card or turn off Remember.");
                        return self.redraw(panel);
                    }
                    form.saved = true;
                }
                return self.start_request(panel, host, event, check);
            }
            Some((View::Statistics(_), _)) => return self.statistics_input(panel, host, event),
            Some((View::Home(home), _)) => {
                return match home.input(event) {
                    H::None => Ok(false),
                    H::Redraw => self.redraw(panel),
                    H::Catalog => {
                        #[cfg(feature = "catalog")]
                        {
                            return self.account(panel, host, true, true, event);
                        }
                        #[cfg(not(feature = "catalog"))]
                        Ok(false)
                    }
                    H::Statistics => self.statistics(panel, host),
                    H::Continue => self.leave_home(panel, false),
                    H::Library => self.leave_home(panel, true),
                    H::Settings => self.preferences(panel, host, None),
                };
            }
            Some((View::Warning(_), _)) => {
                return if matches!(event, Event::Touch(Gesture::Tap(..)) | Event::Button(_)) {
                    self.close(panel, host)
                } else {
                    Ok(false)
                };
            }
            Some((View::Light(settings, _), _)) => {
                match settings.input(event) {
                    L::None => return Ok(false),
                    L::Close if self.in_settings => {
                        if self.save_light().is_err() {
                            return self.show(panel, host, View::Warning("Light not saved"));
                        }
                        return self.preferences(panel, host, None);
                    }
                    L::Close => return self.close(panel, host),
                    L::Light(level, warmth) => {
                        return self.change_light(panel, host, (level, warmth));
                    }
                    L::Toggle => return self.change_light(panel, host, self.light.toggled()),
                    L::Redraw => {}
                }
                return self.redraw(panel);
            }
            Some((View::ChapterUnavailable, frame)) => {
                return if review::dismiss(frame, event) {
                    self.close(panel, host)
                } else {
                    Ok(false)
                };
            }
            Some((View::Contents(toc), _)) => {
                use menu::ChapterAction as C;
                return match toc.input(event, self.app.session().reader()) {
                    C::Redraw => self.redraw(panel),
                    C::Menu => {
                        let menu = self.reading_menu(host);
                        self.show(panel, host, View::Menu(menu))
                    }
                    C::Closed => self.close(panel, host),
                    C::Jump(index) => self.show_chapter(panel, host, index),
                    C::None => Ok(false),
                };
            }
            Some((View::Note(_), _)) => return self.note_input(panel, host, event),
            Some((View::Selection(_), _)) => return self.selection_input(panel, host, event),
            Some((View::Marks(_), _)) => return self.marks_input(panel, host, event),
            Some((View::Menu(menu), _)) => {
                let next = match menu.input(event) {
                    M::None => return Ok(false),
                    M::Redraw => return self.redraw(panel),
                    M::Close => return self.close(panel, host),
                    M::Notes => {
                        let note = sinopia_reader::notes::Panel::list(self.app.session().reader());
                        return self.open_note(panel, host, Box::new(note));
                    }
                    M::JumpBack => return self.jump_link(panel, host, None),
                    M::Marks => return self.open_marks(panel, host, false),
                    M::Contents => {
                        let mut toc = menu::Contents::default();
                        toc.open(self.app.session().reader());
                        return self.show(panel, host, View::Contents(toc));
                    }
                    M::Sync => return self.account(panel, host, false, true, event),
                    M::Stats => return self.statistics(panel, host),
                    M::Chapter(index) => return self.show_chapter(panel, host, index),
                    M::Light => return self.light_panel(panel, host),
                    M::Sleep => return self.sleep(panel, host),
                    M::Library => Button::HoldMiddle,
                    M::Typography => return self.appearance(panel, host, true),
                    M::Tools => Button::Tools,
                };
                self.replace(panel, next)?;
                return Ok(false);
            }
        };
        // Ignore repeated presses at a book boundary. Sample before the
        // page is painted so the gauge never needs a separate refresh.
        if let Some(direction) = self.turn_direction(Input::Reader(event))
            && match direction {
                sinopia_core::Input::Next => !self.app.session().reader().is_last(),
                sinopia_core::Input::Previous => !self.app.session().reader().is_first(),
            }
        {
            self.battery_turns = self.battery_turns.wrapping_add(1);
            if self.battery_turns.is_multiple_of(8) {
                self.battery = host.battery();
                self.app.session.set_battery(self.battery);
            }
        }
        self.app.step(panel, event, &LABELS)?;
        if self.app.session.take_saved_request() {
            return self.open_marks(panel, host, false);
        }
        Ok(false)
    }
}
