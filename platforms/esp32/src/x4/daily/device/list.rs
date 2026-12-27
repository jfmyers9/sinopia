//! The global Settings list uses one geometry for touch and painting.
//! Only the controls available on the current host participate in key focus.
use super::{Frame, Item, Panel, Result};
use sinopia_core::{PixelFormat, controls::bookshelf::Labels};

const CENTERS: [usize; 9] = [126, 198, 270, 352, 424, 506, 578, 650, 722];

impl Panel {
    pub(super) fn list_tap(&self, x: u16, y: u16) -> Option<Item> {
        if (24..132).contains(&x) && (14..74).contains(&y) {
            return Some(Item::Back);
        }
        if !(24..456).contains(&x) {
            return None;
        }
        self.rows
            .iter()
            .enumerate()
            .find_map(|(i, row)| (CENTERS[i].abs_diff(usize::from(y)) < 36).then_some(row.0))
    }

    pub(super) fn draw_list(&self, frame: &mut Frame) -> Result<()> {
        if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
            return Err("Expected portrait X4 display".into());
        }
        let font = Labels::new(sinopia_fonts::SANS)?;
        let title = Labels::new(crate::x4::UI_FONT)?;
        frame.clear();
        title.line(frame, 44., "Settings", 138..342, 44, true);
        outline(frame, 24, 14, 108, 60);
        chevron(frame, 42, 44, false);
        font.line(frame, 26., "Home", 53..126, 44, true);
        if self.focus == self.rows.len() {
            invert(frame, 24, 132, 14, 60);
        }
        if let Some(level) = self.battery {
            font.line(frame, 22., &alloc::format!("{level}%"), 348..409, 44, true);
            outline(frame, 415, 34, 36, 20);
            fill(frame, 451, 40, 4, 8);
            fill(frame, 419, 38, 28 * usize::from(level) / 100, 12);
        }
        fill(frame, 24, 86, 432, 2);
        for (index, (item, value)) in self.rows.iter().enumerate() {
            let y = CENTERS[index];
            let name = match item {
                Item::Reading => "Reading defaults",
                Item::Library => "Library",
                Item::Dictionary => "Dictionaries",
                Item::Device => "Device & USB",
                Item::Zones => "Tap zones",
                Item::Light => "Frontlight",
                Item::Private => "Tailscale",
                Item::Networks => "Wi-Fi",
                Item::Account(false) => "KOReader Sync",
                Item::Account(true) => "OPDS catalog",
                _ => return Err("Unexpected settings entry".into()),
            };
            icon(frame, *item, y, &title);
            font.line(frame, 28., name, 76..286, y, false);
            font.line(frame, 23., value, 286..424, y, true);
            chevron(frame, 444, y, true);
            if index + 1 < self.rows.len() {
                fill(
                    frame,
                    24,
                    y + 36,
                    432,
                    if matches!(index, 2 | 4) { 2 } else { 1 },
                );
            }
            if self.focus == index {
                fill(frame, 12, y - 28, 5, 56);
            }
        }
        if let Some(note) = self.note {
            font.line(frame, 22., note, 24..456, 778, true);
        }
        Ok(())
    }
}

pub(in crate::x4::daily) fn invert(frame: &mut Frame, l: usize, r: usize, y: usize, h: usize) {
    for row in frame.rows_mut().skip(y).take(h) {
        for x in l..r {
            row[x / 8] ^= 0x80 >> (x % 8);
        }
    }
}

pub(in crate::x4::daily) fn fill(frame: &mut Frame, x: usize, y: usize, w: usize, h: usize) {
    for j in y..y + h {
        for i in x..x + w {
            frame.set_gray(i, j, 0);
        }
    }
}

pub(in crate::x4::daily) fn outline(frame: &mut Frame, x: usize, y: usize, w: usize, h: usize) {
    for i in [x, x + w - 2] {
        fill(frame, i, y, 2, h);
    }
    for j in [y, y + h - 2] {
        fill(frame, x, j, w, 2);
    }
}

