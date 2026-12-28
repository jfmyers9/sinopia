//! Touch the production settings screens on a disposable card. The boundary
//! ends at the reviewer, with no Wi-Fi, account, or tailnet access.
#![cfg(feature = "catalog")]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use sinopia_core::{Display, Frame, ReadingPosition, touch::Gesture};
use sinopia_esp32::{
    waveshare::Button,
    x4::{
        Event,
        connect::{Form, Networks},
        daily::{Check, Host, Input, Outcome, Reader, Reviewer, Transfer, catalog::Reply},
        input::Contact,
    },
};
use std::{
    fs, io,
    path::Path,
    time::{Duration, Instant},
};

const HOME: Input = Input::Home;
const SELECT: Input = Input::Reader(Event::Button(Button::Middle));
const BACK: Input = Input::Reader(Event::Button(Button::HoldMiddle));
const POLL: Input = Input::Reader(Event::Poll);
const SETTINGS: Input = tap(352, 660);
const WIFI: Input = tap(240, 506);
const ADD_NETWORK: Input = tap(240, 736);
const TAILSCALE: Input = tap(240, 578);
const OPDS: Input = tap(240, 722);
const KOSYNC: Input = tap(240, 650);
const SAVE: Input = tap(360, 708);
const TAIL_ON: Input = tap(355, 143);
const TAIL_OFF: Input = tap(125, 143);
const SIGN_OUT: Input = tap(240, 714);
const BROWSE: Input = tap(240, 766);
const SYNC: Input = tap(240, 595);

const fn tap(x: u16, y: u16) -> Input {
    Input::Reader(Event::Touch(Gesture::Tap(x, y)))
}

const fn row(i: u16) -> Input {
    tap(240, 143 + 87 * i)
}

struct Panel;
impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, _: &Frame) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Default)]
struct Station {
    clock: Option<Instant>,
    review: bool,
    visible: Option<&'static [&'static str]>,
    scans: usize,
    scanning: bool,
    catalog: Option<Box<Form>>,
    progress: Option<Box<Form>>,
    account: Option<Box<Form>>,
    requests: usize,
    signouts: usize,
    signins: usize,
    sync_outcome: Option<Outcome>,
}

impl Host for Station {
    fn now(&self) -> Instant {
        self.clock.unwrap_or_else(Instant::now)
    }
    fn has_catalog(&self) -> bool {
        true
    }
    fn reviewer(&mut self) -> Option<&mut dyn Reviewer> {
        Some(self)
    }
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}

impl Reviewer for Station {
    fn upload(&self) -> Option<Transfer> {
        self.review.then_some(Transfer::SetNow)
    }
    fn profile_device(&self) -> Option<[u8; 6]> {
        Some([2, 4, 6, 8, 10, 12])
    }
    fn tailnet(&self) -> bool {
        true
    }
    fn persistent_tailnet(&self) -> bool {
        true
    }
    fn forget_tailnet(&mut self) -> bool {
        self.signouts += 1;
        true
    }
    fn discovery(&self) -> bool {
        self.visible.is_some()
    }
    fn start_scan(&mut self) -> Result<(), Outcome> {
        assert!(!self.scanning && self.catalog.is_none() && self.progress.is_none());
        self.scans += 1;
        self.scanning = true;
        Ok(())
    }
    fn poll_scan(&mut self) -> Option<Result<Networks, Outcome>> {
        assert!(std::mem::take(&mut self.scanning));
        let mut visible = Networks::default();
        for name in self.visible.unwrap() {
            visible.add(name.as_bytes()).unwrap();
        }
        Some(Ok(visible))
    }
    fn start_catalog(
        &mut self,
        form: Box<Form>,
        path: String,
        epub: bool,
        _: &Path,
    ) -> Result<(), Outcome> {
        assert_eq!(path, "/api/v1/opds");
        assert!(!epub && !self.scanning && self.progress.is_none());
        assert!(self.catalog.replace(form).is_none());
        self.requests += 1;
        Ok(())
    }
    fn poll_catalog(&mut self) -> Option<Reply> {
        Some(Reply::Feed(self.catalog.take().unwrap(), Vec::new()))
    }
    fn begin(
        &mut self,
        check: Check,
        form: Box<Form>,
        path: &Path,
        _: ReadingPosition,
    ) -> Result<(), Outcome> {
        if check == Check::Tailscale {
            assert!(form.uses_tailnet());
            let (ssid, _, host, user, password) = form.fields();
            assert!(!ssid.is_empty() && host.is_empty() && user.is_empty() && password.is_empty());
            self.signins += 1;
            self.account = Some(form);
            self.sync_outcome = Some(Outcome::SignedIn);
            return Ok(());
        }
        if check == Check::Account {
            assert!(
                path.is_dir()
                    && !self.scanning
                    && self.catalog.is_none()
                    && self.progress.is_none()
            );
            assert!(self.account.replace(form).is_none());
            self.requests += 1;
            return Ok(());
        }
        assert!(check == Check::Progress && path.ends_with("Books/clock.epub"));
        assert!(!self.scanning && self.catalog.is_none());
        assert!(self.progress.replace(form).is_none());
        self.requests += 1;
        Ok(())
    }
    fn take_form(&mut self) -> Option<Box<Form>> {
        self.account.take()
    }
    fn poll(&mut self) -> Option<Outcome> {
        if self.account.is_some() {
            return Some(self.sync_outcome.take().unwrap_or(Outcome::AccountOk));
        }
        // A private lookup failure must never retry via the direct route.
        assert!(self.progress.take().is_some());
        let result = self.sync_outcome.take().unwrap_or(Outcome::Peer);
        self.review = result == Outcome::Behind;
        Some(result)
    }
    fn cancel(&mut self) {
        self.review = false;
        self.scanning = false;
        self.progress = None;
        self.account = None;
        self.catalog = None;
    }
}

