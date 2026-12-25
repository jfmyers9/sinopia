use super::{ROWS, Rect, SLEEP, Settings, THUMB, TRACK_START, TRACK_WIDTH, stepper};
use crate::x4::UI_FONT;
use alloc::format;
use sinopia_core::{Frame, PixelFormat, TextReader, TextStyle, View};
use std::io;

const INK: u8 = 0;
const PAPER: u8 = 255;

pub(crate) fn sleeping(frame: &mut Frame) -> io::Result<()> {
    let mut page = Page {
        frame,
        line: Frame::with_format(432, 56, PixelFormat::Mono1, 3024).map_err(io::Error::other)?,
    };
    page.frame.clear();
    page.disk(240, 352, 48, INK);
    page.disk(261, 336, 43, PAPER);
    page.centered(240, 454, 40, "Sleeping")?;
    page.centered(240, 734, 27, "Sinopia")
}

impl Settings {
    pub(super) fn render(&self, frame: &mut Frame, battery: Option<(u8, bool)>) -> io::Result<()> {
        if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // TextReader clears its target on every render. Reuse a single
        // 3,024-byte one-line surface across all labels.
        let mut page = Page {
            frame,
            line: Frame::with_format(432, 56, PixelFormat::Mono1, 3024)
                .map_err(io::Error::other)?,
        };
        page.frame.clear();
        page.header(battery)?;
        for (i, name) in ["Brightness", "Warmth"].into_iter().enumerate() {
            page.level(ROWS[i], name, self.levels[i])?;
        }
        for (i, name) in ["Sleep", "Close"].into_iter().enumerate() {
            let rect = ROWS[SLEEP + i];
            page.outline(rect, 2);
            page.text(rect.0 + if i == 0 { 94 } else { 87 }, 562, 30, name, false)?;
        }
        page.disk(82, 562, 16, INK);
        page.disk(90, 555, 15, PAPER);
        for i in 0..22 {
            page.fill(Rect(295 + i, 551 + i, 3, 3), INK);
            page.fill(Rect(316 - i, 551 + i, 3, 3), INK);
        }
        let Rect(x, y, w, h) = ROWS[self.focus];
        // Focus inverts a heading, adjustment inverts the whole control.
        let height = if self.focus < SLEEP && !self.adjusting {
            60
        } else {
            h
        };
        for row in page.frame.rows_mut().skip(y).take(height) {
            for byte in &mut row[x / 8..(x + w) / 8] {
                *byte = !*byte;
            }
        }
        page.outline(ROWS[self.focus], 2);
        Ok(())
    }
}

struct Page<'a> {
    frame: &'a mut Frame,
    line: Frame,
}

