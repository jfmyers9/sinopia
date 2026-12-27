use super::{
    CANCEL, CHECK, Editor, Form, LIMIT, ORIGIN, REMEMBER, Rect, SERVER_TYPE, WIFI, keyboard,
    secret, target,
};
use crate::x4::UI_FONT;
use alloc::format;
use sinopia_core::{Frame, PixelFormat, TextError, TextReader, TextStyle, View};
use std::io;

pub(super) fn paint(form: &Form, frame: &mut Frame) -> io::Result<()> {
    let mut page = Page::new(frame).map_err(io::Error::other)?;
    if let Some(confirm) = form.signing_out {
        page.center(240, 120, 36, "Tailscale")?;
        page.bar(24, 160, 432, 2);
        page.center(240, 260, 24, "Sign out of Tailscale on this reader?")?;
        page.center(240, 316, 22, "Saved passwords stay on the card.")?;
        page.button(super::KEEP, "Back", 25, !confirm)?;
        page.button(super::FORGET, "Sign out", 25, confirm)
    } else if let Some(choice) = form.menu {
        page.menu(form, choice)
    } else if let Some(picker) = &form.picker {
        page.networks(picker)
    } else if let Some(editor) = &form.edit {
        page.editor(form, editor, form.message)
    } else if form.mode != super::Mode::Session {
        page.device(form)
    } else {
        page.summary(form)
    }
}

const LOGIN: &str = "https://login.tailscale.com/a/";
// Second list row of the X4's two-row pending notice. Keep in sync with
// daily::review::dismiss via the list_row regression test.
const CANCEL_LOGIN: Rect = Rect(72, 424, 336, 48);

/// Render the complete private approval address or a generic failure.
/// Never show an abbreviated token, user-controlled host or diagnostic.
pub fn draw_login(frame: &mut Frame, url: &str) -> Result<(), TextError> {
    let mut page = Page::new(frame)?;
    let token = url.strip_prefix(LOGIN).filter(|s| {
        (1..=80).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    });
    page.login(token).map_err(|_| TextError::PageTooSmall)
}

struct Page<'a> {
    frame: &'a mut Frame,
    strip: Frame,
}

