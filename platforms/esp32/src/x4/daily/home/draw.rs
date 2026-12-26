use super::{Home, JACKET, Rect};
use crate::x4::UI_FONT;
use alloc::{
    format,
    string::{String, ToString},
};
use sinopia_core::{
    Frame, Input, PixelFormat, TextReader, TextStyle, View, controls::bookshelf::Labels,
};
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
    author: Option<&str>,
) -> io::Result<()> {
    // A single line of Mono1 text, shared by the jacket and all labels.
    let width = if home.has_book { 248 } else { 368 };
    let mut page = Page {
        frame,
        sans: Labels::new(sinopia_fonts::SANS).map_err(io::Error::other)?,
        strip: Frame::with_format(width, 64, PixelFormat::Mono1, 2944).map_err(io::Error::other)?,
    };
    page.frame.clear();
    page.masthead(home.battery)?;
    if home.has_book {
        let title = clean_title(title)?;
        let author = clean_text(author.unwrap_or_default())?;
        page.cover(home.cover.as_deref(), &title, &author)?;
        if let Some((chapter, permille)) = home.progress {
            if let Some(n) = chapter {
                page.text(263, 325, 21, &format!("Chapter {}", n + 1))?;
            }
            let value = usize::from(permille.min(1000));
            let percent = if value == 1000 {
                100
            } else {
                ((value + 5) / 10).min(99)
            };
            page.text(421, 325, 21, &format!("{percent}%"))?;
            for x in (204..452).step_by(4) {
                page.bar(x, 351, 2, 4, BLACK);
            }
            page.bar(204, 350, 248 * value / 1000, 6, BLACK);
        }
        page.totals(active_ms, turns)?;
        page.text(216, 438, 29, "Continue reading")?;
        page.arrow(376, 438);
    } else {
        page.jacket();
        page.label(249, 188, 31, "Welcome to", WHITE)?;
        page.label(249, 236, 48, "Sinopia", WHITE)?;
        page.text(240, 486, 30, "Open Library to begin")?;
    }
    page.tiles(home.online)?;
    for (i, &(area, action)) in home.targets().iter().enumerate().skip(home.first()) {
        if i == home.focus {
            page.invert(area);
        } else if action == super::Action::Statistics {
            for top in [area.1, area.1 + area.3 - 2] {
                page.bar(area.0, top, area.2, 2, BLACK);
            }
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
    let mut title = clean_text(title.unwrap_or_default())?;
    let key = match title.rsplit_once('.') {
        Some((base, ext)) if ext.eq_ignore_ascii_case("epub") => base,
        _ => title.as_str(),
    };
    if title.is_empty() || sinopia_core::BookId::from_key(key).is_some() {
        title.clear();
        title
            .try_reserve_exact("Current book".len())
            .map_err(io::Error::other)?;
        title.push_str("Current book");
    }
    Ok(title)
}

fn clean_text(text: &str) -> io::Result<String> {
    const LIMIT: usize = 96;
    if text.is_empty() {
        return Ok(String::new());
    }
    let mut result = String::new();
    result
        .try_reserve_exact(text.len().min(LIMIT * 4) + 3)
        .map_err(io::Error::other)?;
    let mut gap = false;
    let mut chars = text.chars();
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
    if !result.is_empty() && !chars.as_str().is_empty() {
        result.push('…');
    }
    Ok(result)
}

struct Page<'a> {
    frame: &'a mut Frame,
    strip: Frame,
    sans: Labels<'static>,
}

impl Page<'_> {
    fn cover(&mut self, cover: Option<&Frame>, title: &str, author: &str) -> io::Result<()> {
        // Preserve every supplied bit, even a white margin around a narrow
        // cover. Only the border and shadow are drawn outside the image.
        self.outline(Rect(30, 130, 148, 228));
        self.bar(178, 136, 4, 226, BLACK);
        self.bar(36, 358, 142, 4, BLACK);
        if let Some(cover) = cover {
            for (dst, src) in self
                .frame
                .rows_mut()
                .skip(132)
                .zip(cover.pixels().chunks_exact(cover.stride()))
            {
                dst[4..22].copy_from_slice(src);
            }
        } else {
            self.fallback();
        }
        self.text(326, 134, 21, "NOW READING")?;
        self.lines(title, 326, 211, &[40, 34, 28], BLACK)?;
        if !author.is_empty() {
            self.lines(author, 326, 283, &[22], BLACK)?;
        }
        Ok(())
    }

    fn totals(&mut self, active_ms: u64, turns: u64) -> io::Result<()> {
        let text = duration(active_ms);
        self.disk(50, 558, 15, BLACK);
        self.disk(50, 558, 12, WHITE);
        self.bar(49, 549, 3, 11, BLACK);
        for i in 0..6 {
            self.bar(50 + i, 557 + i, 3, 3, BLACK);
        }
        self.text(135, 558, if text.len() > 9 { 15 } else { 24 }, &text)?;
        let text = turns.to_string();
        for (i, h) in [10, 18, 26].into_iter().enumerate() {
            self.bar(208 + i * 10, 571 - h, 6, h, BLACK);
        }
        let label = if turns == 1 {
            "1 turn".into()
        } else if text.len() <= 6 {
            format!("{text} turns")
        } else {
            text
        };
        self.text(
            303,
            558,
            match label.len() {
                0..=10 => 23,
                11..=14 => 18,
                _ => 11,
            },
            &label,
        )?;
        self.text(402, 558, 22, "Stats")?;
        for i in 0..9 {
            for y in [558 - i, 558 + i] {
                self.bar(448 - i, y, 3, 3, BLACK);
            }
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

    // Try one large line, then progressively smaller multi-line settings.
    // The last size is also the maximum line count's ellipsized fallback.
    fn lines(
        &mut self,
        text: &str,
        cx: usize,
        cy: usize,
        sizes: &[u16],
        color: u8,
    ) -> io::Result<()> {
        for (i, &size) in sizes.iter().enumerate() {
            let mut reader = self.line(text, size)?;
            let count = match reader.index_more(i) {
                Some(n) => n,
                None if i + 1 == sizes.len() => sizes.len(),
                None => continue,
            };
            let gap = usize::from(size) + 5;
            let top = cy - gap * (count - 1) / 2;
            for row in 0..count {
                let y = top + row * gap;
                if row + 1 == count && !reader.is_last() {
                    // Leave room for the ellipsis at a grapheme boundary.
                    let last = self.line(&text[reader.page_range().start..], size + 6)?;
                    let prefix = last.page_text().trim_end();
                    let mut end = String::new();
                    end.try_reserve_exact(prefix.len() + '…'.len_utf8())
                        .map_err(io::Error::other)?;
                    end.push_str(prefix);
                    end.push('…');
                    self.label(cx, y, size, &end, color)?;
                } else {
                    self.label(cx, y, size, reader.page_text().trim_end(), color)?;
                }
                if row + 1 < count {
                    reader.handle(Input::Next);
                }
            }
            break;
        }
        Ok(())
    }

    fn text(&mut self, cx: usize, cy: usize, size: u16, text: &str) -> io::Result<()> {
        let width = cx.min(480 - cx);
        self.sans.line(
            self.frame,
            f32::from(size),
            text,
            cx - width..cx + width,
            cy,
            true,
        );
        Ok(())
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
