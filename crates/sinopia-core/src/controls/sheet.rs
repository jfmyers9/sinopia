//! High-density grayscale lists. Retain the same focus, row geometry and
//! command handling as the small display and keyboard variants.
use super::{Frame, TextError, bookshelf::Labels};
use crate::PixelFormat;

pub(super) fn fits(frame: &Frame) -> bool {
    frame.format() == PixelFormat::Gray8 && frame.width() >= 960 && frame.height() >= frame.width()
}

pub(super) fn draw(
    frame: &mut Frame,
    font: &[u8],
    title: &str,
    rows: &[&str],
    focus: usize,
    adjustments: usize,
    preview: Option<(&[u8], u16)>,
) -> Result<(), TextError> {
    let face = Labels::new(font)?;
    let u = crate::touch::list_unit(frame, rows.len());
    let cx = frame.width() / 2;
    let left = cx - 7 * u;
    let right = cx + 7 * u;
    let top = (frame.height() - (rows.len() * 2 + 4) * u) / 2;
    let bottom = top + (rows.len() * 2 + 4) * u;
    let pad = u / 2;
    let border = (u / 18).max(2);
    // Repainting the same popover must not progressively dim the page.
    for (y, row) in frame
        .rows_mut()
        .enumerate()
        .take(bottom + border)
        .skip(top - border)
    {
        row[left - pad - border..right + pad + border].fill(0);
        if (top..bottom).contains(&y) {
            row[left - pad..right + pad].fill(255);
        }
    }
    let px = u as f32;
    if let Some((bytes, size)) = preview
        && let Ok(sample) = Labels::new(bytes)
    {
        face.line(frame, px * 0.72, title, left..cx, top + u * 3 / 2, false);
        sample.line(
            frame,
            f32::from(size).min(1.6 * px),
            "Aa  Bb  Cc",
            cx..right,
            top + u * 3 / 2,
            true,
        );
    } else {
        face.line(frame, px * 0.87, title, left..right, top + u * 3 / 2, false);
    }
    for (i, text) in rows.iter().enumerate() {
        let y = top + (3 + 2 * i) * u;
        let cy = y + u;
        // Leave the entire focus band solid, including both side gutters.
        if i == 0 {
            for row in frame.rows_mut().skip(y - border).take(border) {
                row[left..right].fill(0);
            }
        } else if i != focus
            && i - 1 != focus
            && !(focus < adjustments && (i == adjustments || i == adjustments + 1))
        {
            for row in frame.rows_mut().skip(y).take(2) {
                row[left + 2 * u..right - 2 * u].fill(160);
            }
        }
        if i < adjustments {
            face.line(frame, px, "−", left..left + 2 * u, cy, true);
            face.line(frame, px, "+", right - 2 * u..right, cy, true);
            face.line(
                frame,
                px * 0.67,
                text,
                left + 2 * u..right - 2 * u,
                cy,
                true,
            );
        } else {
            face.line(
                frame,
                px * 0.74,
                text,
                left + u..right - u,
                cy,
                adjustments > 0,
            );
        }
        if i == focus || (i == adjustments && focus < adjustments) {
            for row in frame.rows_mut().skip(y).take(2 * u) {
                if i < adjustments {
                    for p in &mut row[left..left + 2 * u] {
                        *p = 255 - *p;
                    }
                    for p in &mut row[right - 2 * u..right] {
                        *p = 255 - *p;
                    }
                } else {
                    for p in &mut row[left..right] {
                        *p = 255 - *p;
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn rounded_progress_only_finishes_at_the_end() {
        use crate::controls::book_percent;
        assert_eq!(
            [0, 4, 5, 994, 995, 999, 1000, 1001].map(book_percent),
            [0, 0, 1, 99, 99, 99, 100, 100]
        );
    }
}
