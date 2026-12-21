//! Two immutable faces. Construct a catalog with the host's primary font.
//! Saving belongs to the adapter after a successful display acknowledgement.
use sinopia_core::{
    TextStyle,
    controls::{TypeCatalog, TypeSettings},
};

mod records;
pub use records::{load, save};

pub const SANS: &[u8] =
    include_bytes!("../../../platforms/desktop/assets/fonts/LiberationSans-Regular.ttf");

pub struct Fonts<'a>(pub &'a [u8]);

impl TypeCatalog for Fonts<'_> {
    fn font_count(&self) -> usize {
        2
    }

    fn font_name(&self, index: usize) -> &str {
        match index {
            0 => "Liberation Serif",
            1 => "Liberation Sans",
            _ => "",
        }
    }

    fn font_bytes(&self, index: usize) -> Option<&[u8]> {
        match index {
            0 => Some(self.0),
            1 => Some(SANS),
            _ => None,
        }
    }

    fn resized(&self, style: TextStyle, font_size: u16) -> TextStyle {
        if style == TextStyle::new(style.font_size) {
            TextStyle::new(font_size)
        } else {
            TextStyle { font_size, ..style }
        }
    }

    fn applied(&self, _: TypeSettings) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::{
        Frame, PixelFormat, TextReader,
        controls::{Change, Command::*, ReaderScreen},
    };

    const SERIF: &[u8] =
        include_bytes!("../../../platforms/desktop/assets/fonts/LiberationSerif-Regular.ttf");

    #[test]
    fn cycling_fields_preserves_a_draft_and_never_lands_on_cancel() {
        let catalog = Fonts(SERIF);
        let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let initial = TypeSettings {
            font: 0,
            style: TextStyle::new(24),
        };
        let reader = TextReader::new("Two typefaces", SERIF, &frame, initial.style).unwrap();
        let mut screen = ReaderScreen::with_typography(reader, &catalog, initial);
        assert_eq!(screen.cycle_type_field(), Change::None);
        screen.handle(Menu, &frame).unwrap();
        // Changes in the menu must not reach the layout before Apply.
        screen.handle(Right, &frame).unwrap();
        let mut expected = TypeSettings {
            font: 0,
            style: TextStyle::new(25),
        };
        for row in [1, 2, 3, 0] {
            assert_eq!(screen.cycle_type_field(), Change::Redraw);
            assert_eq!(screen.menu_draft(), Some((expected, row)));
            if row == 1 {
                screen.handle(Right, &frame).unwrap();
                expected.font = 1;
            }
            assert_eq!(screen.settings(), initial);
            assert_eq!(screen.reader().font_size(), 24);
        }
        assert_eq!(screen.handle(Select, &frame), Ok(Change::Reflow));
        assert_eq!(screen.settings(), expected);
        assert_eq!(screen.reader().font_size(), 25);
        assert_eq!(screen.menu_draft(), None);
        assert_eq!(catalog.font_bytes(1), Some(SANS));
        assert_eq!(catalog.font_bytes(2), None);
    }

    #[test]
    fn resize_preserves_explicit_spacing_but_scales_legacy_defaults() {
        let catalog = Fonts(SERIF);
        let defaults = TextStyle::new(24);
        assert_eq!(catalog.resized(defaults, 28), TextStyle::new(28));
        for custom in [
            TextStyle {
                margin: 0,
                ..defaults
            },
            TextStyle {
                line_gap: 9,
                ..defaults
            },
        ] {
            assert_eq!(
                catalog.resized(custom, 28),
                TextStyle {
                    font_size: 28,
                    ..custom
                }
            );
        }
    }
}
