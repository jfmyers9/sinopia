use super::{
    CANCEL, CHECK, Editor, Form, LABELS, LIMIT, ORIGIN, PROVIDER, REMEMBER, Rect, WIFI, keyboard,
    secret, target,
};
use crate::x4::UI_FONT;
use alloc::format;
use sinopia_core::{Frame, PixelFormat, TextError, TextReader, TextStyle, View};
use std::io;

pub(super) fn paint(form: &Form, frame: &mut Frame) -> io::Result<()> {
    let mut page = Page::new(frame).map_err(io::Error::other)?;
    if let Some(confirm) = form.signing_out {
        page.center(240, 110, 34, "Tailscale")?;
        page.center(240, 202, 23, "This reader remembers approval.")?;
        page.center(240, 260, 22, "Sign out to remove its local identity.")?;
        page.center(240, 300, 22, "The next check needs approval.")?;
        page.center(240, 357, 22, "Saved passwords stay on the card.")?;
        page.button(super::KEEP, "Back", 25, !confirm)?;
        page.button(super::FORGET, "Sign out", 25, confirm)
    } else if let Some(picker) = &form.picker {
        page.networks(picker)
    } else if let Some(editor) = &form.edit {
        page.editor(form.focus, editor, form.message, form.tailnet)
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
            self.center(240, 116, 24, "Open on a trusted phone or computer.")?;
            self.center(240, 153, 22, "Type the lines as one address.")?;
            self.outline(Rect(18, 186, 444, 210));
            // At most five lines. ASCII was validated before any rendering.
            let first = 291 - 16 * token.len().div_ceil(16);
            self.center(240, first, 27, LOGIN)?;
            for (row, chunk) in token.as_bytes().chunks(16).enumerate() {
                self.center(
                    240,
                    first + 32 * (row + 1),
                    26,
                    core::str::from_utf8(chunk).expect("ASCII"),
                )?;
            }
            self.center(240, 574, 28, "Keep this link private.")?;
            self.center(240, 625, 23, "Only approve the reader you recognize.")?;
            self.center(240, 663, 23, "Leave this screen open while you sign in.")?;
            self.center(240, 742, 23, "Waiting for approval…")?;
        } else {
            self.center(240, 192, 28, "Cannot show this approval link.")?;
            self.center(240, 250, 23, "The address is invalid or too long.")?;
            self.center(240, 305, 23, "Cancel and start a new check.")?;
        }
        self.button(CANCEL_LOGIN, "Cancel", 27, true)?;
        self.center(240, 502, 21, "Hold Previous or Next to cancel")
    }

    fn networks(&mut self, picker: &super::scan::Picker) -> io::Result<()> {
        use super::scan::*;
        self.center(240, 32, 34, "Choose Wi-Fi")?;
        self.center(240, 68, 21, "2.4 GHz · WPA2 or WPA3 Personal")?;
        if picker.pending {
            self.center(240, 290, 29, "Searching nearby…")?;
        } else if picker.visible().is_empty() {
            self.center(
                240,
                290,
                26,
                if picker.failed {
                    "Wi-Fi scan failed"
                } else {
                    "No compatible networks found"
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

    fn summary(&mut self, form: &Form) -> io::Result<()> {
        self.left(20, 34, 34, "KOReader Sync")?;
        if form.persistent_tailnet {
            self.button(
                target(super::TAILNET),
                "Tailscale",
                24,
                form.focus == super::TAILNET,
            )?;
        } else {
            self.center(374, 34, 22, "Read-only check")?;
            self.outline(Rect(288, 12, 172, 44));
        }
        self.left(
            21,
            75,
            22,
            if form.persistent_tailnet {
                "Read-only · Remembers Tailscale login"
            } else if form.tailnet {
                "Wi-Fi + Tailscale · Private route only"
            } else {
                "Wi-Fi only · Tailscale unavailable"
            },
        )?;
        let hints = [
            if form.discovery {
                "Find nearby networks"
            } else {
                "Enter network name"
            },
            "8–63 characters",
            "https://",
            "Enter username",
            "Enter password",
        ];
        for (i, value) in form.values.iter().enumerate() {
            let area = target(i);
            let Rect(x, y, w, h) = area;
            self.left(x + 12, y + 19, 20, LABELS[i])?;
            if value.0.is_empty() {
                self.left(x + 12, y + h - 22, 25, hints[i])?;
            } else if form.recalled[i] {
                self.left(x + 12, y + h - 22, 25, "Saved · Tap to replace")?;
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
                PROVIDER,
                "Provider",
                if form.bookorbit() {
                    "BookOrbit"
                } else {
                    "Standard KOSync"
                },
            ),
        ] {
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
        self.center(
            240,
            649,
            20,
            if form.save_passwords {
                "Save both passwords on SD · Not secure"
            } else if form.can_save_passwords {
                "Tap Remember to save both passwords."
            } else if form.remember() {
                "Save Wi-Fi name, server, user and provider."
            } else {
                "Remember is off · Passwords are never saved."
            },
        )?;
        for (i, name) in [
            (CANCEL, "Cancel"),
            (WIFI, "Test Wi-Fi"),
            (CHECK, "Check progress"),
        ] {
            self.button(target(i), name, 23, form.focus == i)?;
        }
        self.center(
            240,
            754,
            21,
            form.message
                .unwrap_or("Page keys move · Hold Next to select"),
        )?;
        self.center(240, 782, 21, "Hold Previous to exit setup")
    }

    fn editor(
        &mut self,
        i: usize,
        edit: &Editor,
        message: Option<&str>,
        tailnet: bool,
    ) -> io::Result<()> {
        let text = edit.draft.text();
        let kb = &edit.keyboard;

        self.left(20, 39, 34, LABELS[i])?;
        self.center(397, 39, 23, &format!("{} / {}", text.len(), LIMIT[i]))?;
        let hint = match i {
            0 => "Enter the exact network name.",
            1 => "Use 8–63 characters. Case matters.",
            ORIGIN if tailnet => "Use a short name or device.tailnet.ts.net.",
            ORIGIN => "Enter the host name and optional port.",
            3 => "Enter your sync username.",
            _ => "Enter your sync password.",
        };
        // Up to 40 printable keys and eight editing controls.
        let mut glyph =
            Frame::with_format(40, 40, PixelFormat::Mono1, 200).map_err(io::Error::other)?;
        if secret(i) {
            self.password(i, edit, hint, message, &mut glyph)?;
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
            self.center(
                240,
                274,
                21,
                message.unwrap_or(if tailnet {
                    "Use a short name or device.tailnet.ts.net."
                } else {
                    "Wi-Fi must reach this host directly."
                }),
            )?;
        } else {
            self.left(20, 86, 22, hint)?;
            self.outline(Rect(18, 116, 444, 100));
            if text.is_empty() {
                self.left(36, 166, 29, "Start typing")?;
            } else {
                self.tail(36, 166, text, 28)?;
            }
            let (detail, help) = match i {
                0 => (
                    "Test Wi-Fi checks the network only.",
                    "It needs just the Wi-Fi name and password.",
                ),
                ORIGIN if tailnet => (
                    "Enter a unique device name like reader.",
                    "The private route uses its full HTTPS name.",
                ),
                ORIGIN => (
                    "Wi-Fi must reach this host directly.",
                    "Tailscale is unavailable in this build.",
                ),
                _ => (
                    "Compare the two reading positions.",
                    "Neither saved position will change.",
                ),
            };
            self.center(240, 238, 21, detail)?;
            self.center(240, 272, 21, message.unwrap_or(help))?;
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
                        _ => ["Discard edit", "Clear", "Done"][col],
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
        self.center(
            240,
            714,
            22,
            if kb.row == keyboard::REVEAL {
                "Hold Next to toggle visibility"
            } else if kb.column.is_some() {
                "Page keys choose a key · Hold Next to type"
            } else {
                "Page keys choose a row · Hold Next to select"
            },
        )?;
        self.center(
            240,
            758,
            21,
            if kb.column.is_some() {
                "Hold Previous for rows"
            } else {
                "Hold Previous to discard this edit"
            },
        )
    }

    fn password(
        &mut self,
        i: usize,
        edit: &Editor,
        hint: &str,
        message: Option<&str>,
        glyph: &mut Frame,
    ) -> io::Result<()> {
        let text = edit.draft.text();
        self.center(
            240,
            246,
            21,
            if edit.revealed {
                if text.len() > 63 {
                    "Last 63 characters · Dots mark spaces"
                } else {
                    "Password visible · Dots mark spaces"
                }
            } else {
                hint
            },
        )?;
        self.outline(Rect(18, 129, 444, 94));
        if text.is_empty() {
            self.left(36, 176, 29, "Enter password")?;
        } else if !edit.revealed {
            self.left(36, 176, 30, &"•".repeat(text.len().min(20)))?;
        } else {
            // Show whitespace and repeated characters exactly. Borrow
            // individual ASCII glyphs instead of formatting a secret.
            // Three rows of 21 fit the complete longest Wi-Fi passphrase.
            let visible = &text[text.len().saturating_sub(63)..];
            let first = 176 - 14 * ((visible.len() - 1) / 21);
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
        self.center(
            240,
            281,
            20,
            message.unwrap_or(if i == 1 {
                "Test Wi-Fi keeps these fields open."
            } else {
                "Done returns to setup."
            }),
        )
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
