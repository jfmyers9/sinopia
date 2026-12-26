//! A small monochrome landscape drawn directly into the jacket. It is a
//! decorative frame for the supplied title, independent of EPUB cover data.
use super::{BLACK, JACKET, Page, Rect, WHITE};
use std::io;

impl Page<'_> {
    pub(super) fn masthead(&mut self, battery: Option<u8>) -> io::Result<()> {
        for i in 0..22 {
            let bend = (22 - i) * (22 - i) / 96;
            for x in [49 - i, 50 + i] {
                self.bar(x, 33 + bend, 1, 22, BLACK);
                self.bar(x, 58 + bend, 1, 3, BLACK);
            }
        }
        self.bar(48, 32, 3, 31, WHITE);
        self.label(158, 46, 40, "Sinopia", BLACK)?;
        if let Some(level) = battery {
            self.text(371, 46, 23, &alloc::format!("{level}%"))?;
            self.outline(Rect(412, 36, 38, 20));
            self.bar(450, 42, 4, 8, BLACK);
            self.bar(416, 40, 30 * usize::from(level) / 100, 12, BLACK);
        }
        self.bar(24, 82, 432, 2, BLACK);
        Ok(())
    }

    pub(super) fn tiles(&mut self, online: bool) -> io::Result<()> {
        let x = if online { 92 } else { 128 };
        self.outline(Rect(x - 22, 669, 11, 34));
        self.outline(Rect(x - 8, 665, 11, 38));
        self.bar(x - 22, 692, 11, 2, BLACK);
        for i in 0..34 {
            self.bar(x + 7 + i / 4, 669 + i, 9, 1, BLACK);
        }
        self.text(x, 733, 25, "Library")?;
        if online {
            self.disk(240, 684, 21, BLACK);
            self.disk(240, 684, 18, WHITE);
            for i in 0..=19 {
                let offset = 9 * (361 - i * i) / 361;
                for y in [684 - i, 684 + i] {
                    for left in [239 - offset, 239 + offset] {
                        self.bar(left, y, 3, 1, BLACK);
                    }
                }
            }
            for y in [677, 690] {
                self.bar(221, y, 39, 2, BLACK);
            }
            self.text(240, 733, 25, "Catalog")?;
        }
        let x = 480 - x;
        for (dot, y) in [(x - 9, 670), (x + 10, 684), (x - 4, 698)] {
            self.bar(x - 21, y - 1, 42, 3, BLACK);
            self.disk(dot, y, 6, BLACK);
            self.disk(dot, y, 3, WHITE);
        }
        self.text(x, 733, 25, "Settings")
    }

    // A small ink landscape in the same bounds as a real cover. No decoded
    // bitmap or additional temporary surface is needed for missing artwork.
    pub(super) fn fallback(&mut self) {
        self.bar(32, 132, 144, 224, BLACK);
        self.disk(105, 225, 42, WHITE);
        for x in 0..144 {
            let h = ridge(
                x * 387 / 143 + 55,
                &[0, 10, 6, 15, 22, 13, 31, 27, 16, 6, 9, 20, 12],
            );
            let y = 258 - h;
            self.bar(32 + x, y, 1, 304 - y, BLACK);
            for dy in 0..24 {
                if (x + dy) % 5 == 0 {
                    self.frame.set_gray(32 + x, y + dy, WHITE);
                }
            }
        }
        for x in [39, 167] {
            self.bar(x, 140, 2, 208, WHITE);
        }
        for y in [140, 346] {
            self.bar(39, y, 130, 2, WHITE);
        }
        for (x, y) in [(63, 176), (138, 184), (100, 162)] {
            self.bar(x - 4, y, 9, 1, WHITE);
            self.bar(x, y - 4, 1, 9, WHITE);
        }
    }

    pub(super) fn arrow(&mut self, x: usize, y: usize) {
        self.bar(x - 14, y - 1, 28, 3, BLACK);
        for i in 0..12 {
            self.bar(x + 12 - i, y - 2 + i, 4, 4, BLACK);
            self.bar(x + 12 - i, y - 2 - i, 4, 4, BLACK);
        }
    }

    pub(super) fn disk(&mut self, x: usize, y: usize, r: usize, color: u8) {
        for row in y - r..=y + r {
            for col in x - r..=x + r {
                if row.abs_diff(y).pow(2) + col.abs_diff(x).pow(2) <= r * r {
                    self.frame.set_gray(col, row, color);
                }
            }
        }
    }

    pub(super) fn jacket(&mut self) {
        let Rect(x, y, w, h) = JACKET;
        self.bar(x, y, w, h, BLACK);
        for left in [32, 46, 54, 443] {
            self.bar(left, 120, 1, 248, WHITE);
        }
        for top in [120, 367] {
            self.bar(54, top, 390, 1, WHITE);
        }
        for top in [140, 145, 342, 347] {
            self.bar(32, top, 15, 2, WHITE);
        }
        for left in [169, 263] {
            self.bar(left, 141, 66, 1, WHITE);
        }
        for i in 0..7 {
            self.bar(249 - i, 135 + i, 2 * i + 1, 1, WHITE);
            self.bar(249 - i, 147 - i, 2 * i + 1, 1, WHITE);
        }
        // Sun, distant mountains and a band of hatched foothills.
        self.disk(249, 309, 36, WHITE);
        for (x, y) in [(98, 274), (168, 285), (330, 280), (397, 274)] {
            self.bar(x - 4, y, 9, 1, WHITE);
            self.bar(x, y - 5, 1, 11, WHITE);
            self.bar(x - 1, y - 1, 3, 3, WHITE);
        }
        for x in 55..443 {
            let far = ridge(
                x,
                &[
                    309, 318, 295, 310, 286, 313, 324, 308, 293, 300, 279, 306, 299,
                ],
            );
            let near = ridge(
                x,
                &[
                    325, 317, 312, 327, 326, 338, 331, 323, 321, 316, 307, 320, 323,
                ],
            );
            let front = ridge(
                x,
                &[
                    333, 338, 355, 354, 361, 358, 364, 355, 343, 340, 336, 345, 335,
                ],
            );
            self.bar(x, far - 3, 1, 3, BLACK);
            self.bar(x, far, 1, 367 - far, WHITE);
            self.bar(x, near, 1, 367 - near, BLACK);
            for y in near + 3..front {
                if (x + y) % 4 != 0 {
                    self.frame.set_gray(x, y, WHITE);
                }
            }
        }
        for (x, h) in [
            (64, 61),
            (81, 68),
            (99, 48),
            (116, 32),
            (371, 36),
            (392, 54),
            (411, 40),
            (430, 63),
        ] {
            for i in 0..h {
                let width = (i % (h / 4) + i / 3) / 3;
                let left = (x - width).max(55);
                self.bar(left, 367 - h + i, (x + width).min(442) - left + 1, 1, BLACK);
            }
        }
    }
}

// Thirteen samples across the inside of the frame, interpolated in integers.
fn ridge(x: usize, heights: &[usize; 13]) -> usize {
    let step = (x - 55) * 12;
    let i = step / 388;
    let t = step % 388;
    (heights[i] * (388 - t) + heights[i + 1] * t) / 388
}
