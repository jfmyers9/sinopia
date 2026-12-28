//! Read-only KOReader Sync setup. The host handles opt-in profile storage,
//! discovery, time and network I/O. Saving passwords requires a separate, explicit choice.
use super::Event;
use crate::waveshare::Button;
use alloc::vec::Vec;
use sinopia_core::{Frame, Input, PixelFormat, touch::Gesture};
use std::io;

mod device;
pub(super) use device::Mode;
mod draw;
mod keyboard;
mod menu;
mod scan;
pub use draw::draw_login;
use keyboard::{Key, Keyboard};
use menu::Choice;
pub use scan::Networks;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    None,
    Redraw,
    Close,
    Scan,
    ForgetTailnet,
    ForgetAccount,
    /// Validate the service independently of a book, without saving.
    TestService,
    /// Test the network using only the first two fields. No sync or time change.
    Wifi,
    /// Request a read-only comparison with the selected provider.
    Check,
}

const LABELS: [&str; 5] = [
    "Wi-Fi network",
    "Wi-Fi password",
    "Sync server",
    "Sync username",
    "Sync password",
];
const LIMIT: [usize; 5] = [32, 63, 160, 256, 512];
const ORIGIN: usize = 2;
const PREFIX: &str = "https://";
const REMEMBER: usize = 5;
const SERVER_TYPE: usize = 6;
const CANCEL: usize = 7;
const WIFI: usize = 8;
const CHECK: usize = 9;
const CONNECTION: usize = 10;
const KEEP: Rect = Rect(30, 440, 420, 74);
const FORGET: Rect = Rect(30, 542, 420, 74);
const MEMORY_ERROR: &str = "Low memory. Cancel and try again.";

fn secret(index: usize) -> bool {
    matches!(index, 1 | 4)
}

// No Debug or Clone for entered values. Allocate each buffer once, and
// overwrite discarded bytes, including on a cancelled or superseded draft.
#[derive(Default)]
struct Value(Vec<u8>);

impl Value {
    fn text(&self) -> &str {
        core::str::from_utf8(&self.0).expect("printable ASCII keyboard")
    }

    fn truncate(&mut self, len: usize) {
        self.0[len..].fill(0);
        self.0.truncate(len);
    }
}

impl Drop for Value {
    fn drop(&mut self) {
        self.truncate(0);
    }
}

/// One local editing session. The committed ASCII fields total at most
/// 1,023 bytes plus one draft of at most 512 bytes. Each event handles at
/// most one key or validates one bounded form. Back cancels a draft first.
#[derive(Default)]
pub struct Form {
    pub(super) mode: Mode,
    summary: bool,
    public_catalog: bool,
    pub(super) catalog: bool,
    #[cfg(feature = "catalog")]
    pub(super) send_time: bool,
    values: [Value; 5],
    standard: bool,
    pub(super) remember: bool,
    pub(super) saved: bool,
    pub(super) can_save_passwords: bool,
    pub(super) save_passwords: bool,
    recalled: [bool; 5],
    supports_tailnet: bool,
    route: Route,
    menu: Option<Choice>,
    pub(super) persistent_tailnet: bool,
    signing_out: Option<bool>,
    discovery: bool,
    picker: Option<scan::Picker>,
    focus: usize,
    edit: Option<Editor>,
    pub(super) message: Option<&'static str>,
}

struct Editor {
    draft: Value,
    keyboard: Keyboard,
    overflow: bool,
    revealed: bool,
}

#[derive(Clone, Copy)]
struct Rect(usize, usize, usize, usize);

impl Rect {
    fn hit(self, x: u16, y: u16) -> bool {
        let Self(left, top, w, h) = self;
        (left..left + w).contains(&usize::from(x)) && (top..top + h).contains(&usize::from(y))
    }
}

fn target(index: usize) -> Rect {
    match index {
        REMEMBER => Rect(20, 554, 190, 72),
        SERVER_TYPE => Rect(220, 554, 240, 72),
        CANCEL => Rect(20, 672, 104, 64),
        WIFI => Rect(132, 672, 132, 64),
        CHECK => Rect(272, 672, 188, 64),
        CONNECTION => Rect(288, 6, 172, 56),
        _ => Rect(20, 98 + index * 90, 440, 80),
    }
}

