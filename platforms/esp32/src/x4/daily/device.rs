//! Device preferences are available before the first book opens. Services
//! keep separate logins. Only an explicit book or catalog action starts I/O.
use super::super::profile::{self, wifi};
use super::{
    Button, Display, Event, Frame, Gesture, Host, Reader, Result, View, connect, io,
    review::screen::{Screen, Target},
};
use alloc::{boxed::Box, string::String, vec::Vec};
use sinopia_core::{Input as Direction, touch::TapZones};
use sinopia_storage::fat;
use std::{fs, path::Path};

mod hardware;
pub(super) mod list;
mod network;
mod zones;
pub(super) use hardware::Options;

pub(super) fn load_zones(root: &Path) -> TapZones {
    zones::load(root).unwrap_or_default()
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Item {
    Reading,
    Library,
    Layout(&'static str),
    Dictionary,
    Lookup(bool),
    Device,
    Install,
    Drive,
    Start,
    Timer,
    SleepScreen,
    Refresh,
    Keys,
    Fonts,
    Font(usize),
    Storage,
    Diagnostics,
    Recording,
    ExportDiagnostics,
    ClearHistory,
    ConfirmClear,
    Choose(Options),
    Zones,
    Zone(TapZones),
    Light,
    Networks,
    Private,
    Account(bool),
    Add,
    Network(usize),
    Scan,
    Nearby(usize),
    NearbyPage(bool),
    Toggle,
    SignIn,
    SignOut,
    Confirm,
    Back,
}
enum Page {
    Main,
    Library,
    Dictionary,
    Device,
    Diagnostics { lost: bool },
    ClearHistory,
    Usb,
    Timer,
    SleepScreen,
    Refresh,
    Keys,
    Fonts,
    Storage(Option<(u64, u64)>),
    Zones,
    Wifi(network::Discovery),
    Tailnet,
    SignOut,
    Forget(Box<connect::Form>),
}
pub(super) struct Panel {
    page: Page,
    rows: Vec<(Item, String)>,
    focus: usize,
    active: Option<usize>,
    battery: Option<u8>,
    note: Option<&'static str>,
}

impl Panel {
    fn new(page: Page) -> Result<Self> {
        let mut rows = Vec::new();
        rows.try_reserve_exact(if matches!(page, Page::Wifi(_)) { 10 } else { 9 })?;
        Ok(Self {
            page,
            rows,
            focus: 0,
            active: None,
            battery: None,
            note: None,
        })
    }
    fn add(&mut self, item: Item, label: &str) -> Result<()> {
        let mut text = String::new();
        text.try_reserve_exact(label.len())?;
        text.push_str(label);
        self.rows.push((item, text));
        Ok(())
    }
    fn choice(&mut self, item: Item, label: &str, active: bool) -> Result<()> {
        if active {
            self.focus = self.rows.len();
            self.active = Some(self.focus);
        }
        self.add(item, label)
    }
    fn focused(&self) -> Item {
        self.rows.get(self.focus).map_or(Item::Back, |row| row.0)
    }
    pub(super) fn update_frontlight(&mut self, brightness: u8) -> bool {
        if let Some((_, label)) = self.rows.iter_mut().find(|row| row.0 == Item::Light) {
            *label = alloc::format!("{brightness}%");
            return true;
        }
        false
    }
    pub(super) fn draw(&self, frame: &mut Frame) -> Result<()> {
        if self.hardware() {
            return self.draw_hardware(frame);
        }
        if matches!(self.page, Page::Main) {
            return self.draw_list(frame);
        }
        if matches!(self.page, Page::Wifi(_) | Page::Tailnet) {
            return self.draw_network(frame);
        }
        let mut s = Screen::new(
            frame,
            match self.page {
                Page::Main => unreachable!(),
                Page::Library => "Library layout",
                Page::Device
                | Page::Diagnostics { .. }
                | Page::ClearHistory
                | Page::Usb
                | Page::Storage(_)
                | Page::Keys
                | Page::SleepScreen
                | Page::Timer
                | Page::Refresh
                | Page::Fonts => unreachable!(),
                Page::Dictionary => "Dictionaries",
                Page::Zones => "Tap zones",
                Page::Wifi(_) => unreachable!(),
                Page::Tailnet | Page::SignOut => "Tailscale",
                Page::Forget(ref f) if f.mode == connect::Mode::Network => "Forget network?",
                Page::Forget(_) => "Forget account?",
            },
        )?;
        for (i, (item, title)) in self.rows.iter().enumerate() {
            match item {
                // Fit SSIDs up to 32 printable bytes even at maximum width.
                Item::Network(_) => s.network(i, title, i == self.focus)?,
                _ => s.button(Target::Row(i), title, i == self.focus)?,
            }
            if self.active == Some(i) {
                let y = 143 + 87 * i;
                let ink = if i == self.focus { 255 } else { 0 };
                for n in 0..21 {
                    for d in 0..4 {
                        s.frame
                            .set_gray(411 + n, y + 6 - usize::abs_diff(n, 7) + d, ink);
                    }
                }
            }
        }
        if let Some(note) = self.note {
            s.center(655, 22, note)?;
        }
        s.button(Target::Cancel, "Back", self.focus == self.rows.len())
    }
    fn input(&mut self, e: Event) -> Option<Item> {
        let count = self.rows.len();
        let i = match e {
            Event::Button(Button::HoldMiddle) => return Some(Item::Back),
            Event::Button(Button::Page(d)) => {
                self.focus = if d == Direction::Next {
                    (self.focus + 1) % (count + 1)
                } else {
                    (self.focus + count) % (count + 1)
                };
                return None;
            }
            Event::Button(Button::Middle) => return Some(self.focused()),
            Event::Touch(Gesture::Tap(x, y)) if self.hardware() => return self.hardware_tap(x, y),
            Event::Touch(Gesture::Tap(x, y)) if matches!(self.page, Page::Main) => {
                return self.list_tap(x, y);
            }
            Event::Touch(Gesture::Tap(x, y))
                if matches!(self.page, Page::Wifi(_) | Page::Tailnet) =>
            {
                return self.network_tap(x, y);
            }
            Event::Touch(Gesture::Tap(x, y)) if Target::Cancel.contains(x, y) => {
                return Some(Item::Back);
            }
            Event::Touch(Gesture::Tap(x, y)) => {
                (0..count).find(|&i| Target::Row(i).contains(x, y))?
            }
            _ => return None,
        };
        Some(self.rows[i].0)
    }
}

const ROUTE: &str = "Sinopia/x4route.txt";
fn enabled(root: &Path, device: [u8; 6]) -> io::Result<bool> {
    let path = root.join(ROUTE);
    // Only the current, complete file can enable private networking. An
    // interrupted toggle must never resurrect the previous "on" backup.
    if profile::inspect(&path, false, false)? {
        use std::io::Read;
        let mut file = fs::File::open(&path)?;
        if file.metadata()?.len() != 3 {
            return Ok(false);
        }
        let mut value = [0; 3];
        file.read_exact(&mut value)?;
        return Ok(&value == b"on\n");
    }
    if path.with_extension("bak").try_exists()? || path.with_extension("new").try_exists()? {
        return Ok(false);
    }
    // Old profiles only encoded the route through their saved endpoint.
    for catalog in [false, true] {
        let mut form = connect::Form::tailnet();
        form.catalog = catalog;
        profile::restore(root, &mut form, Some(device));
        if form.saved && form.uses_tailnet() {
            return Ok(true);
        }
    }
    Ok(false)
}
fn toggle(root: &Path, value: bool) -> io::Result<()> {
    fs::create_dir_all(root.join("Sinopia"))?;
    fat::save(
        &root.join(ROUTE),
        if value { "on\n" } else { "off\n" },
        |line| match line {
            "on\n" => Some(true),
            "off\n" => Some(false),
            _ => None,
        },
    )
}
fn id(host: &mut impl Host) -> Result<[u8; 6]> {
    host.reviewer()
        .and_then(|w| w.profile_device())
        .ok_or("device settings unavailable".into())
}

// Re-read the committed list. A changed or forgotten credential must never
// be copied back from a detached service request.
pub(super) fn promote(root: &Path, device: Option<[u8; 6]>, name: &str) {
    if let Some(device) = device
        && let Ok(saved) = wifi::load(root, device)
        && saved.names().next() != Some(name)
        && let Some(password) = saved.password(name)
    {
        let _ = wifi::save(root, device, name, password);
    }
}

impl Reader<'_> {
    pub(super) fn preferences(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        note: Option<&'static str>,
    ) -> Result<bool> {
        let mut menu = Panel::new(Page::Main)?;
        self.in_settings = true;
        menu.battery = self.battery.map(|(level, _)| level).filter(|&v| v <= 100);
        menu.add(
            Item::Reading,
            super::appearance::defaults(self.root).page_label(),
        )?;
        menu.add(Item::Library, self.app.session.library_layout())?;
        let dictionaries = match self.app.session().tools().dictionary_count() {
            _ if !self.lookup => "Off",
            Ok(0) => "None",
            Ok(1) => "1 found",
            Ok(2) => "2 found",
            Ok(3) => "3 found",
            Ok(_) => "4 found",
            Err(_) => "Check card",
        };
        menu.add(Item::Dictionary, dictionaries)?;
        menu.add(Item::Light, &alloc::format!("{}%", self.levels().0))?;
        menu.add(Item::Device, "")?;
        let catalog = host.has_catalog();
        if let Some(worker) = host.reviewer()
            && let Some(device) = worker.profile_device()
        {
            let networks = wifi::load(self.root, device).map(|saved| saved.names().count());
            let count = match networks {
                Ok(0) => "Set up".into(),
                Ok(n) => alloc::format!("{n} saved"),
                Err(_) => "Check card".into(),
            };
            menu.add(Item::Networks, &count)?;
            if worker.tailnet() {
                menu.add(
                    Item::Private,
                    match enabled(self.root, device) {
                        Ok(true) => "On",
                        Ok(false) => "Off",
                        Err(_) => "Check card",
                    },
                )?;
            }
            menu.add(Item::Account(false), "Manual")?;
            if catalog {
                menu.add(
                    Item::Account(true),
                    profile::catalog_status(self.root, device),
                )?;
            }
        }
        menu.note = note;
        self.show(panel, host, View::Device(menu))
    }

    pub(super) fn device_menu(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
    ) -> Result<bool> {
        let mut menu = Panel::new(Page::Device)?;
        menu.populate(self)?;
        self.show(panel, host, View::Device(menu))
    }

    pub(super) fn diagnostics_menu(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        note: Option<&'static str>,
    ) -> Result<bool> {
        let mut menu = Panel::new(Page::Diagnostics {
            lost: self.diagnostics.failed(),
        })?;
        menu.choice(Item::Recording, "Recording", self.diagnostics_enabled())?;
        menu.add(Item::ExportDiagnostics, "Export via USB")?;
        menu.add(Item::ClearHistory, "Clear history")?;
        menu.note = note;
        self.show(panel, host, View::Device(menu))
    }

    pub(super) fn networks(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        note: Option<&'static str>,
    ) -> Result<bool> {
        let mut menu = Panel::new(Page::Wifi(network::Discovery::Unavailable))?;
        let device = id(host)?;
        match wifi::load(self.root, device) {
            Ok(saved) => {
                for (i, name) in saved.names().enumerate() {
                    menu.add(Item::Network(i), name)?;
                }
                menu.wifi_controls(host.reviewer().is_some_and(|worker| worker.discovery()))?;
                menu.note = note;
            }
            Err(_) => menu.note = Some("Cannot read networks. Check SD card."),
        }
        self.show(panel, host, View::Device(menu))
    }
    pub(super) fn private(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        note: Option<&'static str>,
    ) -> Result<bool> {
        let mut menu = Panel::new(Page::Tailnet)?;
        let on = enabled(self.root, id(host)?).unwrap_or(false);
        menu.active = on.then_some(0);
        menu.add(
            Item::Toggle,
            if on {
                "Turn Tailscale off"
            } else {
                "Turn Tailscale on"
            },
        )?;
        menu.add(Item::Networks, "Wi-Fi")?;
        menu.add(Item::Account(false), "KOReader Sync")?;
        menu.add(Item::Account(true), "OPDS catalog")?;
        if host.reviewer().is_some_and(|w| w.persistent_tailnet()) {
            if on {
                menu.add(Item::SignIn, "Sign in to Tailscale")?;
            }
            menu.add(Item::SignOut, "Sign out of Tailscale")?;
        }
        menu.note = note;
        self.show(panel, host, View::Device(menu))
    }

    pub(super) fn forget_prompt(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
    ) -> Result<bool> {
        let overlay = self.overlay.as_mut().ok_or("missing setup")?;
        let View::Setup(form) =
            core::mem::replace(&mut overlay.view, View::Warning("Setup closed"))
        else {
            return Ok(false);
        };
        let mut menu = Panel::new(Page::Forget(form))?;
        menu.add(Item::Confirm, "Forget")?;
        menu.focus = 1;
        self.show(panel, host, View::Device(menu))
    }

    pub(super) fn device_input(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        event: Event,
    ) -> Result<bool> {
        let Some(View::Device(menu)) = self.overlay.as_mut().map(|o| &mut o.view) else {
            return Ok(false);
        };
        if menu.scanning() {
            if menu.cancel_scan(event) {
                host.reviewer().ok_or("missing Wi-Fi scanner")?.cancel();
                menu.wifi_controls(true)?;
                return self.redraw(panel);
            }
            return Ok(false);
        }
        let old = menu.focus;
        let Some(item) = menu.input(event) else {
            return if old != menu.focus {
                self.redraw(panel)
            } else {
                Ok(false)
            };
        };
        match item {
            Item::Light => self.light_panel(panel, host),
            Item::Library => {
                let mut choices = Panel::new(Page::Library)?;
                let current = self.app.session.library_layout();
                for layout in ["Cover list", "Cover grid", "Compact list"] {
                    choices.choice(Item::Layout(layout), layout, current == layout)?;
                }
                self.show(panel, host, View::Device(choices))
            }
            Item::Layout(layout) => {
                if self
                    .app
                    .session
                    .set_library_layout(layout, &mut self.app.frame)
                    .is_err()
                {
                    menu.note = Some("Cannot save. Check SD card.");
                    return self.redraw(panel);
                }
                self.preferences(panel, host, None)
            }
            Item::Dictionary => {
                let mut choices = Panel::new(Page::Dictionary)?;
                choices.choice(Item::Lookup(true), "Hold to select text", self.lookup)?;
                choices.choice(Item::Lookup(false), "Disable long press", !self.lookup)?;
                self.show(panel, host, View::Device(choices))
            }
            Item::Lookup(value) => {
                if value != self.lookup && save_lookup(self.root, value).is_err() {
                    menu.note = Some("Cannot save. Check SD card.");
                    return self.redraw(panel);
                }
                self.lookup = value;
                self.preferences(panel, host, None)
            }
            Item::Device => self.device_menu(panel, host),
            Item::Diagnostics => self.diagnostics_menu(panel, host, None),
            Item::Recording => {
                let enabled = !self.diagnostics_enabled();
                let note = self
                    .diagnostics
                    .set_enabled(self.root, enabled)
                    .err()
                    .map(|_| "Could not save. Check card.");
                self.diagnostics_menu(panel, host, note)
            }
            Item::ExportDiagnostics => self.export_diagnostics(panel, host),
            Item::ClearHistory => {
                // Neither a repeated tap nor pressing Select twice confirms deletion.
                let mut confirm = Panel::new(Page::ClearHistory)?;
                confirm.add(Item::Back, "Cancel")?;
                confirm.add(Item::ConfirmClear, "Clear history")?;
                self.show(panel, host, View::Device(confirm))
            }
            Item::ConfirmClear => {
                let note = if self.diagnostics.clear(self.root).is_ok() {
                    "History cleared"
                } else {
                    "Could not clear history. Check card."
                };
                self.diagnostics_menu(panel, host, Some(note))
            }
            Item::Drive => {
                // Reuse the normal exit checkpoint, including any pending
                // book saves. A failed checkpoint keeps the reader in control.
                self.drive_requested = host.supports_usb_drive() && self.sleep(panel, host)?;
                Ok(false)
            }
            Item::Start => self.install_font(panel, host),
            Item::Install
            | Item::SleepScreen
            | Item::Timer
            | Item::Refresh
            | Item::Keys
            | Item::Storage
            | Item::Fonts => self.hardware_menu(panel, host, item),
            Item::Font(index) => self.preview_font(panel, index),
            Item::Choose(value) => {
                if value.save(self.root).is_err() {
                    menu.note = Some("Cannot save. Check SD card.");
                    return self.redraw(panel);
                }
                self.options = value;
                self.device_menu(panel, host)
            }
            Item::Zones => self.show(panel, host, View::Device(zones::menu(self.zones)?)),
            Item::Zone(choice) => {
                if choice == self.zones && menu.note.is_none() && menu.focused() == item {
                    return Ok(false);
                }
                let updated = zones::menu(choice)?;
                if choice != self.zones && zones::save(self.root, choice).is_err() {
                    menu.note = Some("Cannot save. Check SD card.");
                    return self.redraw(panel);
                }
                self.zones = choice;
                self.show(panel, host, View::Device(updated))
            }
            Item::Reading => self.appearance(panel, host, false),
            Item::Networks => self.networks(panel, host, None),
            Item::Private => self.private(panel, host, None),
            Item::Account(catalog) => self.account(panel, host, catalog, false, event),
            Item::Toggle => {
                let device = id(host)?;
                let result = enabled(self.root, device).and_then(|on| toggle(self.root, !on));
                self.private(
                    panel,
                    host,
                    result.err().map(|_| "Cannot save. Check SD card."),
                )
            }
            Item::SignIn => {
                if !enabled(self.root, id(host)?)? {
                    return self.private(panel, host, None);
                }
                // No server name or service credential accompanies enrollment.
                let mut form = Box::new(connect::Form::tailnet());
                form.configure(connect::Mode::Enroll, true);
                self.overlay.as_mut().ok_or("missing settings")?.view = View::Setup(form);
                self.run_service(panel, host, event)
            }
            Item::SignOut => {
                let mut confirm = Panel::new(Page::SignOut)?;
                confirm.add(Item::Confirm, "Confirm sign out")?;
                confirm.focus = 1;
                self.show(panel, host, View::Device(confirm))
            }
            Item::Scan => {
                menu.begin_scan()?;
                self.redraw(panel)?;
                if host.reviewer().is_some_and(|w| w.start_scan().is_ok()) {
                    return Ok(false);
                }
                self.finish_scan(panel, None)
            }
            Item::NearbyPage(next) => {
                menu.page_nearby(next)?;
                self.redraw(panel)
            }
            Item::Add | Item::Network(_) | Item::Nearby(_) => {
                let mut form = connect::Form::default();
                form.configure(connect::Mode::Network, false);
                if let Item::Nearby(i) = item {
                    let Some(name) = menu.nearby_name(i) else {
                        return Ok(false);
                    };
                    form.join_network(name)?;
                }
                if let Item::Network(i) = item {
                    let name = &menu.rows[i].1;
                    let saved = wifi::load(self.root, id(host)?)?;
                    if let Some(password) = saved.password(name) {
                        form.saved_network(name, password)?;
                    }
                }
                self.show(panel, host, View::Setup(Box::new(form)))
            }
            Item::Confirm => {
                let device = id(host)?;
                if let Page::Forget(form) = &menu.page {
                    if form.mode == connect::Mode::Network {
                        let ok = wifi::forget(self.root, device, form.fields().0).is_ok();
                        return self.networks(
                            panel,
                            host,
                            Some(if ok {
                                "Network forgotten."
                            } else {
                                "Could not forget network."
                            }),
                        );
                    }
                    let ok = wifi::materialize(self.root, device)
                        .and_then(|_| profile::forget_account(self.root, form.catalog))
                        .is_ok();
                    return self.preferences(
                        panel,
                        host,
                        Some(if ok {
                            "Account forgotten."
                        } else {
                            "Could not forget account."
                        }),
                    );
                }
                let ok = host.reviewer().is_some_and(|w| w.forget_tailnet());
                self.private(
                    panel,
                    host,
                    Some(if ok {
                        "Signed out."
                    } else {
                        "Could not sign out."
                    }),
                )
            }
            Item::Back => match core::mem::replace(&mut menu.page, Page::Main) {
                Page::Main => self.home(panel, host),
                Page::Usb
                | Page::SleepScreen
                | Page::Timer
                | Page::Refresh
                | Page::Keys
                | Page::Fonts
                | Page::Storage(_) => self.device_menu(panel, host),
                Page::Zones | Page::Diagnostics { .. } => self.device_menu(panel, host),
                Page::ClearHistory => self.diagnostics_menu(panel, host, None),
                Page::SignOut => self.private(panel, host, None),
                Page::Forget(form) => self.show(panel, host, View::Setup(form)),
                Page::Wifi(_) if self.resume_service.take().is_some() => self.close(panel, host),
                _ => self.preferences(panel, host, None),
            },
        }
    }
    pub(super) fn account(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        catalog: bool,
        run: bool,
        event: Event,
    ) -> Result<bool> {
        let worker = host.reviewer().ok_or("connection unavailable")?;
        let Some(device) = worker.profile_device() else {
            return self.open_setup(panel, host, catalog);
        };
        let private = worker.tailnet();
        let mut form = Box::new(if private {
            connect::Form::tailnet()
        } else {
            connect::Form::default()
        });
        form.catalog = catalog;
        profile::restore(self.root, &mut form, Some(device));
        let on = private && enabled(self.root, device).unwrap_or(false);
        form.configure(
            if run {
                connect::Mode::Run
            } else {
                connect::Mode::Account
            },
            on,
        );
        form.set_network("", "")?;
        if run
            && form.saved
            && let Some(reason) = form.route_error()
        {
            return self.show(panel, host, View::Warning(reason));
        }
        if run && form.ready() {
            self.stage(panel, host, View::Setup(form))?;
            return self.run_service(panel, host, event);
        }
        self.show(panel, host, View::Setup(form))
    }

    pub(super) fn save_setup(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        event: Event,
    ) -> Result<bool> {
        let device = id(host)?;
        let Some(View::Setup(form)) = self.overlay.as_mut().map(|o| &mut o.view) else {
            return Ok(false);
        };
        let mode = form.mode;
        if mode == connect::Mode::Network {
            let (name, password, ..) = form.fields();
            if let Err(err) = wifi::save(self.root, device, name, password) {
                form.message = Some(if err.kind() == io::ErrorKind::InvalidInput {
                    "Check network name and password."
                } else {
                    "Cannot save network. Check card."
                });
                return self.redraw(panel);
            }
            if let Some(mut resume) = self.resume_service.take() {
                // Honor an explicit choice even for a hidden network.
                resume.set_network(name, password)?;
                self.overlay.as_mut().ok_or("missing setup")?.view = View::Setup(resume);
                self.pending_network = None;
                return self.start_request(panel, host, event, super::Check::Progress);
            }
            return self.networks(panel, host, Some("Network saved."));
        }
        if form.remember() {
            form.set_network("", "")?;
            if profile::save_form(self.root, form, Some(device)).is_err() {
                form.message = Some("Could not save account. Check card.");
                return self.redraw(panel);
            }
            form.saved = true;
        }
        if mode == connect::Mode::Account {
            return self.preferences(panel, host, Some("Account saved."));
        }
        self.run_service(panel, host, event)
    }

    pub(super) fn run_service(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        event: Event,
    ) -> Result<bool> {
        let device = id(host)?;
        let Ok(saved) = wifi::load(self.root, device) else {
            return self.show(panel, host, View::Warning("Cannot read saved Wi-Fi"));
        };
        if saved.names().count() > 1 && host.reviewer().is_some_and(|w| w.discovery()) {
            let overlay = self.overlay.as_mut().ok_or("missing service")?;
            let View::Setup(form) =
                core::mem::replace(&mut overlay.view, View::Warning("Setup closed"))
            else {
                return Ok(false);
            };
            self.show(panel, host, View::Finding(form))?;
            if host.reviewer().is_some_and(|w| w.start_scan().is_ok()) {
                return Ok(false);
            }
            return self.find_network(panel, host, None);
        }
        self.with_network(panel, host, event, &saved, saved.names().next())
    }
    pub(super) fn find_network(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        visible: Option<connect::Networks>,
    ) -> Result<bool> {
        let overlay = self.overlay.as_mut().ok_or("missing scan")?;
        let View::Finding(form) =
            core::mem::replace(&mut overlay.view, View::Warning("Scan stopped"))
        else {
            return Ok(false);
        };
        overlay.view = View::Setup(form);
        let Ok(saved) = wifi::load(self.root, id(host)?) else {
            return self.show(panel, host, View::Warning("Cannot read saved Wi-Fi"));
        };
        let selected = visible.as_ref().and_then(|nets| saved.choose(nets));
        self.with_network(panel, host, Event::Poll, &saved, selected)
    }
    fn with_network(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        event: Event,
        saved: &wifi::Saved,
        selected: Option<&str>,
    ) -> Result<bool> {
        let overlay = self.overlay.as_mut().ok_or("missing service")?;
        let Some(name) = selected else {
            if let View::Setup(form) =
                core::mem::replace(&mut overlay.view, View::Warning("Setup closed"))
            {
                self.resume_service = Some(form);
            }
            return self.networks(panel, host, Some("Choose or add a Wi-Fi network."));
        };
        let View::Setup(form) = &mut overlay.view else {
            return Ok(false);
        };
        self.pending_network = None;
        if saved.names().next() != Some(name) && !form.catalog {
            let mut pending = String::new();
            pending.try_reserve_exact(name.len())?;
            pending.push_str(name);
            self.pending_network = Some(pending);
        }
        form.set_network(name, saved.password(name).ok_or("missing saved network")?)?;
        self.start_request(panel, host, event, super::Check::Progress)
    }
}

fn zones_label(value: TapZones) -> &'static str {
    match value {
        TapZones::Normal => "Normal",
        TapZones::Reversed => "Reversed",
        TapZones::BothForward => "Both forward",
    }
}

const LOOKUP: &str = "x4lookup.txt";
fn decode_lookup(value: &str) -> Option<bool> {
    match value {
        "v1 on\n" => Some(true),
        "v1 off\n" => Some(false),
        _ => None,
    }
}

pub(super) fn load_lookup(root: &Path) -> bool {
    crate::x4::preference_path(root, LOOKUP, false)
        .and_then(|p| fat::load(&p, decode_lookup))
        .ok()
        .flatten()
        .unwrap_or(true)
}

fn save_lookup(root: &Path, enabled: bool) -> io::Result<()> {
    fat::save(
        &crate::x4::preference_path(root, LOOKUP, true)?,
        if enabled { "v1 on\n" } else { "v1 off\n" },
        decode_lookup,
    )
}