struct Device<'a> {
    reader: Reader<'a>,
    station: Station,
}

impl<'a> Device<'a> {
    fn open(card: &'a card::Card) -> Self {
        let mut station = Station::default();
        let mut reader = Reader::open(&card.0, &mut station).unwrap();
        reader.start(&mut Panel).unwrap();
        Self { reader, station }
    }

    fn press(&mut self, inputs: impl IntoIterator<Item = Input>) {
        for input in inputs {
            assert!(
                !self
                    .reader
                    .step(&mut Panel, input, &mut self.station)
                    .unwrap()
            );
        }
    }

    fn fields(&mut self, fields: &[&str]) {
        for (i, text) in fields.iter().enumerate() {
            self.press([tap(190, 138 + 90 * i as u16)]);
            self.type_value(text);
        }
    }

    fn type_value(&mut self, text: &str) {
        for c in text.chars() {
            let key = "1234567890qwertyuiopasdfghjkl@zxcvbnm.-_".find(c).unwrap() as u16;
            self.press([tap(32 + 46 * (key % 10), 326 + 60 * (key / 10))]);
        }
        self.press([tap(384, 640)]);
    }

    fn save_networks(&mut self) {
        self.press([SETTINGS, WIFI, ADD_NETWORK]);
        self.fields(&["desk", "desk-pass"]);
        self.press([SAVE, ADD_NETWORK]);
        self.fields(&["travel", "trip-pass"]);
        self.press([SAVE, BACK]);
        assert_eq!((self.station.scans, self.station.requests), (0, 0));
    }
}

fn library() -> card::Card {
    let card = card::Card::new();
    fs::create_dir(card.0.join("Books")).unwrap();
    fs::write(card.0.join("Books/clock.epub"), card::EPUB).unwrap();
    card
}

#[test]
fn home_hold_checks_once_from_the_page_and_returns_only_on_a_match() {
    struct RejectFirst(bool);
    impl Display for RejectFirst {
        type Error = io::Error;
        fn present(&mut self, _: &Frame) -> io::Result<()> {
            if std::mem::take(&mut self.0) {
                return Err(io::Error::other("wait screen rejected"));
            }
            Ok(())
        }
    }
    let mut pad = Contact::default();
    assert_eq!(pad.report(&[0x90], 120), None);
    let hold = Input::from_touch(pad.report(&[0x80], 920).unwrap());
    assert_eq!(pad.report(&[0x80], 930), None);
    let card = library();
    let mut device = Device::open(&card);
    device.press([hold, SELECT, hold, SELECT]);
    assert!(device.reader.reading());
    device.press([hold]);
    assert!(!device.reader.reading() && !device.reader.loading());
    assert_eq!(device.station.requests, 0);
    device.press([BACK, HOME]);
    device.save_networks();
    device.press([TAILSCALE, TAIL_ON, BACK, KOSYNC]);
    device.fields(&["buoy", "sync", "sync-pass"]);
    device.press([SAVE, BACK, SELECT]);
    assert!(device.reader.reading());
    let page = device.reader.app().session().displayed();
    let turns = device.reader.app().session().tools().totals().turns;
    device.station.visible = Some(&["desk"]);
    assert!(
        device
            .reader
            .step(&mut RejectFirst(true), hold, &mut device.station)
            .is_err()
    );
    assert!(device.reader.reading());
    assert_eq!((device.station.scans, device.station.requests), (0, 0));
    let start = Instant::now();
    device.station.clock = Some(start);
    device.station.sync_outcome = Some(Outcome::Same);
    device.press([hold, hold, POLL]);
    let form = device.station.progress.as_ref().unwrap();
    assert!(form.uses_tailnet());
    assert!(form.fields() == ("desk", "desk-pass", "https://buoy", "sync", "sync-pass"));
    device.press([hold, POLL, hold]);
    assert!(device.reader.loading() && !device.reader.reading());
    device.station.clock = Some(start + Duration::from_millis(1500));
    device.press([POLL]);
    assert!(device.reader.reading());
    assert_eq!((device.station.scans, device.station.requests), (1, 1));

    device.station.sync_outcome = Some(Outcome::Behind);
    device.press([hold, POLL, POLL, hold]);
    device.station.clock = Some(start + Duration::from_secs(60));
    device.press([POLL]);
    assert!(device.station.review && !device.reader.reading());
    device.press([BACK]);
    assert!(!device.station.review && device.reader.reading());
    assert_eq!(device.station.requests, 2);
    assert_eq!(device.reader.app().session().displayed(), page);
    assert_eq!(device.reader.app().session().tools().totals().turns, turns);
}

