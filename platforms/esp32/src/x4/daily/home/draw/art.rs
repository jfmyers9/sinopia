//! A small monochrome landscape drawn directly into the jacket. It is a
//! decorative frame for the supplied title, independent of EPUB cover data.
use super::{BLACK, JACKET, Page, Rect, WHITE};
use sinopia_core::controls::bookshelf::ridge;
use std::io;

impl Page<'_> {
    pub(super) fn masthead(&mut self, battery: Option<u8>) -> io::Result<()> {
        sinopia_core::controls::bookshelf::book_icon(self.frame, 28, 33, 1);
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
        sinopia_core::controls::bookshelf::landscape(self.frame, 32, 132, 144, 224);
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
