use super::{
    CANCEL, CHECK, Editor, Form, LABELS, LIMIT, ORIGIN, Rect, UTC, WIFI, keyboard, secret, target,
};
use crate::x4::UI_FONT;
use alloc::format;
use sinopia_core::{Frame, PixelFormat, TextReader, TextStyle, View};
use std::io;

pub(super) fn paint(form: &Form, frame: &mut Frame) -> io::Result<()> {
    let mut page = Page {
        frame,
        strip: Frame::with_format(432, 52, PixelFormat::Mono1, 2808).map_err(io::Error::other)?,
    };
    page.frame.clear();
    if let Some(editor) = &form.edit {
        page.editor(form.focus, editor, form.message)
    } else {
        page.summary(form)
    }
}

struct Page<'a> {
    frame: &'a mut Frame,
    strip: Frame,
}

impl Page<'_> {
    fn summary(&mut self, form: &Form) -> io::Result<()> {
        self.left(20, 26, 36, "BookOrbit")?;
        self.center(362, 26, 22, "Read-only check")?;
        self.outline(Rect(264, 6, 196, 40));
        self.left(21, 60, 22, "Wi-Fi only · Tailscale unavailable")?;
        self.left(21, 87, 21, "One use · Credentials are never saved")?;
        let hints = [
            "Enter network name",
            "8–63 characters",
            "https://",
            "Enter username",
            "Enter password",
            "YYYYMMDDhhmm",
        ];
        for (i, value) in form.values.iter().enumerate() {
            let area = target(i);
            let Rect(x, y, w, h) = area;
            self.left(x + 12, y + 19, 20, LABELS[i])?;
            if value.0.is_empty() {
                self.left(x + 12, y + 56, 25, hints[i])?;
            } else if secret(i) {
                self.left(x + 12, y + 56, 25, "••••••••")?;
            } else if i == UTC {
                self.left(x + 12, y + 56, 25, &utc_display(value.text()))?;
            } else {
                self.tail(x + 12, y + 56, value.text(), 25)?;
            }
            for d in 0..10 {
                self.bar(x + w - 18 - d, y + 40 + d, 3, 3);
                self.bar(x + w - 18 - d, y + 40 - d, 3, 3);
            }
            if i == form.focus {
                self.invert(area);
            } else {
                self.bar(x, y + h + 3, w, 1);
            }
        }
        self.center(240, 653, 21, "Test Wi-Fi ends setup without comparing.")?;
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
        self.center(240, 782, 21, "Hold Previous to cancel and clear all")
    }

    fn editor(&mut self, i: usize, edit: &Editor, message: Option<&str>) -> io::Result<()> {
        let text = edit.draft.text();
        let kb = &edit.keyboard;
        let numeric = i == UTC;
        self.left(20, 39, 34, LABELS[i])?;
        self.center(397, 39, 23, &format!("{} / {}", text.len(), LIMIT[i]))?;
        let hint = match i {
            0 => "Enter the exact network name.",
            1 => "Use 8–63 characters. Case matters.",
            ORIGIN => "Enter the host name and optional port.",
            3 => "Use your BookOrbit sync username.",
            UTC => "Use current UTC from a trusted clock.",
            _ => "Use your BookOrbit sync password.",
        };
        // Keep the complete destination visible before committing it.
        // The longest valid origin fits eight lines of 20 ASCII bytes.
        if i == ORIGIN && !line(&self.strip, text, 24)?.is_last() {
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
                message.unwrap_or("Wi-Fi must reach this host directly."),
            )?;
        } else {
            self.left(20, 86, 22, hint)?;
            self.outline(Rect(18, 116, 444, 100));
            if numeric {
                self.center(240, 166, 31, &utc_display(text))?;
            } else if secret(i) {
                if text.is_empty() {
                    self.left(36, 166, 29, "Enter password")?;
                } else {
                    // Render no raw password glyphs, even behind the mask.
                    self.left(36, 166, 30, &"•".repeat(text.len().min(20)))?;
                }
            } else if text.is_empty() {
                self.left(36, 166, 29, "Start typing")?;
            } else {
                self.tail(36, 166, text, 28)?;
            }
            let (detail, help) = match i {
                0 => (
                    "Test Wi-Fi checks the network only.",
                    "It needs just the Wi-Fi name and password.",
                ),
                1 => (
                    "Test Wi-Fi ends this session.",
                    "To compare progress, fill in all six fields.",
                ),
                ORIGIN => (
                    "Wi-Fi must reach this host directly.",
                    "Tailscale is unavailable in this build.",
                ),
                UTC => (
                    "YYYYMMDDhhmm · 24-hour time",
                    "Check sets the clock to verify HTTPS.",
                ),
                _ => (
                    "Compare the two reading positions.",
                    "Neither saved position will change.",
                ),
            };
            self.center(240, 238, 21, detail)?;
            self.center(240, 272, 21, message.unwrap_or(help))?;
        }
        if numeric {
            self.center(240, 405, 26, "Year · Month · Day")?;
            self.center(240, 451, 26, "Hour · Minute")?;
            self.center(240, 496, 22, "Month through minute use two digits.")?;
        }
        // Use a small surface for single glyphs. Each draw has a fixed
        // bound of 40 printable keys and seven editing controls.
        let mut glyph =
            Frame::with_format(40, 40, PixelFormat::Mono1, 200).map_err(io::Error::other)?;
        for row in 0..6 {
            let count = keyboard::columns(row, numeric);
            for col in 0..count {
                let rect = keyboard::area(row, col, numeric);
                let selected = kb.row == row && kb.column == Some(col);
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
                        4 if numeric => "Delete last digit",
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
                let Rect(_, y, _, h) = keyboard::area(row, 0, numeric);
                self.bar(1, y, 7, h);
                self.bar(472, y, 7, h);
            }
        }
        self.center(
            240,
            714,
            22,
            if kb.column.is_some() {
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

fn utc_display(text: &str) -> alloc::string::String {
    let digits = format!("{text:_<12}");
    format!(
        "{}-{}-{}   {}:{}",
        &digits[..4],
        &digits[4..6],
        &digits[6..8],
        &digits[8..10],
        &digits[10..]
    )
}
