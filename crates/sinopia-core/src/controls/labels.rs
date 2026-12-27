//! Single-line labels for host controls drawn into the shared frame.
use crate::{
    Frame,
    text::{draw_line, line_len},
};
use ab_glyph::{Font, FontRef, ScaleFont};

/// Return the UTF-8 byte count that fits a label without modifying the frame.
#[cfg(feature = "references")]
pub fn measure(font: &[u8], text: &str, size: usize, width: usize) -> usize {
    if size == 0 || width == 0 {
        return 0;
    }
    let Ok(face) = FontRef::try_from_slice(font) else {
        return 0;
    };
    line_len(&face.into_scaled(size as f32), text, width as f32)
}

/// Draw one line at the top-left corner (x, y), clipped before `right`.
/// Return the UTF-8 byte count consumed using the reader's normal wrapping
/// rules, including a clipped first grapheme on a very narrow line.
pub fn draw(
    frame: &mut Frame,
    font: &[u8],
    text: &str,
    x: usize,
    y: usize,
    size: usize,
    right: usize,
) -> usize {
    let edge = right.min(frame.width());
    if x >= edge || y >= frame.height() || size == 0 || size > frame.height() {
        return 0;
    }
    let Ok(face) = FontRef::try_from_slice(font) else {
        return 0;
    };
    let face = face.into_scaled(size as f32);
    let len = line_len(&face, text, (edge - x) as f32);
    draw_line(
        frame,
        &face,
        x,
        y as f32 + face.ascent(),
        &text[..len],
        Some(edge),
    );
    len
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PixelFormat;

    #[test]
    fn labels_clip_and_consume_only_one_grapheme_safe_line() {
        let font = include_bytes!("../../tests/fixtures/LiberationSerif-Regular.ttf");
        for format in [PixelFormat::Gray8, PixelFormat::Mono1] {
            let mut frame = Frame::with_format(120, 80, format, 9600).unwrap();
            frame.clear();
            assert_eq!(
                draw(&mut frame, font, "Été\nsuite", 8, 4, 18, 82),
                "Été\n".len()
            );
            assert_eq!(draw(&mut frame, font, "e\u{301}x", 8, 4, 18, 9), 3);
            assert_eq!(draw(&mut frame, b"", "bad", 8, 4, 18, 82), 0);
            assert_eq!(draw(&mut frame, font, "bad", 8, 4, 18, 8), 0);
            assert!(frame.pixels().iter().any(|byte| *byte != 255));
            for y in 0..frame.height() {
                assert!((82..frame.width()).all(|x| frame.gray_at(x, y) == 255));
            }
        }
    }
}
