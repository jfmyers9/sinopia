use super::{Home, JACKET, Rect, TARGETS};
use crate::x4::UI_FONT;
use alloc::{
    format,
    string::{String, ToString},
};
use sinopia_core::{Frame, Input, PixelFormat, TextReader, TextStyle, View};
use std::io;

mod art;

const BLACK: u8 = 0;
const WHITE: u8 = 255;

pub(super) fn paint(
    home: &Home,
    frame: &mut Frame,
    title: Option<&str>,
    active_ms: u64,
    turns: u64,
) -> io::Result<()> {
    // A single line of Mono1 text, shared by the jacket and all labels.
    let mut page = Page {
        frame,
        strip: Frame::with_format(368, 64, PixelFormat::Mono1, 2944).map_err(io::Error::other)?,
    };
    page.frame.clear();
    page.masthead()?;
    page.jacket();
    if home.has_book {
        page.title(&clean_title(title)?)?;
        page.totals(active_ms, turns)?;
        page.text(222, 526, 32, "Continue reading")?;
        page.arrow(388, 526);
    } else {
        page.label(249, 188, 31, "Welcome to", WHITE)?;
        page.label(249, 236, 48, "Sinopia", WHITE)?;
        page.text(240, 437, 34, "Tap Library to begin")?;
        page.text(240, 492, 23, "To add books, copy EPUB files to")?;
        page.text(240, 524, 23, "the Books folder on your SD card.")?;
    }
    page.tiles()?;
    page.text(240, 757, 20, "Page keys move focus · Hold Next to select")?;
    for (i, &(area, _)) in TARGETS.iter().enumerate().skip(usize::from(!home.has_book)) {
        if i == home.focus {
            page.invert(area);
        } else {
            page.outline(area);
        }
    }
    Ok(())
}

fn duration(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0 if ms > 0 => "<1s".into(),
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}

// Never scan a whole title from the card. Bound even invisible input,
// collapse line breaks, and exclude bidirectional control overrides.
fn clean_title(title: Option<&str>) -> io::Result<String> {
    const LIMIT: usize = 96;
    let mut result = String::new();
    result
        .try_reserve_exact(LIMIT * 4 + 3)
        .map_err(io::Error::other)?;
    let mut gap = false;
    let mut chars = title.unwrap_or_default().chars();
    for c in chars.by_ref().take(LIMIT) {
        if c.is_whitespace() {
            gap = !result.is_empty();
        } else if !c.is_control()
            && !matches!(c,
            '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
        {
            if gap {
                result.push(' ');
            }
            gap = false;
            result.push(c);
        }
    }
    if result.is_empty() {
        result.push_str("Current book");
    } else if !chars.as_str().is_empty() {
        result.push('…');
    }
    Ok(result)
}

struct Page<'a> {
    frame: &'a mut Frame,
    strip: Frame,
}