impl Form {
    /// Allow Tailscale in addition to ordinary HTTPS over Wi-Fi.
    pub fn tailnet() -> Self {
        Self {
            supports_tailnet: true,
            ..Self::default()
        }
    }

    /// Route chosen for this server. Never infer a fallback from an I/O error.
    pub fn uses_tailnet(&self) -> bool {
        self.supports_tailnet && self.route == Route::Tailscale
    }

    pub(super) fn label(&self, index: usize) -> &'static str {
        match (self.catalog, index) {
            (true, 2) => "Catalog server",
            (true, 3) => "OPDS username",
            (true, 4) => "OPDS password",
            _ => LABELS[index],
        }
    }

    pub(super) fn catalog_defaults(&mut self, ssid: &str, wifi: &str, origin: &str) {
        // Never transfer a sync username, sync password or consent to store them.
        let server =
            Route::for_origin(origin).filter(|r| self.supports_tailnet || *r == Route::Direct);
        for (i, text) in [(0, ssid), (1, wifi), (2, origin)] {
            if i == ORIGIN && server.is_none() {
                continue;
            }
            if self.values[i].0.try_reserve_exact(text.len()).is_ok() {
                self.values[i].0.extend_from_slice(text.as_bytes());
            }
        }
        self.recalled[1] = !self.values[1].0.is_empty();
        self.route = Route::for_origin(self.values[ORIGIN].text()).unwrap_or_default();
        self.focus = self.values.iter().position(|v| v.0.is_empty()).unwrap_or(0);
    }

    /// Public catalog access is explicit. Never infer it from missing credentials.
    pub fn public_catalog(&self) -> bool {
        self.catalog && self.public_catalog
    }

    /// Only an explicitly submitted time menu can authorize this endpoint.
    #[cfg(feature = "catalog")]
    pub fn reading_time_upload(&self) -> bool {
        self.send_time && self.bookorbit() && !self.catalog && self.mode == Mode::Run
    }

    pub fn bookorbit(&self) -> bool {
        !self.standard
    }

    pub fn remember(&self) -> bool {
        self.remember
    }

    /// Restore all three public fields together. Failed validation or
    /// allocation leaves the existing form untouched. Never reuse passwords.
    pub fn restore(&mut self, ssid: &str, origin: &str, user: &str, bookorbit: bool) -> bool {
        self.restore_fields(ssid, origin, user, bookorbit, false)
    }

    fn restore_fields(
        &mut self,
        ssid: &str,
        origin: &str,
        user: &str,
        bookorbit: bool,
        separate: bool,
    ) -> bool {
        let mut next = Self {
            supports_tailnet: self.supports_tailnet,
            catalog: self.catalog,
            persistent_tailnet: self.persistent_tailnet,
            discovery: self.discovery,
            can_save_passwords: self.can_save_passwords,
            standard: !bookorbit,
            remember: true,
            saved: true,
            focus: 1,
            ..Self::default()
        };
        for (i, text) in [(0, ssid), (ORIGIN, origin), (3, user)] {
            if separate && (i == 0 || (i == 3 && self.catalog && user.is_empty())) {
                continue;
            }
            if text.len() > LIMIT[i]
                || !text.bytes().all(|b| (32..=126).contains(&b))
                || invalid(i, text, self.supports_tailnet).is_some()
            {
                return false;
            }
            let bytes = &mut next.values[i].0;
            if bytes.try_reserve_exact(text.len()).is_err() {
                return false;
            }
            bytes.extend_from_slice(text.as_bytes());
        }
        next.route = Route::for_origin(origin).expect("validated server");
        *self = next;
        true
    }

    /// Only a complete, validated profile can supply previously saved passwords.
    pub(super) fn recall(&mut self, fields: [&str; 5], bookorbit: bool) -> bool {
        let [ssid, wifi, server, user, sync] = fields;
        let mut next = Self {
            supports_tailnet: self.supports_tailnet,
            catalog: self.catalog,
            persistent_tailnet: self.persistent_tailnet,
            discovery: self.discovery,
            can_save_passwords: self.can_save_passwords,
            ..Self::default()
        };
        let separate = ssid.is_empty() && wifi.is_empty();
        if !self.can_save_passwords || !next.restore_fields(ssid, server, user, bookorbit, separate)
        {
            return false;
        }
        next.public_catalog = self.catalog && separate && user.is_empty() && sync.is_empty();
        if user.is_empty() && !next.public_catalog {
            return false;
        }
        for (i, text) in [(1, wifi), (4, sync)] {
            if separate && (i == 1 || text.is_empty()) {
                continue;
            }
            if text.len() > LIMIT[i]
                || !text.bytes().all(|b| (32..=126).contains(&b))
                || invalid(i, text, self.supports_tailnet).is_some()
                || next.values[i].0.try_reserve_exact(text.len()).is_err()
            {
                return false;
            }
            next.values[i].0.extend_from_slice(text.as_bytes());
            next.recalled[i] = true;
        }
        next.save_passwords = !sync.is_empty();
        next.focus = CHECK;
        next.menu = Some(Choice::Check);
        *self = next;
        true
    }

    /// Committed SSID, Wi-Fi password, bare HTTPS origin, sync username
    /// and sync password. Drop the form after the one-shot check.
    pub fn fields(&self) -> (&str, &str, &str, &str, &str) {
        let [ssid, wifi, origin, username, password] = &self.values;
        (
            ssid.text(),
            wifi.text(),
            origin.text(),
            username.text(),
            password.text(),
        )
    }

    /// Query before input. Preview only the keyboard cursor, never credentials.
    /// Sensitive transitions and edits to visible passwords need a full refresh.
    pub fn fast_key(&self, event: Event) -> bool {
        self.edit.as_ref().is_some_and(|e| !e.revealed) && self.can_buffer(event)
    }

    pub(super) fn can_buffer(&self, event: Event) -> bool {
        let Some(edit) = &self.edit else { return false };
        if matches!(event, Event::Button(Button::HoldMiddle)) {
            return false;
        }
        let mut keyboard = edit.keyboard;
        matches!(
            keyboard.input(event, secret(self.focus)),
            Key::Add(_) | Key::Delete | Key::Clear | Key::Redraw
        )
    }

    pub fn draw(&self, frame: &mut Frame) -> io::Result<()> {
        if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        draw::paint(self, frame)
    }

    pub fn input(&mut self, event: Event) -> Action {
        if event == Event::Sleep {
            return self.close();
        }
        if let Some(confirm) = self.signing_out {
            let forget = match event {
                Event::Button(Button::HoldMiddle) => false,
                Event::Button(Button::Middle) => confirm,
                Event::Touch(Gesture::Tap(x, y)) if KEEP.hit(x, y) => false,
                Event::Touch(Gesture::Tap(x, y)) if FORGET.hit(x, y) => true,
                Event::Button(Button::Page(key)) => {
                    self.signing_out = Some(key == Input::Next);
                    return Action::Redraw;
                }
                _ => return Action::None,
            };
            self.signing_out = None;
            return if forget {
                Action::ForgetTailnet
            } else {
                Action::Redraw
            };
        }
        if let Some(choice) = self.menu {
            return self.menu_input(choice, event);
        }
        let last = if self.supports_tailnet {
            CONNECTION
        } else {
            CHECK
        };
        if self.picker.is_some() {
            return self.choose(event);
        }
        if let Some(editor) = &mut self.edit {
            let key = editor.keyboard.input(event, secret(self.focus));
            return self.edit_key(key);
        }
        if self.mode != Mode::Session {
            return self.device_input(event);
        }
        match event {
            Event::Button(Button::HoldMiddle) => self.close(),
            Event::Button(Button::Middle) => self.activate(self.focus),
            Event::Button(Button::Page(key)) => {
                let mut next = match key {
                    Input::Next => (self.focus + 1).min(last),
                    Input::Previous => self.focus.saturating_sub(1),
                };
                if self.catalog && next == SERVER_TYPE {
                    next = if key == Input::Next { CANCEL } else { REMEMBER };
                }
                if next == self.focus {
                    return Action::None;
                }
                self.focus = next;
                self.message = None;
                Action::Redraw
            }
            Event::Touch(Gesture::Tap(x, y)) => (0..=last)
                .find(|&i| target(i).hit(x, y))
                .map_or(Action::None, |i| self.activate(i)),
            _ => Action::None,
        }
    }

    fn close(&mut self) -> Action {
        *self = Self {
            supports_tailnet: self.supports_tailnet,
            catalog: self.catalog,
            persistent_tailnet: self.persistent_tailnet,
            discovery: self.discovery,
            ..Self::default()
        };
        Action::Close
    }

    fn activate(&mut self, index: usize) -> Action {
        self.message = None;
        match index {
            SERVER_TYPE if self.catalog => Action::None,
            REMEMBER | SERVER_TYPE => {
                self.focus = index;
                if index == REMEMBER {
                    // Legacy profiles only opted in to names. Saving passwords
                    // always needs a fresh selection on this reader.
                    if self.can_save_passwords {
                        self.save_passwords = !self.save_passwords;
                        self.remember = self.save_passwords || self.mode == Mode::Account;
                    } else {
                        self.remember = !self.remember;
                    }
                } else {
                    self.standard = !self.standard;
                    if !self.values[4].0.is_empty() {
                        self.clear_sync_password();
                        self.message = Some("Server type changed. Enter password.");
                    }
                }
                Action::Redraw
            }
            CONNECTION if self.supports_tailnet => {
                self.focus = CONNECTION;
                self.menu = Some(Choice::Via(self.route));
                Action::Redraw
            }
            CANCEL => self.close(),
            WIFI | CHECK => {
                let required = if index == WIFI { 2 } else { self.values.len() };
                for (i, value) in self.values[..required].iter().enumerate() {
                    if let Some(error) = invalid(i, value.text(), self.supports_tailnet) {
                        self.focus = i;
                        self.message = Some(if self.catalog && i == 4 {
                            "Enter the OPDS password."
                        } else {
                            error
                        });
                        return Action::Redraw;
                    }
                }
                if index == WIFI {
                    Action::Wifi
                } else {
                    Action::Check
                }
            }
            0 if self.discovery => self.scan(),
            _ => self.open_editor(index),
        }
    }

    fn clear_sync_password(&mut self) {
        self.values[4].truncate(0);
        self.recalled[4] = false;
    }

    fn open_editor(&mut self, index: usize) -> Action {
        self.focus = index;
        let mut draft = Value::default();
        if draft.0.try_reserve_exact(LIMIT[index]).is_err() {
            self.message = Some(MEMORY_ERROR);
            return Action::Redraw;
        }
        // A saved password can be replaced, never revealed in an editor.
        if !self.recalled[index] {
            draft.0.extend_from_slice(&self.values[index].0);
        }
        if index == ORIGIN && draft.0.is_empty() {
            draft.0.extend_from_slice(PREFIX.as_bytes());
        }
        self.edit = Some(Editor {
            draft,
            keyboard: Keyboard::default(),
            overflow: false,
            revealed: false,
        });
        Action::Redraw
    }

    fn edit_key(&mut self, key: Key) -> Action {
        let count = self.values.len();
        let editor = self.edit.as_mut().expect("active field");
        let value = &mut editor.draft;
        let min = if self.focus == ORIGIN {
            PREFIX.len()
        } else {
            0
        };
        match key {
            Key::None => return Action::None,
            Key::Redraw => return Action::Redraw,
            Key::Reveal => {
                editor.revealed = !editor.revealed;
                return Action::Redraw;
            }
            Key::Cancel => self.edit = None,
            Key::Done if editor.overflow => return Action::Redraw,
            Key::Done => {
                if let Some(message) = invalid(self.focus, value.text(), self.supports_tailnet) {
                    self.message = Some(if self.catalog && self.focus == 4 {
                        "Enter the OPDS password."
                    } else {
                        message
                    });
                    return Action::Redraw;
                }
                let committed = core::mem::take(value);
                self.edit = None;
                if self.focus == 0 {
                    self.commit_wifi_name(committed);
                } else {
                    // A correction must not forward an existing password to
                    // a different server or account.
                    let old = &self.values[self.focus].0;
                    if matches!(self.focus, ORIGIN | 3) && !old.is_empty() && *old != committed.0 {
                        self.clear_sync_password();
                    }
                    if self.focus == ORIGIN && self.mode == Mode::Session {
                        self.route = Route::for_origin(committed.text()).expect("validated server");
                    }
                    self.recalled[self.focus] = false;
                    self.values[self.focus] = committed;
                }
                if (self.mode == Mode::Network && self.focus == 1)
                    || (self.mode != Mode::Session && (self.focus == 4 || self.public_catalog()))
                {
                    self.focus = CHECK;
                } else if self.focus + 1 < count {
                    self.focus += 1;
                }
            }
            Key::Delete | Key::Clear => {
                editor.overflow = false;
                let len = if key == Key::Clear {
                    min
                } else {
                    value.0.len().saturating_sub(1).max(min)
                };
                value.truncate(len);
            }
            Key::Add(c) => {
                if value.0.len() >= LIMIT[self.focus] {
                    editor.overflow = true;
                    self.message = Some("Field full. Delete or clear to continue.");
                    return Action::Redraw;
                }
                value.0.push(c);
            }
        }
        self.message = None;
        Action::Redraw
    }
}

