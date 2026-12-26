//! Three columns by two rows, using the same five file slots and pager
//! as the list. One page of optional 4,032-byte jackets, including misses.
use super::{Browser, FONT, Shelf, WINDOW};
use alloc::vec::Vec;
use sinopia_core::{Frame, Input, PixelFormat, TextError, TextReader, TextStyle, View};
use std::path::Path;

#[derive(Default)]
pub(super) struct Grid(Vec<Option<Frame>>);

const PITCH: usize = 308;
const TOP: usize = 72;
const WIDTH: usize = 160;

impl Browser {
    pub(super) fn toggle_grid(&mut self) {
        if self.grid.take().is_none() {
            self.grid = Some(Grid::default());
            self.refresh_grid();
        }
    }

    pub(super) fn refresh_grid(&mut self) {
        if let (Some(grid), Some(shelf)) = (&mut self.grid, &self.shelf) {
            grid.load(shelf, crate::x4::daily::cover::thumbnail);
        }
    }
}

impl Grid {
    // Decode synchronously, never nested or at paint time. Release every
    // old image before calling the first decoder for the next page.
    #[inline(never)]
    pub(super) fn load(
        &mut self,
        shelf: &Shelf,
        mut thumbnail: impl FnMut(&Path) -> Option<Frame>,
    ) {
        self.0.clear();
        if self.0.try_reserve_exact(WINDOW).is_err() {
            return;
        }
        for book in shelf.books() {
            let cover = book
                .id
                .and_then(|_| thumbnail(&book.locations[0]))
                .filter(|f| (f.width(), f.height(), f.format()) == (144, 224, PixelFormat::Mono1));
            self.0.push(cover);
        }
    }

    pub(super) fn hit(x: u16, y: u16) -> Option<usize> {
        let (x, y) = (usize::from(x), usize::from(y).checked_sub(TOP)?);
        if x >= 480 || !(4..156).contains(&(x % WIDTH)) || y % PITCH >= 296 {
            return None;
        }
        let row = y / PITCH * 3 + x / WIDTH;
        (row < WINDOW).then_some(row)
    }

    pub(super) fn draw(
        &self,
        frame: &mut Frame,
        shelf: &Shelf,
        focus: usize,
    ) -> Result<(), TextError> {
        let mut strip = Frame::with_format(136, 36, PixelFormat::Mono1, 612)
            .map_err(|_| TextError::PageTooSmall)?;
        for (i, book) in shelf.books().iter().enumerate() {
            let x = i % 3 * WIDTH + 8;
            let y = i / 3 * PITCH + TOP + 8;
            let cover = self.0.get(i).and_then(Option::as_ref);
            let stroke = if i == focus { 4 } else { 1 };
            for line in 1..=stroke {
                for dx in x - line..x + 144 + line {
                    frame.set_gray(dx, y - line, 0);
                    frame.set_gray(dx, y + 223 + line, 0);
                }
                for dy in y..y + 224 {
                    frame.set_gray(x - line, dy, 0);
                    frame.set_gray(x + 143 + line, dy, 0);
                }
            }
            if let Some(cover) = cover {
                if frame.format() == PixelFormat::Mono1 {
                    for (dst, src) in frame
                        .rows_mut()
                        .skip(y)
                        .zip(cover.pixels().chunks_exact(cover.stride()))
                    {
                        dst[x / 8..x / 8 + 18].copy_from_slice(src);
                    }
                } else {
                    for dy in 0..224 {
                        for dx in 0..144 {
                            frame.set_gray(x + dx, y + dy, cover.gray_at(dx, dy));
                        }
                    }
                }
            } else {
                for dy in 0..224 {
                    for dx in 0..6 {
                        frame.set_gray(x + dx, y + dy, 0);
                    }
                }
                for dy in [30, 31, 192, 193] {
                    for dx in 29..121 {
                        frame.set_gray(x + dx, y + dy, 0);
                    }
                }
                lines(frame, &mut strip, x + 75, y + 112, &book.title, 24, 5)?;
            }
            // A shared jacket is common for copies. Use their filenames
            // instead of repeating the same caption on adjacent tiles.
            let duplicate = shelf
                .books()
                .iter()
                .enumerate()
                .any(|(j, b)| i != j && b.title == book.title);
            let caption = if book.id.is_none() {
                "Unavailable"
            } else if cover.is_some() && !duplicate {
                &book.title
            } else {
                book.locations[0]
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&book.title)
            };
            lines(frame, &mut strip, x + 72, y + 255, caption, 21, 2)?;
            if i == focus {
                for dy in y + 230..y + 282 {
                    for dx in x..x + 144 {
                        frame.set_gray(dx, dy, 255 - frame.gray_at(dx, dy));
                    }
                }
            }
        }
        Ok(())
    }
}

// One mono strip reused for every caption. Center only the rendered ink.
// TextReader wraps on the same grapheme boundaries as the book.
fn lines(
    frame: &mut Frame,
    strip: &mut Frame,
    cx: usize,
    cy: usize,
    text: &str,
    size: u16,
    max: usize,
) -> Result<(), TextError> {
    if text.trim().is_empty() {
        return Ok(());
    }
    let mut reader = TextReader::new(
        text,
        FONT,
        strip,
        TextStyle {
            font_size: size,
            margin: 2,
            line_gap: 64,
        },
    )?;
    let count = reader.index_more(max - 1).unwrap_or(max).clamp(1, max);
    let pitch = usize::from(size) + 4;
    let top = cy - count * pitch / 2;
    for line in 0..count {
        reader.render(strip);
        let rows = strip.pixels().chunks_exact(strip.stride());
        let right = rows
            .clone()
            .filter_map(|row| {
                let i = row.iter().rposition(|&byte| byte != 255)?;
                Some((i + 1) * 8 - row[i].trailing_ones() as usize)
            })
            .max()
            .unwrap_or(0);
        for (dy, row) in rows.enumerate() {
            for (i, &byte) in row.iter().enumerate() {
                let mut ink = !byte;
                while ink != 0 {
                    let dx = i * 8 + 7 - ink.trailing_zeros() as usize;
                    frame.set_gray(cx - (right + 2) / 2 + dx, top + line * pitch + dy, 0);
                    ink &= ink - 1;
                }
            }
        }
        if line + 1 < count {
            reader.handle(Input::Next);
        }
    }
    Ok(())
}
