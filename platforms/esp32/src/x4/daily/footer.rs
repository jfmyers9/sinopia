//! Compact portrait reading status bar: book progress bar, chapter page count,
//! whole-book percentage, and optional battery gauge. Drawn inside the bottom
//! inset reserved by TextReader so body lines never collide with it.
use alloc::format;
use sinopia_core::{Frame, PixelFormat, ReadingProgress, TextError, TextReader, TextStyle, View};

/// Minimum bottom margin (in physical pixels) reserved for the reading footer.
pub(crate) const BOTTOM_INSET: u16 = 54;

/// Bounded per-chapter pagination lookahead so normal chapters report an exact
/// page count without stalling on single-file books.
pub(crate) const CHAPTER_PAGE_LIMIT: usize = 64;

const INK: u8 = 0;
const PAPER: u8 = 255;
const TOP: usize = 752;
const LEFT: usize = 24;
const RIGHT: usize = 456;
const BAR_WIDTH: usize = RIGHT - LEFT;
const BAR_Y: usize = 758;
const TEXT_Y: usize = 779;

#[derive(Clone, Copy)]
enum Align {
    Left,
    Center,
    Right,
}

/// Stamp the reading footer into the bottom band of a 480 × 800 Mono1 page.
/// Safe to re-run in place when only battery status changes.
pub(crate) fn draw(
    frame: &mut Frame,
    reader: &TextReader<'_>,
    battery: Option<(u8, bool)>,
) -> Result<(), TextError> {
    draw_status(
        frame,
        reader.progress(),
        reader.estimated_chapter_percent(),
        battery,
    )?;
    if reader.chapter_count() > 1
        && let Some(current) = reader.chapter_index()
    {
        let mut previous = None;
        reader.chapter_boundaries(|index, permille| {
            let x = LEFT + (BAR_WIDTH * usize::from(permille) + 500) / 1000;
            let active = index == current || index == current + 1;
            // Thin out dense boundaries without hiding the active pair.
            if !active
                && (index == 0
                    || index == reader.chapter_count()
                    || previous.is_some_and(|p| x < p + 6))
            {
                return;
            }
            previous = Some(x);
            if active {
                fill(frame, x - 3, BAR_Y - 6, 6, 14, PAPER);
                fill(frame, x - 1, BAR_Y - 6, 3, 14, INK);
            } else {
                fill(frame, x - 1, BAR_Y - 3, 2, 9, INK);
            }
        });
    }
    Ok(())
}

fn draw_status(
    frame: &mut Frame,
    progress: ReadingProgress,
    estimate: Option<u8>,
    battery: Option<(u8, bool)>,
) -> Result<(), TextError> {
    if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
        return Err(TextError::PageTooSmall);
    }
    let mut strip = Frame::with_format(200, 28, PixelFormat::Mono1, 700)
        .map_err(|_| TextError::PageTooSmall)?;

    // Clear only the dedicated footer band so body text stays untouched.
    for row in frame.rows_mut().skip(TOP) {
        row.fill(PAPER);
    }

    // Distinguish the solid read portion from the stippled track on Mono1.
    let permille = usize::from(progress.book_permille.min(1000));
    for x in (LEFT..RIGHT).step_by(5) {
        fill(frame, x, BAR_Y - 1, 2, 4, INK);
    }
    if permille > 0 {
        let extent = ((BAR_WIDTH * permille + 500) / 1000).clamp(2, BAR_WIDTH);
        fill(frame, LEFT, BAR_Y - 1, extent, 4, INK);
    }

    // Left: chapter page count (exact once chapter pagination completes).
    let pages = match progress.chapter_pages {
        Some(total) => format!("{} / {}", progress.page, total),
        None if let Some(pct) = estimate => format!("p. {} · ~{pct}%", progress.page),
        None => format!("p. {}", progress.page),
    };
    stamp(frame, &mut strip, LEFT, TEXT_Y, 19, &pages, Align::Left)?;

    // Center: whole-book percentage.
    let percent = if permille == 1000 {
        100
    } else {
        ((permille + 5) / 10).min(99)
    };
    let pct = format!("{percent}%");
    stamp(frame, &mut strip, 240, TEXT_Y, 19, &pct, Align::Center)?;

    // Right: miniature battery indicator when a valid gauge reading is available.
    if let Some((level, charging)) = battery
        && level <= 100
    {
        let label = format!("{level}%");
        let bx = RIGHT - 24;
        let label_end = bx - if charging { 19 } else { 8 };
        stamp(
            frame,
            &mut strip,
            label_end,
            TEXT_Y,
            19,
            &label,
            Align::Right,
        )?;
        draw_battery(frame, bx, TEXT_Y - 8, level, charging);
    }
    Ok(())
}

