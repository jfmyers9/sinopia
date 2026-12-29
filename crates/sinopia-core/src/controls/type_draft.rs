//! Staged typography in one coordinate system. Hosts own focus, geometry,
//! scope and persistence. Editing and preview never touch the live publication.
use super::{
    Frame, LayoutOptions, Mode, ReaderScreen, TextReader, TypeCatalog, TypeSettings, View,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypeDraft {
    pub settings: TypeSettings,
    pub layout: LayoutOptions,
    pub justified: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Size,
    Face,
    Margin,
    Gap,
    Left,
    Right,
    Top,
    Bottom,
    ParagraphGap,
    Indent,
    Weight,
    Hyphens,
    Alignment,
}

/// The same value may be presented as a stepper, paired buttons, or a
/// keyboard row. Keep inherited margins distinct from explicit pixel values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value {
    Pixels(u16),
    Inherited(u16),
    Font(usize),
    Choice(&'static str, &'static str, bool),
}

impl Field {
    pub const BASIC: [Self; 4] = [Self::Size, Self::Face, Self::Margin, Self::Gap];

    pub fn label(self) -> &'static str {
        use Field::*;
        match self {
            Size => "Font size",
            Face => "Typeface",
            Margin => "Margins",
            Gap => "Line gap",
            Left => "Left margin",
            Right => "Right margin",
            Top => "Top margin",
            Bottom => "Bottom margin",
            ParagraphGap => "Paragraph gap",
            Indent => "First-line indent",
            Weight => "Weight",
            Hyphens => "Hyphenation",
            Alignment => "Alignment",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Bounds {
    pub min_size: u16,
    pub max_size: u16,
    pub margin: u16,
    pub gap: u16,
    pub indent: u16,
}

impl Bounds {
    pub const UNBOUNDED: Self = Self {
        min_size: 1,
        max_size: u16::MAX,
        margin: u16::MAX,
        gap: u16::MAX,
        indent: u16::MAX,
    };
}

impl TypeDraft {
    pub fn value(self, field: Field) -> Value {
        use Field::*;
        use Value::*;
        let style = self.settings.style;
        let v = self.layout;
        let edge = |px: Option<u16>| px.map_or(Inherited(style.margin), Pixels);
        match field {
            Size => Pixels(style.font_size),
            Face => Font(self.settings.font),
            Margin => Pixels(style.margin),
            Gap => Pixels(style.line_gap),
            Left => edge(v.left),
            Right => edge(v.right),
            Top => edge(v.top),
            Bottom => edge(v.bottom),
            ParagraphGap => Pixels(v.paragraph_gap),
            Indent => Pixels(v.indent),
            Weight => Choice("Regular", "Bold", v.bold),
            Hyphens => Choice("Off", "Auto", v.hyphenate),
            Alignment => Choice("Left", "Justified", self.justified),
        }
    }

    /// Increase/decrease a value, or select the right/left option in a pair.
    pub fn adjust(
        &mut self,
        field: Field,
        right: bool,
        catalog: &dyn TypeCatalog,
        bounds: Bounds,
    ) -> bool {
        use Field::*;
        let before = *self;
        let step = |n: u16, max| {
            if right {
                n.saturating_add(1)
            } else {
                n.saturating_sub(1)
            }
            .min(max)
        };
        let TypeSettings { font, style } = &mut self.settings;
        let layout = &mut self.layout;
        match field {
            Size => {
                let size = step(style.font_size, bounds.max_size).max(bounds.min_size);
                *style = catalog.resized(*style, size);
            }
            Face => {
                let count = catalog.font_count();
                if count > 1 {
                    *font = if right {
                        font.saturating_add(1) % count
                    } else {
                        font.checked_sub(1).unwrap_or(count - 1)
                    };
                }
            }
            Margin => style.margin = step(style.margin, bounds.margin),
            Gap => style.line_gap = step(style.line_gap, bounds.gap),
            Alignment => self.justified = right,
            Left | Right | Top | Bottom => {
                let edge = match field {
                    Left => &mut layout.left,
                    Right => &mut layout.right,
                    Top => &mut layout.top,
                    _ => &mut layout.bottom,
                };
                // Stepping back to the common margin restores inheritance.
                let px = step(edge.unwrap_or(style.margin), bounds.margin);
                *edge = (px != style.margin).then_some(px);
            }
            ParagraphGap => layout.paragraph_gap = step(layout.paragraph_gap, bounds.gap),
            Indent => layout.indent = step(layout.indent, bounds.indent),
            Weight => layout.bold = right,
            Hyphens => layout.hyphenate = right,
        }
        *self != before
    }

    /// Render at most 2 KiB of borrowed text into the host's existing frame.
    /// The caller reserves space for controls with physical layout insets.
    pub fn preview(self, frame: &mut Frame, catalog: &dyn TypeCatalog, passage: &str) -> bool {
        const SAMPLE: &str = "The mist lifted over the bay. A single boat crossed the water, leaving a narrow trail of silver in its wake.\n\nFrom the far shore came the sound of a bell. A gull wheeled above the mast and turned toward the open sea.";
        let text = passage[..passage.floor_char_boundary(2048)].trim();
        let text = if text.is_empty() { SAMPLE } else { text };
        let Some(font) = catalog.font_bytes(self.settings.font) else {
            return false;
        };
        let Ok(mut reader) =
            TextReader::plain_with_layout(text, font, frame, self.settings.style, self.layout)
        else {
            return false;
        };
        reader.set_justified(self.justified);
        reader.render(frame);
        true
    }
}

impl ReaderScreen<'_> {
    pub fn type_catalog(&self) -> Option<&dyn TypeCatalog> {
        match self.mode {
            Mode::Full(catalog) => Some(catalog),
            Mode::SizeOnly(_) => None,
        }
    }

    /// Snapshot for native-resolution hosts. Scaled hosts keep logical
    /// settings and convert layout insets when painting or committing.
    pub fn type_draft(&self) -> TypeDraft {
        TypeDraft {
            settings: self.settings(),
            layout: self.reader().layout_options(),
            justified: self.reader().justified(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TextStyle;
    struct Fonts;

    impl TypeCatalog for Fonts {
        fn font_count(&self) -> usize {
            2
        }
        fn font_name(&self, _: usize) -> &str {
            ""
        }
        fn font_bytes(&self, _: usize) -> Option<&[u8]> {
            Some(include_bytes!(
                "../../tests/fixtures/LiberationSerif-Regular.ttf"
            ))
        }
        fn applied(&self, _: TypeSettings) {
            panic!("a draft cannot commit")
        }
    }

    #[test]
    fn preview_applies_explicit_edges_before_margin_validation() {
        let mut frame = Frame::new(200, 240, 48000).unwrap();
        let draft = TypeDraft {
            settings: TypeSettings {
                font: 0,
                style: TextStyle {
                    font_size: 20,
                    margin: 150,
                    line_gap: 3,
                },
            },
            layout: LayoutOptions {
                left: Some(10),
                right: Some(10),
                top: Some(10),
                bottom: Some(10),
                ..Default::default()
            },
            justified: false,
        };
        assert!(draft.preview(&mut frame, &Fonts, "Short sample."));
    }

    #[test]
    fn limits_choices_and_inherited_edges_are_shared() {
        use Field::*;
        let bounds = Bounds {
            min_size: 24,
            max_size: 25,
            margin: 31,
            gap: 6,
            indent: 1,
        };
        let mut draft = TypeDraft {
            settings: TypeSettings {
                font: 0,
                style: TextStyle::new(24),
            },
            layout: LayoutOptions::default(),
            justified: false,
        };
        assert!(!draft.adjust(Size, false, &Fonts, bounds));
        assert!(draft.adjust(Size, true, &Fonts, bounds));
        assert!(!draft.adjust(Size, true, &Fonts, bounds));
        assert!(!draft.adjust(Gap, true, &Fonts, bounds));
        for field in [Left, Right, Top, Bottom] {
            assert!(draft.adjust(field, true, &Fonts, bounds));
            assert_eq!(draft.value(field), Value::Pixels(31));
            assert!(!draft.adjust(field, true, &Fonts, bounds));
            assert!(draft.adjust(field, false, &Fonts, bounds));
            assert_eq!(draft.value(field), Value::Inherited(30));
        }
        draft.adjust(Margin, false, &Fonts, bounds);
        assert_eq!(draft.value(Right), Value::Inherited(29));
        for field in [Weight, Hyphens, Alignment] {
            assert!(draft.adjust(field, true, &Fonts, bounds));
            assert!(!draft.adjust(field, true, &Fonts, bounds));
            assert!(matches!(draft.value(field), Value::Choice(_, _, true)));
        }
        draft.adjust(Face, false, &Fonts, bounds);
        assert_eq!(draft.value(Face), Value::Font(1));
    }
}