pub(in crate::x4::daily) fn chevron(frame: &mut Frame, x: usize, y: usize, next: bool) {
    for i in 0..10 {
        for j in [y - 1 - i, y - 1 + i] {
            fill(frame, if next { x - i } else { x + i }, j, 3, 3);
        }
    }
}

fn circle(frame: &mut Frame, x: usize, y: usize, r: usize) {
    for j in y - r..=y + r {
        for i in x - r..=x + r {
            if ((r - 2) * (r - 2)..=r * r).contains(&(x.abs_diff(i).pow(2) + y.abs_diff(j).pow(2)))
            {
                frame.set_gray(i, j, 0);
            }
        }
    }
}

pub(super) fn icon(frame: &mut Frame, item: Item, y: usize, title: &Labels<'_>) {
    match item {
        Item::Diagnostics => {
            for (x, height) in [(30, 17), (41, 31), (52, 23)] {
                outline(frame, x, y + 15 - height, 8, height);
            }
        }
        Item::Reading => title.line(frame, 34., "Aa", 25..67, y, true),
        Item::Library => {
            for x in [30, 40] {
                outline(frame, x, y - 14, 8, 28);
            }
            for i in 0..28 {
                fill(frame, 50 + i / 4, y - 14 + i, 6, 1);
            }
        }
        Item::Dictionary => {
            outline(frame, 33, y - 15, 25, 30);
            fill(frame, 34, y + 7, 22, 2);
            title.line(frame, 21., "A", 35..56, y - 3, true);
        }
        Item::Device => {
            outline(frame, 35, y - 16, 22, 32);
            fill(frame, 43, y + 10, 6, 2);
        }
        Item::Zones => {
            outline(frame, 29, y - 12, 34, 24);
            for x in [39, 51] {
                fill(frame, x, y - 11, 2, 22);
            }
        }
        Item::SleepScreen => {
            use crate::x4::menu::draw::disk;
            disk(frame, 46, y, 16, 0);
            disk(frame, 53, y - 6, 14, 255);
        }
        Item::Light => {
            circle(frame, 46, y, 9);
            for offset in [10, 16] {
                for j in [y - offset, y + offset] {
                    if offset == 16 {
                        fill(frame, 45, j - 2, 3, 5);
                        fill(frame, 46 + j - y - 2, y - 1, 5, 3);
                    } else {
                        for x in [34, 55] {
                            fill(frame, x, j - 1, 4, 4);
                        }
                    }
                }
            }
        }
        Item::Networks => {
            for r in [7usize, 12, 17] {
                for x in 0..r {
                    let dy = (x * x) / (2 * r);
                    for i in [45 - x, 45 + x] {
                        fill(frame, i, y + 8 - r + dy, 3, 3);
                    }
                }
            }
            fill(frame, 44, y + 7, 5, 5);
        }
        Item::Private => {
            for x in [32, 43, 54] {
                for j in [y - 14, y - 3, y + 8] {
                    if j == y - 3 || (x == 43 && j > y) {
                        fill(frame, x, j, 7, 7);
                    } else {
                        outline(frame, x, j, 7, 7);
                    }
                }
            }
        }
        Item::Account(true) => {
            circle(frame, 46, y, 16);
            fill(frame, 31, y - 1, 31, 2);
            for i in 0..15 {
                let q = 7 - (i * i) / 30;
                for j in [y - i, y + i] {
                    for x in [45 - q, 45 + q] {
                        fill(frame, x, j, 2, 1);
                    }
                }
            }
        }
        Item::Account(false) => {
            for j in [y - 7, y + 7] {
                fill(frame, 30, j - 1, 32, 3);
            }
            chevron(frame, 59, y - 7, true);
            chevron(frame, 30, y + 7, false);
        }
        _ => {}
    }
}
