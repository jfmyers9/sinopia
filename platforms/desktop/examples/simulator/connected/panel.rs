//! BookOrbit menus on the simulated device panel. The caller supplies display
//! strings only, never credentials, transport errors or request URLs.
use sinopia_core::{Frame, PixelFormat, TextReader, TextStyle, View};
use std::io;

const FIELD_CHARS: usize = 256;

// Keep every field in its own cell. This also prevents direction overrides,
// invisible padding and line breaks in a catalog title impersonating actions.
fn clean(raw: &str) -> String {
    let mut chars = raw.chars();
    let mut text = String::new();
    let mut space = false;
    for c in chars.by_ref().take(FIELD_CHARS) {
        if c.is_whitespace()
            || c.is_control()
            || matches!(c,
                '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' |
                '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            )
        {
            space = !text.is_empty();
        } else {
            if space {
                text.push(' ');
                space = false;
            }
            text.push(c);
        }
    }
    if chars.next().is_some() || text.is_empty() {
        text.push('…');
    }
    text
}

// Use the shared text layout to measure and rasterize a bounded strip, so
// variable-width glyphs wrap identically to the offline reader. Keep the
// strip Gray8 so the same mask can serve both normal and highlighted text.
struct Label {
    image: Frame,
    clipped: bool,
}

impl Label {
    fn new(text: &str, width: usize, em: usize, lines: usize) -> io::Result<Self> {
        let height = (em * 6).div_ceil(5) * lines;
        let mut image =
            Frame::new(width as u16, height as u16, width * height).map_err(io::Error::other)?;
        let style = TextStyle {
            font_size: em as u16,
            margin: 0,
            line_gap: 0,
        };
        let mut reader =
            TextReader::new(text, sinopia_fonts::SANS, &image, style).map_err(io::Error::other)?;
        let clipped = reader.page_text().len() != text.len();
        if clipped {
            let mut prefix = reader.page_text().trim_end().to_owned();
            // Leave space for the ellipsis, including for unbroken headwords.
            loop {
                reader = TextReader::new(format!("{prefix}…"), sinopia_fonts::SANS, &image, style)
                    .map_err(io::Error::other)?;
                if reader.page_text().len() == prefix.len() + '…'.len_utf8()
                    || prefix.pop().is_none()
                {
                    break;
                }
            }
        }
        reader.render(&mut image);
        Ok(Self { image, clipped })
    }

    fn paint(&self, frame: &mut Frame, top: usize, height: usize, inverse: bool) {
        let left = (frame.width() - self.image.width()) / 2;
        let y0 = top + (height - self.image.height()) / 2;
        for y in 0..self.image.height() {
            for x in 0..self.image.width() {
                let mut gray = self.image.gray_at(x, y);
                if frame.format() == PixelFormat::Mono1 {
                    // Match the reader's 40% ink cutoff for sharp small text.
                    gray = if gray <= 153 { 0 } else { 255 };
                }
                frame.set_gray(left + x, y0 + y, if inverse { 255 - gray } else { gray });
            }
        }
    }
}

fn band(frame: &mut Frame, margin: usize, top: usize, height: usize) {
    for y in top..top + height {
        for x in margin..frame.width() - margin {
            frame.set_gray(x, y, 0);
        }
    }
}

/// Geometry from this render, after wrapping or clipping the details. All
/// rows have the same height, including titles that needed a second line.
pub(super) struct Layout {
    inset: usize,
    width: usize,
    height: usize,
    footer: usize,
    top: usize,
    row: usize,
    pub first: usize,
    pub visible: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Hit {
    Row(usize),
    Back,
}

impl Layout {
    pub fn tap(&self, x: u16, y: u16) -> Option<Hit> {
        let (x, y) = (usize::from(x), usize::from(y));
        if self.visible == 0 || !(self.inset..self.width - self.inset).contains(&x) {
            return None;
        }
        if (self.footer..self.height).contains(&y) {
            return Some(Hit::Back);
        }
        let offset = y.checked_sub(self.top)? / self.row;
        (offset < self.visible).then_some(Hit::Row(self.first + offset))
    }
}

pub fn draw(
    frame: &mut Frame,
    title: &str,
    details: &[String],
    items: &[String],
    selected: usize,
) -> io::Result<Layout> {
    let unit = frame.width().min(frame.height()) / 24;
    if unit < 20 || (!items.is_empty() && selected >= items.len()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid menu geometry or selection",
        ));
    }
    let width = frame.width() - 2 * unit;
    let footer = frame.height() - 2 * unit;
    let mut y = 3 * unit;
    let gap = if details.is_empty() { 0 } else { unit / 2 };
    let room = footer - y - gap;
    // Reserve the decision rows first. Keep the safe choice alongside the
    // alternatives even on the 800 × 480 landscape panel.
    let reserved = items.len().min(4);
    let dense = details.len() > (room - reserved * (5 * unit / 2)) / (3 * unit / 2);
    let (step, row) = if dense {
        (6 * unit / 5, 2 * unit)
    } else {
        (3 * unit / 2, 5 * unit / 2)
    };
    let slots = (room - reserved * row) / step;

    frame.clear();
    Label::new(&clean(title), width, 3 * unit / 2, 1)?.paint(frame, 0, 5 * unit / 2, false);
    band(frame, unit, 5 * unit / 2, (unit / 14).max(1));

    // A long first detail cannot crowd out later disabled-action notes.
    // On overflow show the context and tail with an explicit omission.
    let count = details.len().min(slots);
    let mut extra = slots - count;
    for i in 0..count {
        let text = if count == details.len() || i < 2 {
            clean(&details[i])
        } else if i == 2 {
            format!("… {} more lines …", details.len() - count + 1)
        } else {
            clean(&details[details.len() - (count - i)])
        };
        let em = unit.min(step * 3 / 4);
        let mut label = Label::new(&text, width, em, 1)?;
        let mut height = step;
        if label.clipped && extra > 0 {
            drop(label); // Keep at most one raster strip alive.
            label = Label::new(&text, width, em, 2)?;
            extra -= 1;
            height += step;
        }
        label.paint(frame, y, height, false);
        y += height;
    }
    y += gap;

    let rows = (footer - y) / row;
    let first = selected
        .saturating_sub(rows / 2)
        .min(items.len().saturating_sub(rows));
    let layout = Layout {
        inset: unit / 2,
        width: frame.width(),
        height: frame.height(),
        footer,
        top: y,
        row,
        first,
        visible: rows.min(items.len()),
    };
    for (offset, item) in items[first..].iter().take(layout.visible).enumerate() {
        let y = layout.top + offset * layout.row;
        let focused = first + offset == selected;
        if focused {
            band(frame, layout.inset, y, row);
        }
        let text = clean(item);
        let mut label = Label::new(&text, width, row / 2, 1)?;
        if label.clipped {
            drop(label);
            label = Label::new(&text, width, row * 2 / 5, 2)?;
        }
        label.paint(frame, y, row, focused);
    }
    band(frame, unit, footer, (unit / 14).max(1));
    let hint = match items.len() {
        0 => "Q  Quit".to_owned(),
        1 => "Back".to_owned(),
        count => format!("Back     ·     {} / {count}", selected + 1),
    };
    Label::new(&hint, width, unit * 9 / 10, 1)?.paint(frame, footer, unit * 2, false);
    Ok(layout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::PixelFormat::{self, Gray8, Mono1};

    const PROFILES: [(u16, u16, PixelFormat); 4] = [
        (480, 800, Mono1),
        (800, 480, Mono1),
        (1236, 1648, Gray8),
        (1264, 1680, Gray8),
    ];

    fn focus(frame: &Frame) -> std::ops::Range<usize> {
        // The highlighted row extends past the rules and text at both edges.
        let x = frame.width().min(frame.height()) / 32;
        let mut ink = (0..frame.height()).filter(|&y| frame.gray_at(x, y) == 0);
        let top = ink.next().expect("no focus band");
        let mut end = top + 1;
        for y in ink {
            assert_eq!(end, y, "multiple focus bands");
            end += 1;
        }
        assert!(
            (top..end).any(
                |y| (frame.width() / 12..frame.width() / 2).any(|x| frame.gray_at(x, y) == 255)
            ),
            "missing focused text"
        );
        top..end
    }

    #[test]
    fn review_actions_disabled_note_and_footer_remain_visible() {
        let mut details = [
            "The Tide Clock",
            "Local   35%   Chapter 1, byte 456",
            "Remote   54%   Chapter 2, byte 123",
            "Local passage   The harbor was quiet.",
            "Remote passage   A storm was coming.",
            "Both passages verified",
            "Remote event is older",
            "Push disabled until a device ID is set",
        ]
        .map(String::from);
        let items = [
            "Keep local position",
            "Use remote position",
            "Review verified passage",
        ]
        .map(String::from);
        for (width, height, format) in PROFILES {
            let mut frame = Frame::with_format(width, height, format, usize::MAX).unwrap();
            let original = frame.pixels().as_ptr();
            let mut previous = 0;
            for selected in 0..items.len() {
                let layout =
                    draw(&mut frame, "Review progress", &details, &items, selected).unwrap();
                let band = focus(&frame);
                // Use actual ink to probe both edges of the selected row.
                for y in [band.start, band.end - 1] {
                    assert_eq!(layout.tap(width / 2, y as u16), Some(Hit::Row(selected)));
                }
                assert_eq!(layout.tap(width / 2, height - 1), Some(Hit::Back));
                assert!(band.start >= previous);
                previous = band.end;
                let unit = frame.width().min(frame.height()) / 24;
                assert!(band.end <= frame.height() - 2 * unit);
                let has_text = |y| (unit..frame.width() - unit).any(|x| frame.gray_at(x, y) == 0);
                assert!((0..2 * unit).any(has_text));
                assert!((frame.height() - unit..frame.height()).any(has_text));
                assert_eq!(frame.pixels().as_ptr(), original);
            }
            let before = frame.pixels().to_vec();
            details[7] = "Push disabled without an event time".into();
            draw(&mut frame, "Review progress", &details, &items, 2).unwrap();
            assert!(frame.pixels() != before);
            details[7] = "Push disabled until a device ID is set".into();
        }
    }

    #[test]
    fn decision_labels_fit_in_full_on_the_narrowest_panel() {
        // The portrait row allows two lines at 20 px with a 20 px margin.
        for action in [
            "Keep local position",
            "Use remote position",
            "Send local progress to BookOrbit",
            "Undo and restore the previous local position",
            "Push disabled until a device ID is set",
            "Use disabled without a verified passage map",
        ] {
            assert!(!Label::new(action, 440, 20, 2).unwrap().clipped, "{action}");
        }
        assert!(Label::new(&"W".repeat(120), 440, 20, 2).unwrap().clipped);
    }

    #[test]
    fn long_catalog_scrolls_with_selection_and_excludes_offscreen_fields() {
        let mut items = vec!["Catalog title".to_string(); 2000];
        for (width, height, format) in PROFILES {
            let mut frame = Frame::with_format(width, height, format, usize::MAX).unwrap();
            let draw_at = |frame: &mut Frame, list: &[String], index| {
                draw(frame, "Browse", &[], list, index).unwrap();
                focus(frame)
            };
            let first = draw_at(&mut frame, &items, 0);
            let middle = draw_at(&mut frame, &items, 1000);
            let before = frame.pixels().to_vec();
            items[0] = "Hidden".into();
            assert_eq!(draw_at(&mut frame, &items, 1000), middle);
            assert!(frame.pixels() == before);
            items[1000] = "Selected title".into();
            assert_eq!(draw_at(&mut frame, &items, 1000), middle);
            assert!(frame.pixels() != before);
            let last = draw_at(&mut frame, &items, 1999);
            assert!(first.end <= middle.start && middle.end <= last.start);
            items[1000] = "Catalog title".into();
        }
    }

    #[test]
    fn hostile_fields_are_bounded_and_cannot_create_extra_rows() {
        assert_eq!(
            clean(" \tSea\r\n\u{202e}\u{2066}\u{feff}\x1b\u{009b}  café\u{2028} sky "),
            "Sea café sky"
        );
        assert_eq!(clean("\n\u{200b}\0"), "…");
        let long = "Ｗ".repeat(100_000);
        assert_eq!(clean(&long), format!("{}…", "Ｗ".repeat(FIELD_CHARS)));
        let items = [long.clone(), "Cancel".to_owned()];
        let mut details = vec!["context".into(); 200];
        details[0] = long.clone();
        for (width, height, format) in PROFILES {
            let mut frame = Frame::with_format(width, height, format, usize::MAX).unwrap();
            let measured = allocation_counter::measure(|| {
                let layout = draw(&mut frame, &long, &details, &items, 0).unwrap();
                let band = focus(&frame);
                assert_eq!(layout.tap(width / 2, (band.start - 1) as u16), None);
                assert_eq!(layout.tap(width / 2, band.start as u16), Some(Hit::Row(0)));
                assert_eq!(layout.tap(width / 2, band.end as u16), Some(Hit::Row(1)));
            });
            println!("{width} × {height} peak {} bytes", measured.bytes_max);
            assert_eq!(measured.bytes_current, 0);
            assert!(measured.bytes_max < 256 * 1024);
            let band = focus(&frame);
            let before = frame.pixels().to_vec();
            details[199] = "Use disabled. No verified mapping.".into();
            draw(&mut frame, &long, &details, &items, 0).unwrap();
            assert!(frame.pixels() != before);
            assert_eq!(band, focus(&frame));
            details[199] = "context".into();
        }
    }

    #[test]
    fn status_only_has_no_selected_row_and_invalid_selections_fail_closed() {
        let mut frame = Frame::with_format(480, 800, Mono1, 48_000).unwrap();
        let status = draw(
            &mut frame,
            "Connecting",
            &["Checking catalog…".into()],
            &[],
            0,
        )
        .unwrap();
        assert!(
            (0..800).all(|y| frame.gray_at(15, y) == 255 && status.tap(240, y as u16).is_none())
        );
        assert!(frame.pixels().contains(&0));
        assert!(draw(&mut frame, "Review", &[], &["Keep".into()], usize::MAX).is_err());
        let mut tiny = Frame::new(40, 40, 1600).unwrap();
        assert!(draw(&mut tiny, "Connect", &[], &[], 0).is_err());
    }

    #[test]
    fn wrapped_details_move_the_tap_targets_and_clipped_rows_share_the_band_height() {
        let mut frame = Frame::with_format(480, 800, Mono1, 48_000).unwrap();
        let items = ["Cancel".into(), "W".repeat(200)];
        let details = ["Only sign in to a server you trust. Passwords are not saved.".into()];
        let layout = draw(&mut frame, "Sign-in", &details, &items, 1).unwrap();
        assert_eq!(focus(&frame), 180..230);
        for y in 0..800 {
            let expected = match y {
                130..180 => Some(Hit::Row(0)),
                180..230 => Some(Hit::Row(1)),
                760..800 => Some(Hit::Back),
                _ => None,
            };
            for x in [10, 240, 469] {
                assert_eq!(layout.tap(x, y), expected, "at {x},{y}");
            }
            for x in [0, 9, 470, 480, u16::MAX] {
                assert_eq!(layout.tap(x, y), None);
            }
        }
        assert_eq!(layout.tap(240, 800), None);
    }
}