fn draw_battery(frame: &mut Frame, x: usize, y: usize, level: u8, charging: bool) {
    // 22 × 12 body with 2 px stroke and 2 × 6 terminal nub on the right.
    fill(frame, x, y, 22, 2, INK);
    fill(frame, x, y + 10, 22, 2, INK);
    fill(frame, x, y, 2, 12, INK);
    fill(frame, x + 20, y, 2, 12, INK);
    fill(frame, x + 22, y + 3, 2, 6, INK);
    let inner = (16 * usize::from(level) + 50) / 100;
    if inner > 0 {
        fill(frame, x + 3, y + 3, inner, 6, INK);
    }
    if charging && x >= 11 {
        // Crisp 7 × 11 miniature lightning bolt to the left of the cell.
        let lx = x - 11;
        for (dx, dy, w, h) in [
            (3, 0, 2, 2),
            (2, 2, 2, 2),
            (1, 4, 5, 2),
            (3, 6, 2, 2),
            (2, 8, 2, 2),
            (1, 10, 2, 1),
        ] {
            fill(frame, lx + dx, y + dy, w, h, INK);
        }
    }
}

fn fill(frame: &mut Frame, x: usize, y: usize, w: usize, h: usize, gray: u8) {
    for row in y..y + h {
        for col in x..x + w {
            frame.set_gray(col, row, gray);
        }
    }
}

fn stamp(
    frame: &mut Frame,
    strip: &mut Frame,
    x: usize,
    cy: usize,
    size: u16,
    text: &str,
    align: Align,
) -> Result<usize, TextError> {
    let style = TextStyle {
        font_size: size,
        margin: 2,
        line_gap: 28,
    };
    let reader = TextReader::new(text, sinopia_fonts::SANS, strip, style)?;
    if !reader.is_last() {
        return Err(TextError::PageTooSmall);
    }
    reader.render(strip);
    let rows = strip.pixels().chunks_exact(strip.stride());
    let right = rows
        .clone()
        .filter_map(|row| {
            let i = row.iter().rposition(|&b| b != PAPER)?;
            Some((i + 1) * 8 - row[i].trailing_ones() as usize)
        })
        .max()
        .unwrap_or(0);
    let width = right.saturating_sub(2);
    let left = match align {
        Align::Left => x.saturating_sub(2),
        Align::Center => x.saturating_sub((right + 2) / 2),
        Align::Right => x.saturating_sub(right),
    };
    let top = cy.saturating_sub(usize::from(size) * 3 / 5 + 2);
    for (dy, row) in rows.enumerate() {
        for (i, &byte) in row.iter().enumerate() {
            let mut ink = !byte;
            while ink != 0 {
                let dx = 8 * i + 7 - ink.trailing_zeros() as usize;
                let px = left + dx;
                let py = top + dy;
                if px < frame.width() && py < frame.height() {
                    frame.set_gray(px, py, INK);
                }
                ink &= ink - 1;
            }
        }
    }
    Ok(width)
}