impl<'a> Page<'a> {
    fn new(frame: &'a mut Frame) -> Result<Self, TextError> {
        if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
            return Err(TextError::PageTooSmall);
        }
        frame.clear();
        let strip = Frame::with_format(432, 52, PixelFormat::Mono1, 2808)
            .map_err(|_| TextError::PageTooSmall)?;
        Ok(Self { frame, strip })
    }

    fn login(&mut self, token: Option<&str>) -> io::Result<()> {
        self.center(240, 43, 36, "Tailscale approval")?;
        self.bar(24, 80, 432, 2);
        if let Some(token) = token {
            use qrcodegen_no_heap::{QrCode, QrCodeEcc, Version};
            // Up to 110 validated ASCII bytes. Two 212-byte buffers at
            // version 6, with a quiet zone of at least four modules.
            const MAX: Version = Version::new(6);
            let mut tmp = [0; MAX.buffer_len()];
            let mut out = [0; MAX.buffer_len()];
            let link = format!("{LOGIN}{token}");
            let code = QrCode::encode_text(
                &link,
                &mut tmp,
                &mut out,
                QrCodeEcc::Low,
                Version::MIN,
                MAX,
                None,
                true,
            )
            .map_err(|_| io::ErrorKind::InvalidInput)?;
            let width = code.size() as usize;
            let scale = 312 / (width + 8);
            for y in 0..width {
                for x in 0..width {
                    if code.get_module(x as i32, y as i32) {
                        self.bar(
                            240 - width * scale / 2 + x * scale,
                            247 - width * scale / 2 + y * scale,
                            scale,
                            scale,
                        );
                    }
                }
            }
            // Preserve the complete link for readers without a camera.
            self.center(240, 522, 26, LOGIN)?;
            for (row, chunk) in token.as_bytes().chunks(16).enumerate() {
                self.center(
                    240,
                    556 + 32 * row,
                    26,
                    core::str::from_utf8(chunk).expect("ASCII"),
                )?;
            }
        } else {
            self.center(240, 240, 28, "Cannot show approval link")?;
            self.center(240, 294, 23, "Cancel and try again.")?;
        }
        self.button(CANCEL_LOGIN, "Cancel", 27, true)
    }

    fn networks(&mut self, picker: &super::scan::Picker) -> io::Result<()> {
        use super::scan::*;
        self.center(240, 38, 34, "Choose Wi-Fi")?;
        self.bar(20, 74, 440, 2);
        if picker.pending {
            self.center(240, 290, 29, "Searching…")?;
        } else if picker.visible().is_empty() {
            self.center(
                240,
                290,
                26,
                if picker.failed {
                    "Wi-Fi scan failed"
                } else {
                    "No networks found"
                },
            )?;
        } else {
            for (i, name) in picker.visible().iter().enumerate() {
                let area = row(i);
                let text = name.text();
                if line(&self.strip, text, 28)?.is_last() {
                    self.left(34, area.1 + 35, 25, text)?;
                } else {
                    let (a, b) = text.split_at(16.min(text.len()));
                    self.left(34, area.1 + 20, 21, a)?;
                    if !b.is_empty() {
                        self.left(34, area.1 + 49, 21, b)?;
                    }
                }
                if picker.selected(i) {
                    self.invert(area);
                } else {
                    self.outline(area);
                }
            }
            if picker.pages() > 1 {
                self.button(PREV, "Previous", 23, false)?;
                self.center(
                    240,
                    573,
                    23,
                    &format!("{} / {}", picker.page() + 1, picker.pages()),
                )?;
                self.button(NEXT, "Next", 23, false)?;
            }
        }
        self.button(
            MANUAL,
            "Enter manually",
            25,
            picker.manual() && !picker.pending,
        )?;
        if !picker.pending {
            self.button(AGAIN, "Scan again", 24, picker.again())?;
        }
        self.button(
            BACK,
            if picker.pending { "Cancel" } else { "Back" },
            24,
            picker.back(),
        )
    }

    fn menu(&mut self, form: &Form, focus: super::Choice) -> io::Result<()> {
        self.bar(20, 80, 440, 2);
        if focus.saved() {
            self.center(
                240,
                42,
                36,
                if form.catalog {
                    "OPDS books"
                } else {
                    "KOReader Sync"
                },
            )?;
            self.center(240, 154, 26, form.route.label())?;
            let server = form.fields().2;
            // Show the complete destination, even at the 160-byte limit.
            if line(&self.strip, server, 27)?.is_last() {
                self.center(240, 298, 27, server)?;
            } else {
                let start = 298 - 14 * (server.len().div_ceil(20) - 1);
                for (i, chunk) in server.as_bytes().chunks(20).enumerate() {
                    self.center(
                        240,
                        start + i * 28,
                        21,
                        core::str::from_utf8(chunk).expect("ASCII"),
                    )?;
                }
            }
            self.center(
                240,
                466,
                24,
                if form.catalog {
                    "Browse books on this server."
                } else {
                    "Checking won’t change either save."
                },
            )?;
        } else {
            self.center(240, 42, 36, "Connection")?;
            self.center(240, 123, 23, "Direct Wi-Fi uses a web address.")?;
            self.center(240, 160, 23, "Tailscale uses a private device name.")?;
            if !form.fields().2.is_empty() {
                self.center(240, 580, 22, "Changing connection clears the server")?;
                self.center(240, 612, 22, "and sync password in this form.")?;
            }
        }
        for &choice in focus.controls(form.persistent_tailnet) {
            let (area, label) = choice.button();
            let label = if form.catalog && choice == super::Choice::Check {
                "Browse books"
            } else {
                label
            };
            self.button(area, label, 26, choice == focus)?;
        }
        Ok(())
    }

    fn device(&mut self, form: &Form) -> io::Result<()> {
        use super::{
            Mode,
            device::{ACCESS, DELETE, EDIT, TEST},
        };
        use sinopia_core::controls::bookshelf::Labels;
        let font = Labels::new(sinopia_fonts::SANS).map_err(io::Error::other)?;
        let title = Labels::new(UI_FONT).map_err(io::Error::other)?;
        let wifi = form.mode == Mode::Network;
        let heading = if wifi {
            "Wi-Fi network"
        } else if form.catalog {
            "OPDS catalog"
        } else {
            "KOReader Sync"
        };
        title.line(self.frame, 39., heading, 144..456, 44, true);
        self.bar(24, 86, 432, 2);
        let route = if form.uses_tailnet() {
            "Tailscale"
        } else {
            "Direct HTTPS"
        };
        if wifi && form.saved {
            self.wifi_name(form.fields().0, 138)?;
        } else if form.summary {
            let (_, _, origin, user, _) = form.fields();
            font.line(self.frame, 32., origin, 24..456, 144, true);
            let password = if form.recalled[4] {
                "Saved"
            } else {
                "Session only"
            };
            for (y, name, value) in [
                (236, "Connection", route),
                (
                    310,
                    if form.public_catalog() {
                        "Access"
                    } else {
                        "Username"
                    },
                    if form.public_catalog() {
                        "Public"
                    } else {
                        user
                    },
                ),
                (
                    384,
                    "Password",
                    if form.public_catalog() { "" } else { password },
                ),
                (
                    458,
                    "Progress sync",
                    if form.catalog { "" } else { "Manual" },
                ),
            ] {
                if value.is_empty() {
                    continue;
                }
                self.bar(24, y - 37, 432, 1);
                font.line(self.frame, 27., name, 24..210, y, false);
                font.line(self.frame, 26., value, 214..456, y, true);
            }
        } else if !wifi {
            font.line(self.frame, 26., "Connection", 24..210, 574, false);
            font.line(self.frame, 26., route, 214..456, 574, true);
        }
        for i in form.controls() {
            let rect = form.area(i);
            let Rect(x, y, w, h) = rect;
            let selected = form.focus == i;
            self.outline(rect);
            match i {
                0..=4 => {
                    let value = form.values[i].text();
                    let text = if value.is_empty() {
                        match i {
                            0 if form.discovery => "Scan for nearby Wi-Fi",
                            ORIGIN if form.uses_tailnet() => "Device name or MagicDNS",
                            ORIGIN => "https://",
                            3 => "Enter username",
                            4 | 1 => "Enter password",
                            _ => "Enter network name",
                        }
                    } else if form.recalled[i] {
                        "Saved"
                    } else if secret(i) {
                        "••••••••"
                    } else {
                        value
                    };
                    let name = if i == 1 && form.saved && form.recalled[1] {
                        "Change password"
                    } else {
                        ["Network", "Password", "Server", "Username", "Password"][i]
                    };
                    font.line(self.frame, 21., name, x + 12..x + w - 20, y + 19, false);
                    font.line(self.frame, 27., text, x + 12..x + w - 34, y + 54, false);
                    for d in 0..10 {
                        self.bar(x + w - 14 - d, y + h / 2 + d, 3, 3);
                        self.bar(x + w - 14 - d, y + h / 2 - d, 3, 3);
                    }
                }
                ACCESS => {
                    font.line(self.frame, 27., "Public", 20..240, y + h / 2, true);
                    font.line(self.frame, 27., "Sign in", 240..460, y + h / 2, true);
                    self.invert(Rect(
                        if form.public_catalog() { 20 } else { 240 },
                        y,
                        220,
                        h,
                    ));
                    if selected {
                        self.bar(9, y + 8, 5, h - 16);
                    }
                    continue;
                }
                _ => {
                    let label = match i {
                        DELETE if wifi => "Forget network…",
                        DELETE => "Remove…",
                        EDIT => "Edit",
                        TEST => "Test connection",
                        REMEMBER if form.save_passwords => "Remember password  ·  On",
                        REMEMBER => "Remember password  ·  Off",
                        SERVER_TYPE if form.bookorbit() => "Server type  ·  BookOrbit",
                        SERVER_TYPE => "Server type  ·  KOSync",
                        WIFI => "Test Wi-Fi",
                        CHECK if wifi && form.saved && form.recalled[1] => "Prefer network",
                        CANCEL => "‹  Back",
                        CHECK if form.mode != Mode::Run => "Save",
                        CHECK if form.catalog => "Browse books",
                        _ => "Check progress",
                    };
                    font.line(
                        self.frame,
                        if i == TEST { 25. } else { 27. },
                        label,
                        x + 5..x + w - 5,
                        y + h / 2,
                        true,
                    );
                }
            }
            if selected {
                self.invert(rect);
            }
        }
        if !form.summary
            && ((wifi && !form.recalled[1]) || (form.save_passwords && !form.public_catalog()))
        {
            font.line(
                self.frame,
                21.,
                "Saved on SD without encryption",
                24..456,
                637,
                true,
            );
        }
        if let Some(message) = form.message.or_else(|| form.route_error()) {
            font.line(self.frame, 22., message, 16..464, 766, true);
        }
        Ok(())
    }

    fn summary(&mut self, form: &Form) -> io::Result<()> {
        self.left(
            20,
            36,
            34,
            if form.catalog {
                "OPDS books"
            } else {
                "KOReader Sync"
            },
        )?;
        if form.supports_tailnet {
            self.button(
                target(super::CONNECTION),
                form.route.label(),
                24,
                form.focus == super::CONNECTION,
            )?;
        } else {
            self.center(374, 36, 24, form.route.label())?;
        }
        self.bar(20, 74, 440, 2);
        let hints = [
            if form.discovery {
                "Select network"
            } else {
                "Network name"
            },
            "Password",
            if form.uses_tailnet() {
                "Device name or MagicDNS"
            } else {
                "https://books.example.com"
            },
            "Username",
            "Password",
        ];
        for (i, value) in form.values.iter().enumerate() {
            let area = target(i);
            let Rect(x, y, w, h) = area;
            self.left(x + 12, y + 19, 20, form.label(i))?;
            if value.0.is_empty() {
                self.left(x + 12, y + h - 22, 25, hints[i])?;
            } else if form.recalled[i] {
                self.left(x + 12, y + h - 22, 25, "Saved")?;
            } else if secret(i) {
                self.left(x + 12, y + h - 22, 25, "••••••••")?;
            } else {
                self.tail(x + 12, y + h - 22, value.text(), 25)?;
            }
            let mid = y + h / 2;
            for d in 0..10 {
                self.bar(x + w - 18 - d, mid + d, 3, 3);
                self.bar(x + w - 18 - d, mid - d, 3, 3);
            }
            if i == form.focus {
                self.invert(area);
            } else {
                self.bar(x, y + h + 3, w, 1);
            }
        }
        for (index, label, value) in [
            (
                REMEMBER,
                "Remember",
                if form.save_passwords {
                    "Passwords"
                } else if form.can_save_passwords && form.remember() {
                    "Names only"
                } else if form.remember() {
                    "On"
                } else {
                    "Off"
                },
            ),
            (
                SERVER_TYPE,
                "Server type",
                if form.bookorbit() {
                    "BookOrbit"
                } else {
                    "KOSync"
                },
            ),
        ] {
            if form.catalog && index == SERVER_TYPE {
                self.center(340, 574, 22, "BookOrbit")?;
                self.center(340, 602, 22, "OPDS account")?;
                continue;
            }
            let area = target(index);
            let Rect(x, y, w, _) = area;
            self.center(x + w / 2, y + 19, 20, label)?;
            self.center(x + w / 2, y + 49, 25, value)?;
            if form.focus == index {
                self.invert(area);
            } else {
                self.outline(area);
            }
        }
        if form.save_passwords {
            self.center(240, 649, 20, "Stored on SD · Not encrypted")?;
        }
        for (i, name) in [
            (CANCEL, "Cancel"),
            (WIFI, "Test Wi-Fi"),
            (
                CHECK,
                if form.catalog {
                    "Browse books"
                } else {
                    "Check progress"
                },
            ),
        ] {
            self.button(target(i), name, 23, form.focus == i)?;
        }
        if let Some(message) = form.message {
            self.center(240, 764, 22, message)?;
        }
        Ok(())
    }

    // The entire case-sensitive name must remain visible while entering
    // a key. Scan and storage both accept up to 32 printable ASCII bytes.
    fn wifi_name(&mut self, name: &str, cy: usize) -> io::Result<()> {
        if line(&self.strip, name, 27)?.is_last() {
            self.center(240, cy, 27, name)
        } else {
            let (a, b) = name.split_at(name.len() / 2);
            self.center(240, cy - 13, 22, a)?;
            self.center(240, cy + 13, 22, b)
        }
    }

    fn editor(&mut self, form: &Form, edit: &Editor, message: Option<&str>) -> io::Result<()> {
        let i = form.focus;
        let text = edit.draft.text();
        let kb = &edit.keyboard;

        if i == 1 && form.mode == super::Mode::Network && !form.fields().0.is_empty() {
            // The reveal control occupies the next row. Keep the full
            // selected SSID in the header, clear of the character count.
            let name = form.fields().0;
            let font = sinopia_core::controls::bookshelf::Labels::new(sinopia_fonts::SANS)
                .map_err(io::Error::other)?;
            if font.fit(30., name, 312) == name.len() {
                font.line(self.frame, 30., name, 20..332, 36, false);
            } else {
                let (a, b) = name.split_at(name.len() / 2);
                font.line(self.frame, 21., a, 20..332, 20, false);
                font.line(self.frame, 21., b, 20..332, 47, false);
            }
        } else {
            self.left(20, 36, 34, form.label(i))?;
        }
        self.center(404, 36, 22, &format!("{} / {}", text.len(), LIMIT[i]))?;
        // Up to 40 printable keys and eight editing controls.
        let mut glyph =
            Frame::with_format(40, 40, PixelFormat::Mono1, 200).map_err(io::Error::other)?;
        if secret(i) {
            self.password(edit, message, &mut glyph)?;
        } else if i == ORIGIN && !line(&self.strip, text, 24)?.is_last() {
            // Keep the complete destination visible before committing it.
            // The longest valid origin fits eight lines of 20 ASCII bytes.
            for (row, chunk) in text.as_bytes().chunks(20).enumerate() {
                self.left(
                    20,
                    82 + 22 * row,
                    19,
                    core::str::from_utf8(chunk).expect("ASCII"),
                )?;
            }
            if let Some(message) = message {
                self.center(240, 274, 21, message)?;
            }
        } else {
            self.outline(Rect(18, 96, 444, 116));
            if !text.is_empty() {
                self.tail(36, 154, text, 28)?;
            }
            if let Some(message) = message {
                self.center(240, 252, 22, message)?;
            }
        }
        for row in 0..keyboard::rows(secret(i)) {
            let count = keyboard::columns(row);
            for col in 0..count {
                let rect = keyboard::area(row, col);
                let selected = kb.row == row && (kb.column == Some(col) || row == keyboard::REVEAL);
                if row < 4 {
                    let ch = [kb.character(row, col)];
                    let label = core::str::from_utf8(&ch).expect("ASCII key");
                    let Rect(x, y, w, h) = rect;
                    stamp(
                        self.frame,
                        &mut glyph,
                        x + w / 2,
                        y + h / 2,
                        27,
                        label,
                        true,
                    )?;
                    if selected {
                        self.invert(rect);
                    } else {
                        self.outline(rect);
                    }
                } else {
                    let name = match row {
                        keyboard::REVEAL => {
                            if edit.revealed {
                                "Hide password"
                            } else {
                                "Show password"
                            }
                        }
                        4 => [
                            if kb.caps { "abc" } else { "Caps" },
                            if kb.symbols { "ABC" } else { "#+=" },
                            "Space",
                            "Del",
                        ][col],
                        _ => ["Cancel", "Clear", "Done"][col],
                    };
                    self.button(rect, name, 24, selected)?;
                }
            }
            if row == kb.row && kb.column.is_none() {
                let Rect(_, y, _, h) = keyboard::area(row, 0);
                self.bar(1, y, 7, h);
                self.bar(472, y, 7, h);
            }
        }
        Ok(())
    }

    fn password(
        &mut self,
        edit: &Editor,
        message: Option<&str>,
        glyph: &mut Frame,
    ) -> io::Result<()> {
        let text = edit.draft.text();
        self.outline(Rect(18, 129, 444, 98));
        if !text.is_empty() && !edit.revealed {
            self.left(36, 178, 30, &"•".repeat(text.len().min(20)))?;
        } else if !text.is_empty() {
            // Show whitespace and repeated characters exactly. Borrow
            // individual ASCII glyphs instead of formatting a secret.
            // Three rows of 21 fit the complete longest Wi-Fi passphrase.
            let visible = &text[text.len().saturating_sub(63)..];
            let first = 178 - 14 * ((visible.len() - 1) / 21);
            for (n, byte) in visible.bytes().enumerate() {
                let label = if byte == b' ' {
                    "·"
                } else {
                    &visible[n..n + 1]
                };
                stamp(
                    self.frame,
                    glyph,
                    40 + 20 * (n % 21),
                    first + 28 * (n / 21),
                    20,
                    label,
                    true,
                )?;
            }
        }
        let note = message.or_else(|| {
            edit.revealed.then_some(if text.len() > 63 {
                "Last 63 characters · Dots mark spaces"
            } else {
                "Dots mark spaces"
            })
        });
        if let Some(note) = note {
            self.center(240, 264, 21, note)?;
        }
        Ok(())
    }

    fn tail(&mut self, x: usize, y: usize, text: &str, px: u16) -> io::Result<()> {
        // Reserve the right edge for padding and the disclosure arrow.
        for size in [px, 21] {
            if line(&self.strip, text, size + 3)?.is_last() {
                return self.left(x, y, size, text);
            }
        }
        let start = text.len().saturating_sub(17);
        self.left(x, y, 21, &format!("…{}", &text[start..]))
    }

    fn left(&mut self, x: usize, y: usize, size: u16, text: &str) -> io::Result<()> {
        stamp(self.frame, &mut self.strip, x, y, size, text, false)
    }

    fn center(&mut self, x: usize, y: usize, size: u16, text: &str) -> io::Result<()> {
        stamp(self.frame, &mut self.strip, x, y, size, text, true)
    }

    fn button(&mut self, rect: Rect, label: &str, size: u16, selected: bool) -> io::Result<()> {
        let Rect(x, y, w, h) = rect;
        self.center(x + w / 2, y + h / 2, size, label)?;
        if selected {
            self.invert(rect);
        } else {
            self.outline(rect);
        }
        Ok(())
    }

    fn bar(&mut self, x: usize, y: usize, w: usize, h: usize) {
        for j in y..y + h {
            for i in x..x + w {
                self.frame.set_gray(i, j, 0);
            }
        }
    }

    fn outline(&mut self, Rect(x, y, w, h): Rect) {
        for left in [x, x + w - 2] {
            self.bar(left, y, 2, h);
        }
        for top in [y, y + h - 2] {
            self.bar(x, top, w, 2);
        }
    }

    fn invert(&mut self, Rect(x, y, w, h): Rect) {
        for j in y..y + h {
            for i in x..x + w {
                self.frame.set_gray(i, j, 255 - self.frame.gray_at(i, j));
            }
        }
    }
}