impl Page<'_> {
    fn totals(&mut self, active_ms: u64, turns: u64) -> io::Result<()> {
        self.bar(239, 400, 2, 68, BLACK);
        for (cx, value, name) in [
            (132, duration(active_ms), "Reading time"),
            (348, turns.to_string(), "Page turns"),
        ] {
            // Preserve every digit, even for saturated counters.
            let px = match value.len() {
                0..=11 => 33,
                12..=15 => 25,
                _ => 19,
            };
            self.text(cx, 417, px, &value)?;
            self.text(cx, 454, 21, name)?;
        }
        Ok(())
    }

    fn line<'a>(&self, text: &'a str, size: u16) -> io::Result<TextReader<'a>> {
        // One line per page. All wrapping uses the reader's font metrics
        // and grapheme boundaries, even for titles without spaces.
        let style = TextStyle {
            font_size: size,
            margin: 3,
            line_gap: 64,
        };
        TextReader::new(text, UI_FONT, &self.strip, style).map_err(io::Error::other)
    }

    fn title(&mut self, title: &str) -> io::Result<()> {
        for (max, size) in [(1, 46), (2, 38), (3, 30)] {
            let mut reader = self.line(title, size)?;
            let mut lines = [""; 3];
            let mut count = 0;
            loop {
                lines[count] = title[reader.page_range()].trim_end();
                count += 1;
                if count == max || !reader.handle(Input::Next) {
                    break;
                }
            }
            let mut end = String::new();
            if !reader.is_last() {
                if max < 3 {
                    continue;
                }
                // Measure the last line slightly larger to leave room for
                // the ellipsis without splitting a multi-byte character.
                let last = self.line(&title[reader.page_range().start..], 35)?;
                let prefix = last.page_text().trim_end();
                end.try_reserve_exact(prefix.len() + '…'.len_utf8())
                    .map_err(io::Error::other)?;
                end.push_str(prefix);
                end.push('…');
                lines[2] = &end;
            }
            let gap = usize::from(size) + 5;
            let top = 209 - gap * (count - 1) / 2;
            for (i, line) in lines[..count].iter().enumerate() {
                self.label(249, top + gap * i, size, line, WHITE)?;
            }
            break;
        }
        Ok(())
    }

    fn text(&mut self, cx: usize, cy: usize, size: u16, text: &str) -> io::Result<()> {
        self.label(cx, cy, size, text, BLACK)
    }

    fn label(&mut self, cx: usize, cy: usize, size: u16, text: &str, color: u8) -> io::Result<()> {
        let reader = self.line(text, size)?;
        reader.render(&mut self.strip);
        let rows = self.strip.pixels().chunks_exact(self.strip.stride());
        let right = rows
            .clone()
            .filter_map(|row| {
                let i = row.iter().rposition(|&byte| byte != WHITE)?;
                Some((i + 1) * 8 - row[i].trailing_ones() as usize)
            })
            .max()
            .unwrap_or(0);
        let left = cx.saturating_sub((right + 3) / 2);
        let top = cy - usize::from(size) * 3 / 5 - 3;
        for (dy, row) in rows.enumerate() {
            for (i, &byte) in row.iter().enumerate() {
                let mut ink = !byte;
                while ink != 0 {
                    let dx = i * 8 + 7 - ink.trailing_zeros() as usize;
                    self.frame.set_gray(left + dx, top + dy, color);
                    ink &= ink - 1;
                }
            }
        }
        Ok(())
    }

    fn invert(&mut self, Rect(x, y, w, h): Rect) {
        for row in self.frame.rows_mut().skip(y).take(h) {
            for byte in &mut row[x / 8..(x + w) / 8] {
                *byte = !*byte;
            }
        }
    }

    fn outline(&mut self, Rect(x, y, w, h): Rect) {
        for left in [x, x + w - 2] {
            self.bar(left, y, 2, h, BLACK);
        }
        for top in [y, y + h - 2] {
            self.bar(x, top, w, 2, BLACK);
        }
    }

    fn bar(&mut self, x: usize, y: usize, w: usize, h: usize, color: u8) {
        for row in y..y + h {
            for col in x..x + w {
                self.frame.set_gray(col, row, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_time_uses_only_elapsed_units() {
        for (ms, text) in [
            (0, "0s"),
            (999, "<1s"),
            (59_999, "59s"),
            (60_000, "1m 00s"),
            (1_925_000, "32m 05s"),
            (3_600_001, "1h 00m"),
            (90_180_000, "25h 03m"),
        ] {
            assert_eq!(duration(ms), text);
        }
    }

    #[test]
    fn title_sanitization_never_scans_past_the_bounded_prefix() {
        assert_eq!(
            clean_title(Some("\tMarée\n  haute\u{202e} ")).unwrap(),
            "Marée haute"
        );
        assert_eq!(
            clean_title(Some(&(" ".repeat(96) + "ignored"))).unwrap(),
            "Current book"
        );
        assert_eq!(
            clean_title(Some(&"🌊".repeat(200))).unwrap(),
            "🌊".repeat(96) + "…"
        );
    }
}
