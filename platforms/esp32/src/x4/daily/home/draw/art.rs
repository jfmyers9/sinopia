//! A small monochrome landscape drawn directly into the jacket. It is a
//! decorative frame for the supplied title, independent of EPUB cover data.
use super::{BLACK, JACKET, Page, Rect, WHITE};
use std::io;

impl Page<'_> {
    pub(super) fn masthead(&mut self) -> io::Result<()> {
        // Open book with a central fold and fanned pages.
        for i in 0..26 {
            let bend = (26 - i) * (26 - i) / 100;
            for x in [51 - i, 52 + i] {
                self.bar(x, 32 + bend, 1, 27, BLACK);
                self.bar(x, 62 + bend, 1, 3, BLACK);
            }
        }
        self.bar(50, 30, 3, 38, WHITE);
        self.text(165, 49, 43, "Sinopia")?;
        self.disk(350, 50, 14, BLACK);
        self.disk(356, 44, 13, WHITE);
        self.text(405, 50, 26, "Sleep")?;
        self.bar(24, 94, 432, 2, BLACK);
        Ok(())
    }

    pub(super) fn tiles(&mut self) -> io::Result<()> {
        for (x, y, w, h) in [(107, 607, 9, 30), (119, 603, 8, 34), (105, 640, 46, 3)] {
            self.bar(x, y, w, h, BLACK);
        }
        for i in 0..30 {
            self.bar(131 + i / 4, 607 + i, 8, 1, BLACK);
        }
        for (x, y) in [(343, 609), (362, 623), (348, 637)] {
            self.bar(331, y - 1, 42, 3, BLACK);
            self.disk(x, y, 6, BLACK);
            self.disk(x, y, 3, WHITE);
        }
        self.text(128, 665, 28, "Library")?;
        self.text(128, 693, 20, "Browse books")?;
        self.text(352, 665, 28, "Settings")?;
        self.text(352, 693, 19, "Frontlight & battery")
    }

    pub(super) fn arrow(&mut self, x: usize, y: usize) {
        self.bar(x - 14, y - 1, 28, 3, BLACK);
        for i in 0..12 {
            self.bar(x + 12 - i, y - 2 + i, 4, 4, BLACK);
            self.bar(x + 12 - i, y - 2 - i, 4, 4, BLACK);
        }
    }

    fn disk(&mut self, x: usize, y: usize, r: usize, color: u8) {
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
        for (x, y) in [(98, 267), (168, 285), (330, 280), (397, 261)] {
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