// A short name is only an input to the private resolver. Never allow
// it as an ordinary transport destination or relax parse_origin.
pub fn parse_tailnet(value: &str) -> Option<(&str, &str, u16)> {
    let endpoint = parse_endpoint(value, true)?;
    (Route::for_host(endpoint.1)? == Route::Tailscale).then_some(endpoint)
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum Route {
    #[default]
    Direct,
    Tailscale,
}

impl Route {
    // Both versions of the saved profile encode the route in the host.
    // Reserve the entire ts.net namespace, including invalid MagicDNS
    // names. A failed private lookup must never fall back to public DNS.
    pub(super) fn for_origin(value: &str) -> Option<Self> {
        let (_, host, _) = parse_endpoint(value, true)?;
        Self::for_host(host)
    }

    fn for_host(host: &str) -> Option<Self> {
        let punycode = |s: &str| s.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("xn--"));
        if !host.contains('.') {
            let numeric = host.bytes().all(|b| b.is_ascii_digit())
                || host
                    .strip_prefix("0x")
                    .or_else(|| host.strip_prefix("0X"))
                    .is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_hexdigit()));
            return (!numeric && !punycode(host)).then_some(Self::Tailscale);
        }
        let mut labels = host.rsplit('.');
        if labels.next()?.eq_ignore_ascii_case("net") && labels.next()?.eq_ignore_ascii_case("ts") {
            return (labels.clone().count() == 2 && !labels.any(punycode))
                .then_some(Self::Tailscale);
        }
        Some(Self::Direct)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Direct => "Direct Wi-Fi",
            Self::Tailscale => "Tailscale",
        }
    }
}

