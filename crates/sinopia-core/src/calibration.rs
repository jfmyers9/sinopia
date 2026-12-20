//! Reusable hardware bring-up images. All coordinates are integer and no
//! additional buffers are allocated, including when switching cards.
use crate::{Frame, Input, View};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Card {
    #[default]
    Cover,
    Resolution,
}

impl View for Card {
    fn handle(&mut self, input: Input) -> bool {
        let next = match input {
            Input::Previous => Self::Cover,
            Input::Next => Self::Resolution,
        };
        let changed = *self != next;
        *self = next;
        changed
    }

    fn render(&self, frame: &mut Frame) {
        let (width, height) = (frame.width(), frame.height());
        let side = width.min(height);
        let (left, top) = ((width - side) / 2, (height - side) / 2);
        for y in 0..height {
            for x in 0..width {
                let gray = match self {
                    Self::Cover
                        if (left..left + side).contains(&x) && (top..top + side).contains(&y) =>
                    {
                        cover(
                            ((x - left) * 384 / side) as i32,
                            ((y - top) * 384 / side) as i32,
                        )
                    }
                    Self::Cover => 255,
                    Self::Resolution => resolution(x, y, width, height),
                };
                frame.set_gray(x, y, gray);
            }
        }
    }
}

// One-pixel perimeter, 16 tones, then vertical, horizontal and checker
// patterns at 1, 2, 4 and 8 physical pixels. A black corner marks top left.
fn resolution(x: usize, y: usize, width: usize, height: usize) -> u8 {
    if x == 0 || y == 0 || x == width - 1 || y == height - 1 {
        return 0;
    }
    let band = y * 4 / height;
    if band == 0 {
        return (x * 16 / width * 17) as u8;
    }
    let pitch = 1 << (x * 4 / width);
    let value = match band {
        1 => x / pitch,
        2 => y / pitch,
        _ => x / pitch + y / pitch,
    };
    if value % 2 == 0 { 0 } else { 255 }
}

// Fixed artwork in a 384-unit square. The wordmark is part of the image.
fn cover(x: i32, y: i32) -> u8 {
    const MARK: [[u8; 7]; 6] = [
        [30, 17, 17, 30, 20, 18, 17],
        [17, 17, 17, 17, 17, 17, 14],
        [15, 16, 16, 14, 1, 1, 30],
        [31, 4, 4, 4, 4, 4, 4],
        [16, 16, 16, 16, 16, 16, 31],
        [31, 16, 16, 30, 16, 16, 31],
    ];
    if (252..287).contains(&y) && (67..317).contains(&x) {
        let col = (x - 67) as usize / 5;
        if col % 9 < 5 && MARK[col / 9][(y - 252) as usize / 5] & (16 >> (col % 9)) != 0 {
            return 0;
        }
    }
    if (329..341).contains(&y) && (64..320).contains(&x) {
        return ((x - 64) / 16 * 17) as u8;
    }

    // A striped sun rising behind a fan of pages.
    let dx = (x - 192).abs();
    let dy = y - 126;
    let curve = (dx - 86) * (dx - 86) / 185;
    if dx <= 125 {
        for page in 0..7 {
            let edge = 117 + curve + page * 11 + (page - 6) * dx / 20;
            if dx <= 95 + 5 * page && y >= edge - 5 && y < edge + 4 {
                return if y < edge { 255 } else { 0 };
            }
        }
    }
    if dx * dx + dy * dy <= 84 * 84 && y < 112 + curve - 6 * dx / 20 && y % 8 < 5 {
        return 0;
    }
    255
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_edges_do_not_trigger_refresh() {
        let mut card = Card::default();
        assert!(!card.handle(Input::Previous));
        assert!(card.handle(Input::Next));
        assert!(!card.handle(Input::Next));
        assert!(card.handle(Input::Previous));
        assert_eq!(card, Card::Cover);
    }

    #[test]
    fn mono_preserves_binary_patterns_and_dithers_the_ramp() {
        let mut mono = Frame::with_format(67, 64, crate::PixelFormat::Mono1, 576).unwrap();
        let mut gray = Frame::new(67, 64, 67 * 64).unwrap();
        for card in [Card::Cover, Card::Resolution] {
            card.render(&mut mono);
            card.render(&mut gray);
            for y in 0..64 {
                for x in 0..67 {
                    let value = gray.gray_at(x, y);
                    if value == 0 || value == 255 {
                        assert_eq!(mono.gray_at(x, y), value);
                    }
                }
            }
        }
        // A middle gray step spans a complete 4 x 4 dither cell.
        let whites = (4..8)
            .map(|y| (34..38).filter(|&x| mono.gray_at(x, y) == 255).count())
            .sum::<usize>();
        assert_eq!(whites, 8);
    }

    #[test]
    fn patterns_preserve_pixel_pitch_and_tone_order() {
        let mut frame = Frame::new(64, 64, 4096).unwrap();
        Card::Resolution.render(&mut frame);
        let rows = frame.pixels().chunks_exact(frame.width());
        let row = |y| rows.clone().nth(y).unwrap();
        for step in 0..16 {
            assert_eq!(row(1)[step * 4 + 1], (step * 17) as u8);
        }
        assert_eq!(&row(16)[1..5], &[255, 0, 255, 0]);
        assert_eq!(&row(16)[16..20], &[0, 0, 255, 255]);
        assert_ne!(row(32)[1], row(33)[1]);
        assert_eq!(row(48)[1], row(49)[2]);
    }
}
