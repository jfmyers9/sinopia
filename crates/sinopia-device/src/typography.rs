//! Built-in faces, the boot catalog and offline device font installation.
//! Saving belongs to the adapter after a successful display acknowledgement.
use sinopia_core::{
    EpubError, Frame, Publication, TextError, TextReader, TextStyle,
    controls::{ReaderScreen, TypeCatalog, TypeSettings},
};
use std::rc::Rc;

mod installed;
mod packed;
mod records;
pub use installed::{InstallError, face_id, install, install_live, installed};
pub use packed::PackedType;
pub use records::{load, load_draft, save, save_compact, save_draft};

pub const SANS: &[u8] = sinopia_fonts::SANS;

pub struct Fonts<'a>(pub &'a [u8]);

impl Fonts<'_> {
    /// Open the requested spine item before restoring the exact source byte.
    /// A layout from a larger screen may no longer fit. Keep the stored size
    /// if possible, then try the host default. Never retry an I/O error.
    pub fn open<'a>(
        &'a self,
        book: &Rc<Publication<'a>>,
        chapter: usize,
        frame: &Frame,
        saved: TypeSettings,
        default_size: u16,
    ) -> Result<ReaderScreen<'a>, EpubError> {
        self.open_with_inset(book, chapter, frame, saved, default_size, 0)
    }

    /// Open the requested spine item while reserving a minimum bottom inset
    /// for a host-drawn reading footer.
    pub fn open_with_inset<'a>(
        &'a self,
        book: &Rc<Publication<'a>>,
        chapter: usize,
        frame: &Frame,
        saved: TypeSettings,
        default_size: u16,
        bottom_inset: u16,
    ) -> Result<ReaderScreen<'a>, EpubError> {
        let layout = |settings: TypeSettings| {
            let font = self
                .font_bytes(settings.font)
                .ok_or(EpubError::Layout(TextError::InvalidFont))?;
            let reader = TextReader::from_publication_with_inset(
                book.clone(),
                chapter,
                font,
                frame,
                settings.style,
                bottom_inset,
            )?;
            Ok(ReaderScreen::with_typography(reader, self, settings))
        };
        let mut settings = saved;
        let mut result = layout(saved);
        for size in [saved.style.font_size, default_size] {
            let fallback = TypeSettings {
                font: 0,
                style: TextStyle::new(size),
            };
            if matches!(result, Err(EpubError::Layout(_))) && settings != fallback {
                settings = fallback;
                result = layout(settings);
            }
        }
        result
    }
}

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
        PixelFormat,
        controls::{Change, Command::*},
    };

    const SERIF: &[u8] = sinopia_fonts::SERIF;

    #[test]
    fn fallback_keeps_the_requested_chapter_and_uses_the_closest_fitting_style() {
        let fonts = Fonts(SERIF);
        let frame = Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap();
        let source = include_bytes!("../../../examples/the-tide-clock.epub");
        let book = Rc::new(Publication::open(&source[..]).unwrap());
        for (size, expected) in [(32, 32), (u16::MAX, 24)] {
            let saved = TypeSettings {
                font: 1,
                style: TextStyle {
                    font_size: size,
                    margin: 240,
                    line_gap: 8,
                },
            };
            let screen = fonts.open(&book, 1, &frame, saved, 24).unwrap();
            assert_eq!(screen.reader().chapter_index(), Some(1));
            assert_eq!(
                screen.settings(),
                TypeSettings {
                    font: 0,
                    style: TextStyle::new(expected)
                }
            );
        }
    }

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

    #[test]
    fn initial_layout_uses_the_saved_face_or_a_fitting_primary_layout() {
        use sinopia_core::View;
        let primary = SERIF;
        let fonts = Fonts(primary);
        let epub = || {
            Publication::open(&include_bytes!("../../../examples/the-tide-clock.epub")[..]).unwrap()
        };

        let mut actual = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let mut expected = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let saved = TypeSettings {
            font: 1,
            style: TextStyle {
                font_size: 30,
                margin: 47,
                line_gap: 10,
            },
        };
        let screen = fonts.open(&epub().into(), 0, &actual, saved, 24).unwrap();
        assert_eq!(screen.settings(), saved);
        screen.render(&mut actual, primary).unwrap();
        TextReader::from_publication(epub().into(), 0, SANS, &expected, saved.style)
            .unwrap()
            .render(&mut expected);
        assert!(actual.pixels() == expected.pixels());

        let invalid = TypeSettings { font: 99, ..saved };
        let screen = fonts.open(&epub().into(), 0, &actual, invalid, 24).unwrap();
        assert_eq!(
            screen.settings(),
            TypeSettings {
                font: 0,
                style: TextStyle::new(30)
            }
        );
    }
}