#[test]
fn saved_services_share_preferred_visible_networks_but_keep_their_own_logins() {
    let card = library();
    let state = card.0.join("Sinopia");
    let mut device = Device::open(&card);
    device.save_networks();
    device.press([TAILSCALE, TAIL_ON, BACK, OPDS]);
    device.fields(&["books.test", "books", "read-pass"]);
    // Tailscale is the default here. A public host alone cannot switch it.
    device.press([SAVE]);
    assert!(!state.join("x4opds.txt").exists());
    // A service cannot override the device route. Save the direct
    // catalog with Tailscale off, then configure the private sync account.
    device.press([BACK, TAILSCALE, TAIL_OFF, BACK, OPDS]);
    device.fields(&["books.test", "books", "read-pass"]);
    device.press([SAVE, TAILSCALE, TAIL_ON, BACK, KOSYNC]);
    device.fields(&["buoy", "sync", "sync-pass"]);
    // A saved public catalog must stay idle while the private route is on.
    device.press([SAVE, BACK, BROWSE, POLL]);
    assert!(!device.reader.loading());
    assert_eq!((device.station.scans, device.station.requests), (0, 0));
    device.press([SELECT, SETTINGS, TAILSCALE, TAIL_OFF, BACK, BACK]);
    assert!(state.join("x4opds.txt").is_file() && state.join("x4sync.txt").is_file());
    assert_eq!((device.station.scans, device.station.requests), (0, 0));
    drop(device);

    let mut device = Device::open(&card);
    assert_eq!((device.station.scans, device.station.requests), (0, 0));
    device.station.visible = Some(&["other", "desk", "travel"]);
    device.press([BROWSE]);
    assert!(device.station.scanning && device.station.requests == 0);
    device.press([POLL]);
    let catalog = device.station.catalog.as_ref().unwrap();
    assert!(!catalog.uses_tailnet());
    assert!(
        catalog.fields()
            == (
                "travel",
                "trip-pass",
                "https://books.test",
                "books",
                "read-pass"
            )
    );
    device.press([
        POLL, BACK, SETTINGS, TAILSCALE, TAIL_ON, BACK, BACK, SELECT, SELECT,
    ]);
    assert!(device.reader.reading());
    let page = device.reader.app().session().displayed();

    device.station.visible = Some(&["other", "desk"]);
    device.press([SELECT, SYNC, POLL]);
    device.station.sync_outcome = Some(Outcome::Same);
    let sync = device.station.progress.as_ref().unwrap();
    assert!(sync.uses_tailnet());
    assert!(sync.fields() == ("desk", "desk-pass", "https://buoy", "sync", "sync-pass"));
    device.press([POLL, POLL, tap(240, 448)]);
    assert!(device.reader.reading());
    assert_eq!(device.reader.app().session().displayed(), page);
    assert_eq!((device.station.scans, device.station.requests), (2, 2));

    // Both are visible again. Prefer the last successful connection
    // across services even if the previous preference is listed first.
    device.station.visible = Some(&["travel", "desk"]);
    // Pause private sync without signing out. The global route now
    // permits the direct catalog with the visible network’s own password.
    device.press([
        HOME, SETTINGS, TAILSCALE, TAIL_OFF, BACK, BACK, SELECT, SELECT, SYNC,
    ]);
    assert!(!device.reader.loading());
    assert_eq!(
        (
            device.station.scans,
            device.station.requests,
            device.station.signouts
        ),
        (2, 2, 0)
    );
    device.press([SELECT, HOME, BROWSE, POLL]);
    let catalog = device.station.catalog.as_ref().unwrap();
    assert!(!catalog.uses_tailnet());
    assert!(
        catalog.fields()
            == (
                "desk",
                "desk-pass",
                "https://books.test",
                "books",
                "read-pass"
            )
    );
    device.press([
        POLL, BACK, SETTINGS, TAILSCALE, TAIL_ON, BACK, BACK, SELECT, SELECT, SYNC, POLL,
    ]);
    assert!(device.station.progress.as_ref().unwrap().uses_tailnet());
    assert_eq!((device.station.scans, device.station.requests), (4, 4));
    device.press([POLL, tap(240, 448)]);
    assert_eq!(device.reader.app().session().displayed(), page);
}