pub(super) fn picker(frame: &mut Frame, anchored: bool) -> Result<(), TextError> {
    let mut strip = Frame::with_format(256, 32, PixelFormat::Mono1, 1024)
        .map_err(|_| TextError::PageTooSmall)?;
    fill(frame, 0, 748, 480, 52, PAPER);
    let active = [
        (0, 86, "Cancel"),
        (90, 144, "Start"),
        (238, 144, "End"),
        (386, 94, "Save"),
    ];
    let idle = [(0, 86, "Cancel"), (90, 390, "Start selection")];
    for &(x, w, title) in if anchored { &active[..] } else { &idle[..] } {
        if anchored && (x == 90 || x == 238) {
            for n in 0..10 {
                for dy in [774 - n, 774 + n] {
                    fill(frame, x + 14 + n, dy, 3, 2, INK);
                    fill(frame, x + w - 16 - n, dy, 3, 2, INK);
                }
            }
        }
        for y in [748, 798] {
            fill(frame, x, y, w, 2, INK);
        }
        for left in [x, x + w - 2] {
            fill(frame, left, 748, 2, 52, INK);
        }
        stamp(frame, &mut strip, x + w / 2, 774, 23, title, Align::Center)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(f: &mut Frame, p: ReadingProgress, b: Option<(u8, bool)>) -> Result<(), TextError> {
        draw_status(f, p, None, b)
    }

    fn frame() -> Frame {
        Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap()
    }

    fn has_ink(frame: &Frame, x0: usize, x1: usize, y0: usize, y1: usize) -> bool {
        (y0..y1).any(|y| (x0..x1).any(|x| frame.gray_at(x, y) == INK))
    }

    #[test]
    fn footer_stays_below_reserved_band_and_renders_progress_and_battery() {
        let mut f = frame();
        let ptr = f.pixels().as_ptr();
        let p = ReadingProgress {
            page: 2,
            chapter_pages: Some(7),
            book_permille: 420,
        };
        draw(&mut f, p, None).unwrap();
        assert_eq!(f.pixels().as_ptr(), ptr);
        assert!(!has_ink(&f, 0, 480, 0, TOP));
        // Track spans the full bar in 2px dashes. Fill stops near 42%.
        assert_eq!(f.gray_at(LEFT + 100, BAR_Y - 1), INK);
        assert_eq!(f.gray_at(LEFT + 102, BAR_Y - 1), INK);
        assert_eq!(f.gray_at(RIGHT - 10, BAR_Y - 1), PAPER);
        assert_eq!(f.gray_at(RIGHT - 12, BAR_Y), INK);
        // Page count on left, percent in center, empty right without battery.
        assert!(has_ink(&f, LEFT, 120, 766, 794));
        assert!(has_ink(&f, 200, 280, 766, 794));
        assert!(!has_ink(&f, 360, RIGHT, 766, 794));

        // Invalid battery readings stay hidden.
        let without = f.pixels().to_vec();
        draw(&mut f, p, Some((101, true))).unwrap();
        assert_eq!(f.pixels(), without);

        // Valid battery renders on the right and distinguishes charging.
        draw(&mut f, p, Some((84, false))).unwrap();
        assert!(has_ink(&f, 360, RIGHT, 766, 794));
        let discharging = f.pixels().to_vec();
        draw(&mut f, p, Some((84, true))).unwrap();
        assert_ne!(f.pixels(), discharging);

        // Re-drawing without battery clears previous battery pixels completely.
        draw(&mut f, p, None).unwrap();
        assert_eq!(f.pixels(), without);

        // Unindexed chapter fallback and 100% fill work cleanly.
        draw(
            &mut f,
            ReadingProgress {
                page: 65,
                chapter_pages: None,
                book_permille: 1000,
            },
            Some((0, false)),
        )
        .unwrap();
        assert_eq!(f.gray_at(RIGHT - 1, BAR_Y - 1), INK);
        assert!(has_ink(&f, LEFT, 120, 766, 794));
    }
}
