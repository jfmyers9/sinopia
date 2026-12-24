use super::{Action, DISMISS, Target, UI_FONT};
use sinopia_core::{Frame, PixelFormat, TextReader, TextStyle, View};
use std::io;

const BLACK: u8 = 0;
const WHITE: u8 = 255;

pub(super) fn paint(frame: &mut Frame, targets: &[Target], focus: Target) -> io::Result<()> {
    // TextReader clears its destination. Reuse one 3,024-byte line buffer
    // for every caption instead of allocating another portrait frame.
    let mut page = Page {
        frame,
        strip: Frame::with_format(432, 56, PixelFormat::Mono1, 3024).map_err(io::Error::other)?,
    };
    page.frame.clear();
    page.text(26, 51, 44, "Reading menu")?;
    page.cross(
        DISMISS.x + DISMISS.width / 2,
        DISMISS.y + DISMISS.height / 2,
    );
    page.bar(24, 99, 432, 2);
    for &target in targets {
        page.control(target)?;
    }
    // Visual focus changes only the two targets involved in a move.
    for row in page.frame.rows_mut().skip(focus.y).take(focus.height) {
        for byte in &mut row[focus.x / 8..(focus.x + focus.width) / 8] {
            *byte = !*byte;
        }
    }
    page.text(49, 775, 22, "Page keys move focus · Hold Next to select")?;
    Ok(())
}

struct Page<'a> {
    frame: &'a mut Frame,
    strip: Frame,
}

impl Page<'_> {
    fn control(&mut self, target: Target) -> io::Result<()> {
        let Target {
            x,
            y,
            width,
            height,
            action,
        } = target;
        let cy = y + height / 2;
        let cx = x + 46;
        let (title, detail) = match action {
            Action::Home => {
                self.chevron(x + 26, cy, false);
                self.text(x + 49, cy, 30, "Home")?;
                if width < 432 {
                    self.bar(x + width + 7, y + 5, 2, height - 10);
                    return Ok(());
                }
                return self.text(x + 193, cy, 23, "Book · Stats · Settings");
            }
            Action::BookOrbit => {
                return self.text(x + 20, cy, 32, "BookOrbit");
            }
            Action::Library => {
                self.books(cx, cy);
                ("Library", "Browse your books")
            }
            Action::Typography => {
                self.text(cx - 25, cy, 41, "Aa")?;
                ("Text & layout", "Font, size, margins and spacing")
            }
            Action::Tools => {
                self.search(cx, cy);
                ("Reading tools", "Dictionary and statistics")
            }
            Action::Light => {
                self.sun(cx, cy);
                ("Frontlight & battery", "Page brightness and warmth")
            }
            Action::Sleep | Action::Close => {
                for top in [y, y + height - 2] {
                    self.bar(x, top, width, 2);
                }
                for left in [x, x + width - 2] {
                    self.bar(left, y, 2, height);
                }
                return if action == Action::Sleep {
                    self.disk(cx + 5, cy, 18, BLACK);
                    self.disk(cx + 13, cy - 7, 17, WHITE);
                    self.text(x + 85, cy, 32, "Sleep")
                } else {
                    self.text(x + 30, cy, 32, "Resume")?;
                    self.arrow(x + 161, cy, true);
                    Ok(())
                };
            }
            Action::None | Action::Redraw => unreachable!(),
        };
        self.text(x + 94, cy - 17, 34, title)?;
        self.text(x + 94, cy + 21, 22, detail)?;
        self.chevron(x + width - 22, cy, true);
        // A rule in the gutter stays visible with either neighbor selected.
        if action != Action::Light {
            self.bar(x, y + height + 5, width, 1);
        }
        Ok(())
    }

    fn books(&mut self, x: usize, y: usize) {
        self.bar(x - 21, y - 19, 10, 38);
        self.bar(x - 7, y - 23, 9, 42);
        for i in 0..36 {
            self.bar(x + 6 + i / 4, y - 17 + i, 8, 1);
        }
        self.bar(x - 24, y + 22, 50, 3);
    }

    fn search(&mut self, x: usize, y: usize) {
        self.disk(x - 6, y - 6, 17, BLACK);
        self.disk(x - 6, y - 6, 13, WHITE);
        for i in 0..16 {
            self.bar(x + 4 + i, y + 4 + i, 5, 5);
        }
    }

    fn sun(&mut self, x: usize, y: usize) {
        self.disk(x, y, 14, BLACK);
        self.disk(x, y, 10, WHITE);
        for offset in [0, 43] {
            self.bar(x - 25 + offset, y - 2, 8, 4);
            self.bar(x - 2, y - 25 + offset, 4, 8);
        }
        for i in 12..18 {
            for left in [x - i, x + i] {
                for top in [y - i, y + i] {
                    self.bar(left - 2, top - 2, 4, 4);
                }
            }
        }
    }

    fn cross(&mut self, x: usize, y: usize) {
        for i in 0..32 {
            self.bar(x - 18 + i, y - 18 + i, 5, 5);
            self.bar(x + 13 - i, y - 18 + i, 5, 5);
        }
    }

    fn arrow(&mut self, x: usize, y: usize, right: bool) {
        self.bar(x - 16, y - 1, 32, 3);
        self.chevron(if right { x + 16 } else { x - 16 }, y, right);
    }

    fn chevron(&mut self, x: usize, y: usize, right: bool) {
        for i in 0..12 {
            let left = if right { x - i } else { x + i };
            self.bar(left - 2, y - 2 + i, 4, 4);
            self.bar(left - 2, y - 2 - i, 4, 4);
        }
    }

    fn bar(&mut self, x: usize, y: usize, width: usize, height: usize) {
        for row in y..y + height {
            for column in x..x + width {
                self.frame.set_gray(column, row, BLACK);
            }
        }
    }

    fn disk(&mut self, x: usize, y: usize, radius: usize, color: u8) {
        for row in y - radius..=y + radius {
            for column in x - radius..=x + radius {
                if row.abs_diff(y).pow(2) + column.abs_diff(x).pow(2) <= radius * radius {
                    self.frame.set_gray(column, row, color);
                }
            }
        }
    }

    fn text(&mut self, x: usize, cy: usize, size: u16, text: &str) -> io::Result<()> {
        let style = TextStyle {
            font_size: size,
            margin: 2,
            line_gap: 0,
        };
        let reader =
            TextReader::new(text, UI_FONT, &self.strip, style).map_err(io::Error::other)?;
        if reader.page_text() != text {
            return Err(io::Error::other("Reading menu label overflow"));
        }
        reader.render(&mut self.strip);
        let top = cy - usize::from(size) * 3 / 5 - 2;
        for (dy, row) in self
            .strip
            .pixels()
            .chunks_exact(self.strip.stride())
            .enumerate()
        {
            for (bx, &byte) in row.iter().enumerate() {
                let mut ink = !byte;
                while ink != 0 {
                    let dx = 8 * bx + 7 - ink.trailing_zeros() as usize;
                    self.frame.set_gray(x - 2 + dx, top + dy, BLACK);
                    ink &= ink - 1;
                }
            }
        }
        Ok(())
    }
}