#[test]
fn private_name_cannot_enable_tailscale_and_off_survives_restart() {
    let card = card::Card::new();
    let state = card.0.join("Sinopia");
    let mut device = Device::open(&card);
    device.save_networks();
    device.press([OPDS]);
    device.fields(&["reader.team.ts.net", "remote", "opds-pass"]);
    device.press([SAVE]);
    assert!(!state.join("x4opds.txt").exists());
    assert!(!state.join("x4route.txt").exists());
    device.press([BACK, TAILSCALE, TAIL_ON, BACK, OPDS]);
    device.fields(&["reader.team.ts.net", "remote", "opds-pass"]);
    device.press([SAVE, TAILSCALE, TAIL_OFF, BACK, BACK]);
    assert!(state.join("x4opds.txt").exists());
    assert_eq!(device.station.requests, 0);
    drop(device);

    let mut device = Device::open(&card);
    device.station.visible = Some(&["travel"]);
    device.press([BROWSE, POLL]);
    assert!(!device.reader.loading());
    assert_eq!((device.station.scans, device.station.requests), (0, 0));
    device.press([
        SELECT, SETTINGS, TAILSCALE, TAIL_ON, BACK, BACK, BROWSE, POLL,
    ]);
    let form = device.station.catalog.as_ref().unwrap();
    assert!(form.uses_tailnet());
    assert!(
        form.fields()
            == (
                "travel",
                "trip-pass",
                "https://reader.team.ts.net",
                "remote",
                "opds-pass"
            )
    );
    device.press([POLL, BACK, SETTINGS, TAILSCALE, SIGN_OUT, SELECT]);
    assert_eq!(device.station.signouts, 0); // Default cancels.
    device.press([SIGN_OUT, row(0)]);
    assert_eq!(device.station.signouts, 1);
    assert!(state.join("x4opds.txt").exists());
    assert_eq!(device.station.requests, 1);
    drop(device);

    fs::write(state.join("x4route.bak"), "on\n").unwrap();
    fs::write(state.join("x4route.txt"), "damaged").unwrap();
    let mut device = Device::open(&card);
    device.station.visible = Some(&["travel"]);
    device.press([BROWSE, POLL]);
    assert_eq!((device.station.scans, device.station.requests), (0, 0));
}

#[test]
fn cancelled_or_unmatched_discovery_sends_nothing_and_preference_is_editable() {
    let card = card::Card::new();
    let mut device = Device::open(&card);
    device.save_networks();
    device.press([OPDS]);
    device.fields(&["books.test", "books", "read-pass"]);
    device.press([SAVE, BACK]);

    device.station.visible = Some(&["travel"]);
    device.press([BROWSE, BACK, POLL]);
    assert!(!device.station.scanning && !device.reader.loading());
    assert_eq!((device.station.scans, device.station.requests), (1, 0));
    device.station.visible = Some(&["unknown"]);
    device.press([BROWSE, POLL]);
    assert!(!device.reader.loading());
    assert_eq!((device.station.scans, device.station.requests), (2, 0));

    // Back out of the network prompt. Prefer the second existing network
    // without retyping its password or resuming the cancelled request.
    device.press([BACK, SETTINGS, WIFI, row(1), SAVE, BACK, BACK]);
    assert_eq!((device.station.scans, device.station.requests), (2, 0));
    drop(device);

    let mut device = Device::open(&card);
    device.station.visible = Some(&["travel", "desk"]);
    device.press([BROWSE, POLL]);
    assert_eq!((device.station.scans, device.station.requests), (1, 1));
    let form = device.station.catalog.as_ref().unwrap();
    assert!(!form.uses_tailnet());
    assert!(
        form.fields()
            == (
                "desk",
                "desk-pass",
                "https://books.test",
                "books",
                "read-pass"
            )
    );
    device.press([POLL, BACK]);
}

