//! Full text settings on the 480 × 800 monochrome reader. The draft,
//! navigation and reflow still belong to ReaderScreen.
use super::{Aa, Frame, TextError, TypeCatalog, TypeLabels, draw_line, invert_row};
use crate::{PixelFormat, text::line_len};
use ab_glyph::{Font, FontRef, ScaleFont};
use alloc::format;

pub(super) fn portrait(frame: &Frame) -> bool {
    (frame.width(), frame.height(), frame.format()) == (480, 800, PixelFormat::Mono1)
}

// Preserve the six row centres of the shared list. Only the two step
// buttons are live on a setting. A tap on its value never edits it.
const CENTRES: [usize; 6] = [304, 352, 400, 448, 496, 544];
const LEFT: usize = 56;
const RIGHT: usize = 424;
const STEP: usize = 104;
const HALF: usize = 21;

pub(super) fn row(x: u16, y: u16) -> Option<usize> {
    let (x, y) = (usize::from(x), usize::from(y));
    let index = CENTRES
        .iter()
        .position(|&cy| (cy - HALF..cy + HALF).contains(&y))?;
    ((LEFT..RIGHT).contains(&x) && (index >= 4 || !(LEFT + STEP..RIGHT - STEP).contains(&x)))
        .then_some(index)
}

fn outline(frame: &mut Frame, left: usize, right: usize, top: usize, bottom: usize) {
    for y in [top, top + 1, bottom - 2, bottom - 1] {
        for x in left..right {
            frame.set_gray(x, y, 0);
        }
    }
    for x in [left, left + 1, right - 2, right - 1] {
        for y in top..bottom {
            frame.set_gray(x, y, 0);
        }
    }
}

fn symbol(frame: &mut Frame, x: usize, y: usize, chevron: bool, right: bool) {
    if chevron {
        for i in 0..11 {
            let col = if right { x + 5 - i } else { x - 5 + i };
            for dx in col - 2..=col + 2 {
                frame.set_gray(dx, y - i, 0);
                frame.set_gray(dx, y + i, 0);
            }
        }
    } else {
        for i in 0..25 {
            for stroke in 0..3 {
                frame.set_gray(x - 12 + i, y - 1 + stroke, 0);
                if right {
                    frame.set_gray(x - 1 + stroke, y - 12 + i, 0);
                }
            }
        }
    }
}

// Fit ordinary values at their preferred size. Keep long catalog labels
// bounded even for zero-width characters and use the reader's grapheme wrap.
fn label(
    frame: &mut Frame,
    face: &FontRef<'_>,
    cx: usize,
    cy: usize,
    size: u16,
    width: usize,
    text: &str,
) {
    let short = &text[..text.floor_char_boundary(128)];
    for px in (21..=size).rev() {
        let font = face.clone().into_scaled(f32::from(px));
        let baseline = cy as f32 + font.ascent() - font.height() / 2.0;
        let fits = short.len() == text.len() && line_len(&font, short, width as f32) == short.len();
        if !fits && px > 21 {
            continue;
        }
        let ellipsis = if fits {
            0
        } else {
            (font.h_advance(font.glyph_id('…')) as usize).min(width)
        };
        let available = width - ellipsis;
        let part = if fits {
            short
        } else {
            short[..line_len(&font, short, available as f32)].trim_end()
        };
        let advance = part
            .chars()
            .map(|ch| font.h_advance(font.glyph_id(ch)))
            .sum::<f32>() as usize;
        let left = cx - (advance.min(available) + ellipsis) / 2;
        let end = left + advance.min(available);
        draw_line(
            frame,
            &font,
            left,
            baseline,
            part,
            Some(cx + width / 2 - ellipsis),
        );
        if !fits {
            draw_line(frame, &font, end, baseline, "…", Some(cx + width / 2));
        }
        break;
    }
}

pub(super) fn draw(
    frame: &mut Frame,
    font: &[u8],
    menu: &Aa,
    catalog: &dyn TypeCatalog,
    labels: TypeLabels<'_>,
) -> Result<(), TextError> {
    let face = FontRef::try_from_slice(font).map_err(|_| TextError::InvalidFont)?;
    // Keep the passage visible around the dialog, with a white gutter.
    // Byte-aligned Mono1 rows need no intermediate backing surface.
    for row in frame.rows_mut().skip(170).take(436) {
        row.fill(255);
    }
    outline(frame, 32, 448, 182, 594);
    let title = match menu.error {
        Some(TextError::InvalidFont) => "Font unavailable",
        Some(_) => "Text does not fit",
        None => "Text & layout",
    };
    label(frame, &face, 240, 219, 40, 368, title);
    let index = menu.draft.font;
    let name = catalog.font_name(index);
    label(frame, &face, 240, 257, 27, 360, name);
    let style = menu.draft.style;
    let settings = [
        format!("Size  {} px", style.font_size),
        format!(
            "Font  {} of {}",
            index.saturating_add(1),
            catalog.font_count()
        ),
        format!("Margins  {} px", style.margin),
        format!("Line gap  {} px", style.line_gap),
    ];
    for (i, cy) in CENTRES.into_iter().enumerate() {
        let focused = i == menu.focus;
        let button = |frame: &mut Frame, left: usize, width: usize| {
            if focused {
                invert_row(frame, left, left + width, cy - HALF, 2 * HALF);
            } else {
                outline(frame, left, left + width, cy - HALF, cy + HALF);
            }
        };
        if let Some(value) = settings.get(i) {
            label(
                frame,
                &face,
                240,
                cy,
                29,
                RIGHT - LEFT - 2 * STEP - 10,
                value,
            );
            for (left, right, hint) in [
                (LEFT, false, labels.smaller),
                (RIGHT - STEP, true, labels.larger),
            ] {
                let cx = left + STEP / 2;
                if i == 1 || matches!(hint, "" | "←" | "→" | "−" | "+") {
                    symbol(frame, cx, cy, i == 1, right);
                } else {
                    // Retain hardware hints supplied by button-only hosts.
                    label(frame, &face, cx, cy, 28, STEP - 8, hint);
                }
                button(frame, left, STEP);
            }
        } else {
            let caption = if i == 4 { labels.apply } else { labels.cancel };
            label(frame, &face, 240, cy, 30, RIGHT - LEFT - 20, caption);
            button(frame, LEFT, RIGHT - LEFT);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