fn invalid(index: usize, field: &str, tailnet: bool) -> Option<&'static str> {
    match index {
        0 if field.trim().is_empty() => Some("Enter a Wi-Fi name."),
        1 if field.len() < 8 => Some("Wi-Fi password needs 8–63 characters."),
        ORIGIN => match Route::for_origin(field) {
            Some(Route::Tailscale) if !tailnet => Some("This server needs Tailscale."),
            Some(_) => None,
            None => Some("Enter a valid server name. No path."),
        },
        3 if field.is_empty() || field != field.trim() => {
            Some("Enter a username without outer spaces.")
        }
        4 if field.is_empty() => Some("Enter the sync password."),
        _ => None,
    }
}

/// Parse the HTTPS destination for both the editor and transport. Returns
/// (authority, DNS host, port) without a trailing slash. The transport
/// permits a full 253-byte DNS name even though the editor caps input at 160.
pub fn parse_origin(value: &str) -> Option<(&str, &str, u16)> {
    parse_endpoint(value, false)
}

fn parse_endpoint(value: &str, allow_short: bool) -> Option<(&str, &str, u16)> {
    if value.len() > 268 {
        return None;
    }
    let authority = value.strip_prefix(PREFIX)?;
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    let (host, port) = match authority.split_once(':') {
        Some((host, port))
            if !port.starts_with('0')
                && port.len() <= 5
                && port.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (host, port.parse().ok()?)
        }
        Some(_) => return None,
        None => (authority, 443),
    };
    // DNS names only. Reject userinfo, paths, escaped separators, numeric
    // hosts, empty labels and ambiguous alternate address spellings.
    if host.len() > 253
        || match host.rsplit_once('.') {
            Some((_, tld)) => !tld.bytes().all(|b| b.is_ascii_alphabetic()),
            None => !allow_short,
        }
        || host.split('.').any(|label| {
            !(1..=63).contains(&label.len())
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return None;
    }
    Some((authority, host, port))
}
