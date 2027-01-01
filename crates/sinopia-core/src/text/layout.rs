//! Geometry shared by initial layout, restyling and cache lookups.
use super::{BookId, LayoutOptions, Metrics, ScaleFont, StyleFlags, TextError, Typeface};
use crate::IndentMode;

// A page can start in the middle of prose. Keep that separate from a
// paragraph boundary and from the first line of a new spine item.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Start {
    Chapter,
    Paragraph,
    Continuation,
}

impl Start {
    pub(super) fn at(chapter: bool, paragraph: bool) -> Self {
        if chapter {
            Self::Chapter
        } else if paragraph {
            Self::Paragraph
        } else {
            Self::Continuation
        }
    }
}

pub(super) fn geometry(
    panel: (usize, usize),
    margin: usize,
    footer: usize,
    options: LayoutOptions,
) -> (usize, usize) {
    let side = |value: Option<u16>| value.map_or(margin, usize::from);
    let width = panel
        .0
        .saturating_sub(side(options.left) + side(options.right));
    let height = panel
        .1
        .saturating_sub(side(options.top) + side(options.bottom).max(footer));
    (width, height)
}

pub(super) fn quote_indent(epub: bool, size: u16, width: usize) -> usize {
    if epub && width > 24 {
        (usize::from(size) * 3 / 4).max(8).min(width / 3)
    } else {
        0
    }
}

impl Metrics<'_> {
    pub(super) fn configure(&mut self, options: LayoutOptions) -> Result<(), TextError> {
        let (width, height) = geometry(self.panel, self.margin, self.bottom_inset, options);
        if width <= usize::from(options.indent)
            || (height.saturating_sub(self.first_inset) as f32) < self.font.height()
        {
            return Err(TextError::PageTooSmall);
        }
        self.options = options;
        self.width = width as f32;
        self.height = height;
        self.quote_indent = quote_indent(self.heading_font.is_some(), self.font_size, width);

        // Retain parsed faces, but recompute heading caps even when margins shrink.
        let resize = |heading: &mut Typeface<'_>, body: &Typeface<'_>| {
            heading.scale = (body.scale.y * 1.35).min(height as f32).into();
        };
        if let Some(heading) = self.heading_font.as_mut() {
            resize(heading, &self.font);
        }
        if let Some(s) = self.styled.as_mut() {
            for (heading, body) in [
                (&mut s.heading_italic, &s.italic),
                (&mut s.heading_bold, &s.bold),
                (&mut s.heading_bold_italic, &s.bold_italic),
            ] {
                if let (Some(heading), Some(body)) = (heading, body) {
                    resize(heading, body);
                }
            }
        }
        Ok(())
    }

    pub(super) fn left(&self) -> usize {
        self.options.left.map_or(self.margin, usize::from)
    }

    pub(super) fn top(&self) -> usize {
        self.options.top.map_or(self.margin, usize::from)
    }

    // CSS lengths arrive in px or sixteenths of the current em. Resolve
    // them here so reflow under another type size retains the original rule.
    fn pixels(&self, value: u8) -> usize {
        match value {
            0..=127 => usize::from(value),
            _ => (usize::from(value - 128) * usize::from(self.font_size) + 8) / 16,
        }
    }

    pub(super) fn first_indent(&self, flags: StyleFlags, chapter: bool) -> u16 {
        if self.options.indent != 0 || self.options.indent_mode == IndentMode::Fixed {
            return self.options.indent;
        }
        let auto = self.options.indent_mode == IndentMode::Auto;
        if auto && (chapter || flags.flush_start() || flags.scene_start()) {
            return 0;
        }
        // Omit the automatic indent beside a publisher's blank line.
        // A specific CSS indentation wins over this fallback.
        let em = usize::from(self.font_size);
        let publisher = !self.options.ignore_publisher_spacing;
        let indent = match flags.publisher_indent() {
            Some(value) if publisher => self.pixels(value),
            _ if auto && !(publisher && self.pixels(flags.space_before()) >= em) => em,
            _ => 0,
        };
        // A large publisher indent must still leave room for a word on a
        // narrow panel. User pixel settings are checked when applied.
        indent.min(self.width as usize / 3) as u16
    }

    pub(super) fn block_gap(&self, flags: StyleFlags, paragraph: bool, first: bool) -> usize {
        // A scene retains one extra em even when ordinary paragraphs
        // have a user gap. Authored spacing supplies a minimum, so a CSS
        // margin accompanying the same scene break is not counted twice.
        let mut gap = if paragraph && !first {
            usize::from(self.options.paragraph_gap)
        } else {
            0
        };
        if flags.scene_start() {
            gap += usize::from(self.font_size);
        }
        if !self.options.ignore_publisher_spacing {
            gap = gap.max(self.pixels(flags.space_before()));
        }
        gap
    }

    // Weight and justification leave indexed page boundaries unchanged.
    pub(super) fn index_key(&self) -> u64 {
        let mut options = self.options;
        options.bold = false;
        if options == LayoutOptions::default() {
            return self.layout_id;
        }
        let mut id = BookId(self.layout_id);
        id.feed(b"layout-options-v2");
        for value in [self.left(), self.top(), self.width as usize, self.height] {
            id.feed(&(value as u64).to_le_bytes());
        }
        id.feed(&options.paragraph_gap.to_le_bytes());
        id.feed(&options.indent.to_le_bytes());
        id.feed(&[
            options.indent_mode as u8,
            u8::from(options.ignore_publisher_spacing),
            u8::from(options.hyphenate),
        ]);
        if options.hyphenate {
            id.feed(b"liang-v1");
            id.feed(&[self.language as u8]);
        }
        id.0
    }
}
