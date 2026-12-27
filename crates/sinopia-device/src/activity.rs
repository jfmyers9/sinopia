//! A snapshot of the current book. Reuse one 2,352-byte mono strip for
//! every label and number, regardless of how long the book has been open.
pub mod calendar;
use crate::history::Activity;
pub use crate::history::saved_totals;
use sinopia_core::{Frame, PixelFormat, TextReader, TextStyle, View};
use sinopia_statistics::Totals;
use std::{io, ops::Range};

pub(super) fn draw(
    frame: &mut Frame,
    font: &[u8],
    book: &Totals,
    current: Activity,
    saved: bool,
) -> io::Result<()> {
    if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut page = Page {
        frame,
        font,
        strip: Frame::with_format(336, 56, PixelFormat::Mono1, 2352).map_err(io::Error::other)?,
    };
    page.frame.clear();
    page.text(54, 44, "Reading activity", 24..456, Align::Left)?;
    page.bar(24, 98, 432, 3);

    page.book(144);
    page.text(144, 36, "This book · All time", 78..456, Align::Left)?;
    // Missing or unreadable history is not evidence of zero past activity.
    let known = book.sessions > 0;
    page.metric(207, "Active time", known.then(|| duration(book.active_ms)))?;
    page.metric(262, "Page turns", known.then(|| book.turns.to_string()))?;
    page.metric(317, "Sessions", known.then(|| book.sessions.to_string()))?;
    page.bar(24, 364, 432, 1);

    page.clock(411);
    page.text(411, 36, "This session", 78..456, Align::Left)?;
    page.metric(474, "Active time", Some(duration(current.active_ms)))?;
    page.metric(529, "Page turns", Some(current.turns.to_string()))?;
    page.bar(24, 576, 432, 1);
    let status = if !known {
        "No saved activity available"
    } else if saved {
        "Activity saved on this device"
    } else {
        "Activity not saved"
    };
    page.text(628, 26, status, 24..456, Align::Center)?;

    for y in [692, 754] {
        page.bar(24, y, 432, 2);
    }
    for x in [24, 454] {
        page.bar(x, 692, 2, 64);
    }
    page.text(724, 35, "Back", 24..456, Align::Center)
}

pub fn duration(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0 if ms > 0 => "<1s".into(),
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}

struct Page<'a> {
    frame: &'a mut Frame,
    font: &'a [u8],
    strip: Frame,
}

enum Align {
    Left,
    Right,
    Center,
}