impl Page<'_> {
    fn header(&mut self, battery: Option<(u8, bool)>) -> io::Result<()> {
        self.text(28, 48, 44, "Frontlight", false)?;
        // A pair of miniature faders echoes the two light controls.
        for (y, x) in [(40, 414), (60, 438)] {
            self.fill(Rect(392, y - 2, 60, 4), INK);
            self.disk(x, y, 8, INK);
            self.disk(x, y, 4, PAPER);
        }
        if let Some((level, charging)) = battery
            && level <= 100
        {
            self.outline(Rect(29, 95, 48, 25), 3);
            self.fill(Rect(77, 102, 5, 11), INK);
            self.fill(Rect(34, 100, 38 * usize::from(level) / 100, 15), INK);
            self.text(96, 107, 27, &format!("{level}%"), false)?;
            if charging {
                self.text(452, 107, 25, "Charging", true)?;
            }
            self.fill(Rect(24, 138, 432, 2), INK);
        } else {
            self.fill(Rect(24, 96, 432, 2), INK);
        }
        Ok(())
    }

    fn level(&mut self, rect: Rect, name: &str, value: u8) -> io::Result<()> {
        let top = rect.1;
        self.outline(rect, 2);
        self.text(43, top + 30, 32, name, false)?;
        self.text(437, top + 30, 32, &format!("{value}%"), true)?;
        let y = top + 108;
        for plus in [false, true] {
            let button = stepper(top, plus);
            self.outline(button, 2);
            self.fill(Rect(button.0 + 18, y - 1, 28, 3), INK);
            if plus {
                self.fill(Rect(button.0 + 31, y - 14, 3, 28), INK);
            }
        }
        let extent = TRACK_WIDTH * usize::from(value) / 100;
        self.fill(Rect(TRACK_START, y - 1, TRACK_WIDTH, 2), INK);
        self.fill(Rect(TRACK_START, y - 4, extent, 8), INK);
        for tick in 0..=4 {
            self.fill(
                Rect(TRACK_START + TRACK_WIDTH * tick / 4 - 1, y - 5, 2, 10),
                INK,
            );
        }
        self.disk(TRACK_START + extent, y, THUMB, INK);
        self.disk(TRACK_START + extent, y, THUMB / 2, PAPER);
        Ok(())
    }

    fn fill(&mut self, Rect(x, y, w, h): Rect, gray: u8) {
        for row in y..y + h {
            for column in x..x + w {
                self.frame.set_gray(column, row, gray);
            }
        }
    }

    fn outline(&mut self, Rect(x, y, w, h): Rect, stroke: usize) {
        for top in [y, y + h - stroke] {
            self.fill(Rect(x, top, w, stroke), INK);
        }
        for left in [x, x + w - stroke] {
            self.fill(Rect(left, y, stroke, h), INK);
        }
    }

    fn disk(&mut self, x: usize, y: usize, r: usize, gray: u8) {
        for row in y - r..=y + r {
            for column in x - r..=x + r {
                if row.abs_diff(y).pow(2) + column.abs_diff(x).pow(2) <= r * r {
                    self.frame.set_gray(column, row, gray);
                }
            }
        }
    }

    fn centered(&mut self, cx: usize, center: usize, size: u16, text: &str) -> io::Result<()> {
        let style = TextStyle {
            font_size: size,
            margin: 2,
            line_gap: 0,
        };
        let reader = TextReader::new(text, UI_FONT, &self.line, style).map_err(io::Error::other)?;
        if reader.page_text() != text {
            return Err(io::Error::other("X4 settings label too long"));
        }
        reader.render(&mut self.line);
        let top = center - usize::from(size) * 3 / 5 - 2;
        let stride = self.line.stride();
        let rows = self.line.pixels().chunks_exact(stride);
        let width = rows
            .clone()
            .filter_map(|row| {
                let b = row.iter().rposition(|&v| v != PAPER)?;
                Some(8 * (b + 1) - row[b].trailing_ones() as usize)
            })
            .max()
            .unwrap_or(0);
        let left = cx.saturating_sub((width + 2) / 2);
        for (dy, row) in rows.enumerate() {
            for (bx, &byte) in row.iter().enumerate() {
                let mut ink = !byte;
                while ink != 0 {
                    self.frame.set_gray(
                        left + 8 * bx + 7 - ink.trailing_zeros() as usize,
                        top + dy,
                        INK,
                    );
                    ink &= ink - 1;
                }
            }
        }
        Ok(())
    }

    fn text(
        &mut self,
        x: usize,
        center: usize,
        size: u16,
        text: &str,
        right: bool,
    ) -> io::Result<()> {
        let style = TextStyle {
            font_size: size,
            margin: 2,
            line_gap: 0,
        };
        let reader = TextReader::new(text, UI_FONT, &self.line, style).map_err(io::Error::other)?;
        if reader.page_text() != text {
            return Err(io::Error::other("X4 settings label too long"));
        }
        reader.render(&mut self.line);
        let top = center - usize::from(size) * 3 / 5 - 2;
        let stride = self.line.stride();
        let rows = self.line.pixels().chunks_exact(stride);
        let left = if right {
            let width = rows
                .clone()
                .filter_map(|row| {
                    let b = row.iter().rposition(|&v| v != PAPER)?;
                    Some(8 * (b + 1) - row[b].trailing_ones() as usize)
                })
                .max()
                .unwrap_or(0);
            x - width
        } else {
            x - 2
        };
        for (dy, row) in rows.enumerate() {
            for (bx, &byte) in row.iter().enumerate() {
                let mut ink = !byte;
                while ink != 0 {
                    self.frame.set_gray(
                        left + 8 * bx + 7 - ink.trailing_zeros() as usize,
                        top + dy,
                        INK,
                    );
                    ink &= ink - 1;
                }
            }
        }
        Ok(())
    }
}
