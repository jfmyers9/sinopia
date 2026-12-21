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
            0 => "Serif",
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