#[test]
fn public_catalog_reopens_without_reusing_the_saved_sync_login() {
    let card = card::Card::new();
    let mut device = Device::open(&card);
    device.save_networks();
    device.press([KOSYNC]);
    device.fields(&["books.test", "sync", "sync-pass"]);
    // OPDS may suggest the saved sync host, never the sync credentials.
    device.press([SAVE, OPDS, tap(112, 416), SAVE, BACK]);
    assert!(card.0.join("Sinopia/x4opds.txt").exists());
    assert!(card.0.join("Sinopia/x4sync.txt").exists());
    assert_eq!((device.station.scans, device.station.requests), (0, 0));
    drop(device);
    let mut device = Device::open(&card);
    device.station.visible = Some(&["travel"]);
    device.press([BROWSE, POLL]);
    let form = device.station.catalog.as_ref().unwrap();
    assert!(form.public_catalog() && !form.uses_tailnet());
    assert_eq!(
        form.fields(),
        ("travel", "trip-pass", "https://books.test", "", "")
    );
    device.press([POLL, BACK]);
    assert_eq!((device.station.scans, device.station.requests), (1, 1));
}

#[test]
fn test_connection_returns_to_the_unsaved_service_without_a_book() {
    let card = card::Card::new();
    let mut device = Device::open(&card);
    device.save_networks();
    for (i, service) in [KOSYNC, OPDS].into_iter().enumerate() {
        device.press([service]);
        device.fields(&["books.test", "user", "demo"]);
        for j in 1..=2 {
            device.press([tap(112, 704)]);
            assert!(device.reader.loading());
            assert_eq!(device.station.requests, i * 2 + j);
            assert_eq!(device.station.catalog.is_some(), i == 1);
            assert_eq!(device.station.account.is_some(), i == 0);
            device.press([POLL]);
            assert!(!device.reader.loading());
        }
        device.press([BACK]);
    }
    for file in ["x4opds.txt", "x4sync.txt", "last.id"] {
        assert!(!card.0.join("Sinopia").join(file).exists());
    }
}

#[test]
fn tailscale_sign_in_is_explicit_and_service_independent() {
    let card = card::Card::new();
    let mut device = Device::open(&card);
    device.save_networks();
    device.press([TAILSCALE, TAIL_ON]);
    assert_eq!(device.station.signins, 0);
    device.press([tap(230, 590), POLL, TAIL_OFF, tap(230, 590)]);
    assert_eq!(device.station.signins, 1);
    assert_eq!(device.station.requests, 0);
    assert_eq!(device.station.signouts, 0);
}

#[test]
fn explicit_scan_selects_only_new_names_and_saved_actions_do_not_rescan() {
    let card = card::Card::new();
    let mut device = Device::open(&card);
    device.station.visible = Some(&["desk", "travel", "cafe", "cafe"]);
    device.save_networks();
    device.press([OPDS]);
    device.fields(&["books.test", "books", "read-pass"]);
    device.press([SAVE, WIFI]);
    assert_eq!(device.station.scans, 0);
    let saved = card.0.join("Sinopia/x4wifi.txt");
    let before = fs::read(&saved).unwrap();
    let scan = tap(355, 300); // below both saved rows
    device.press([scan]);
    assert!(device.station.scanning && device.reader.loading());
    device.press([BACK, POLL]);
    assert!(!device.station.scanning && !device.reader.loading());
    assert_eq!(fs::read(&saved).unwrap(), before);
    device.press([scan, POLL, tap(240, 370)]);
    assert!(!device.reader.loading());
    device.type_value("cafe-pass");
    assert_eq!(fs::read(&saved).unwrap(), before);
    device.press([SAVE]);
    assert_ne!(fs::read(&saved).unwrap(), before);
    assert_eq!((device.station.scans, device.station.requests), (2, 0));
    // No typed SSID. The selected network wins over both saved matches.
    device.press([BACK, BACK, BROWSE, POLL]);
    let form = device.station.catalog.as_ref().unwrap();
    assert_eq!(
        form.fields(),
        (
            "cafe",
            "cafe-pass",
            "https://books.test",
            "books",
            "read-pass"
        )
    );
    device.press([POLL, BACK, SETTINGS, WIFI]);
    let added = fs::read(&saved).unwrap();
    let forget = tap(240, 580);
    device.press([row(0), forget, SELECT]); // Default is Back.
    assert_eq!(fs::read(&saved).unwrap(), added);
    device.press([forget, row(0)]);
    assert_eq!(fs::read(&saved).unwrap(), before);
    assert_eq!((device.station.scans, device.station.requests), (3, 1));
}