impl Page<'_> {
    fn metric(&mut self, cy: usize, name: &str, value: Option<String>) -> io::Result<()> {
        self.text(cy, 31, name, 24..196, Align::Left)?;
        let value = value.as_deref().unwrap_or("—");
        // Keep all digits, even for a saturated 64-bit session counter.
        let size = match value.len() {
            0..=11 => 38,
            12..=15 => 28,
            _ => 21,
        };
        self.text(cy, size, value, 212..456, Align::Right)
    }

    fn text(
        &mut self,
        cy: usize,
        size: u16,
        text: &str,
        area: Range<usize>,
        align: Align,
    ) -> io::Result<()> {
        let style = TextStyle {
            font_size: size,
            margin: 2,
            line_gap: 56,
        };
        let line =
            TextReader::new(text, self.font, &self.strip, style).map_err(io::Error::other)?;
        if line.page_text() != text {
            return Err(io::Error::other("Activity text wrapped"));
        }
        line.render(&mut self.strip);
        let rows = self.strip.pixels().chunks_exact(self.strip.stride());
        let (mut left, mut top) = (self.strip.width(), self.strip.height());
        let (mut right, mut bottom) = (0, 0);
        for (y, row) in rows.clone().enumerate() {
            for (i, &byte) in row.iter().enumerate() {
                if byte == 255 {
                    continue;
                }
                left = left.min(i * 8 + byte.leading_ones() as usize);
                right = right.max((i + 1) * 8 - byte.trailing_ones() as usize);
                top = top.min(y);
                bottom = y + 1;
            }
        }
        if left >= right || right - left > area.len() {
            return Err(io::Error::other("Activity text does not fit"));
        }
        let x = match align {
            Align::Left => area.start,
            Align::Right => area.end - (right - left),
            Align::Center => area.start + (area.len() - (right - left)) / 2,
        };
        let y = cy - (bottom - top) / 2;
        for (dy, row) in rows.enumerate().take(bottom).skip(top) {
            for (i, &byte) in row.iter().enumerate() {
                let mut ink = !byte;
                while ink != 0 {
                    let dx = i * 8 + 7 - ink.trailing_zeros() as usize;
                    self.frame.set_gray(x + dx - left, y + dy - top, 0);
                    ink &= ink - 1;
                }
            }
        }
        Ok(())
    }

    fn bar(&mut self, x: usize, y: usize, w: usize, h: usize) {
        for row in y..y + h {
            for col in x..x + w {
                self.frame.set_gray(col, row, 0);
            }
        }
    }

    fn book(&mut self, cy: usize) {
        self.bar(42, cy - 11, 3, 28);
        self.bar(24, cy - 17, 3, 28);
        self.bar(60, cy - 17, 3, 28);
        for i in 0..=18 {
            let rise = i * (36 - i) / 54;
            for x in [43 - i, 43 + i] {
                self.bar(x, cy - 11 - rise, 1, 3);
                self.bar(x, cy + 14 - rise, 1, 3);
            }
        }
    }

    fn clock(&mut self, cy: usize) {
        for x in 25usize..=61 {
            for y in cy - 18..=cy + 18 {
                let d = x.abs_diff(43).pow(2) + y.abs_diff(cy).pow(2);
                if (16 * 16..=18 * 18).contains(&d) {
                    self.frame.set_gray(x, y, 0);
                }
            }
        }
        self.bar(42, cy - 11, 3, 13);
        self.bar(42, cy - 1, 10, 3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_fonts::{SANS, SERIF};

    #[test]
    fn times_use_elapsed_units_even_across_days() {
        for (ms, expected) in [
            (0, "0s"),
            (1, "<1s"),
            (59_999, "59s"),
            (60_000, "1m 00s"),
            (3_599_999, "59m 59s"),
            (90_180_000, "25h 03m"),
            (u64::MAX, "5124095576030h 25m"),
        ] {
            assert_eq!(duration(ms), expected);
        }
    }

    #[test]
    fn both_fonts_fit_maxima_with_a_clear_gutter_and_exact_back_target() {
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let book = Totals {
            sessions: u32::MAX.into(),
            turns: u32::MAX.into(),
            active_ms: u64::MAX,
            undated_ms: u64::MAX,
            today_ms: None,
        };
        for font in [SERIF, SANS] {
            for turns in [99_999_999_999, 999_999_999_999_999, u64::MAX] {
                let current = Activity {
                    turns,
                    active_ms: u64::MAX,
                };
                draw(&mut frame, font, &book, current, true).unwrap();
                for cy in [207, 262, 317, 474, 529] {
                    let ink = |xs: Range<usize>| {
                        (cy - 22..cy + 22).any(|y| xs.clone().any(|x| frame.gray_at(x, y) == 0))
                    };
                    assert!(ink(24..196) && ink(212..456));
                    assert!(!ink(196..212));
                }
            }
            for x in 0..480 {
                for y in [692, 755] {
                    assert_eq!(frame.gray_at(x, y) == 0, (24..456).contains(&x));
                }
            }
            for y in 680..770 {
                for x in [24, 455] {
                    assert_eq!(frame.gray_at(x, y) == 0, (692..756).contains(&y));
                }
            }
            assert!((708..740).any(|y| (196..284).any(|x| frame.gray_at(x, y) == 0)));
        }
    }

    #[test]
    fn unsupported_screens_and_fonts_return_errors() {
        let tools = crate::Tools::new(None);
        for mut frame in [
            Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap(),
            Frame::new(480, 800, 384_000).unwrap(),
        ] {
            frame.set_gray(0, 0, 0);
            assert_eq!(
                tools.draw_activity(&mut frame, SERIF).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert_eq!(frame.gray_at(0, 0), 0);
        }
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        assert!(tools.draw_activity(&mut frame, b"bad font").is_err());
    }
}