fn line<'a>(strip: &Frame, text: &'a str, size: u16) -> io::Result<TextReader<'a>> {
    let style = TextStyle {
        font_size: size,
        margin: 2,
        line_gap: 52,
    };
    TextReader::new(text, UI_FONT, strip, style).map_err(io::Error::other)
}

fn stamp(
    frame: &mut Frame,
    strip: &mut Frame,
    x: usize,
    y: usize,
    size: u16,
    text: &str,
    center: bool,
) -> io::Result<()> {
    let reader = line(strip, text, size)?;
    if !reader.is_last() {
        return Err(io::Error::other("Form label overflow"));
    }
    reader.render(strip);
    let rows = strip.pixels().chunks_exact(strip.stride());
    let right = rows
        .clone()
        .filter_map(|row| {
            let i = row.iter().rposition(|&b| b != 255)?;
            Some((i + 1) * 8 - row[i].trailing_ones() as usize)
        })
        .max()
        .unwrap_or(0);
    let left = if center {
        x.saturating_sub((right + 2) / 2)
    } else {
        x - 2
    };
    let top = y - usize::from(size) * 3 / 5 - 2;
    for (dy, row) in rows.enumerate() {
        for (i, &byte) in row.iter().enumerate() {
            let mut ink = !byte;
            while ink != 0 {
                let dx = 8 * i + 7 - ink.trailing_zeros() as usize;
                frame.set_gray(left + dx, top + dy, 0);
                ink &= ink - 1;
            }
        }
    }
    Ok(())
}
