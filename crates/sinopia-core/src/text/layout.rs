//! Geometry shared by initial layout, restyling and cache lookups.
use super::{BookId, LayoutOptions, Metrics, ScaleFont, TextError, Typeface};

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

    // Weight and justification leave indexed page boundaries unchanged.
    pub(super) fn index_key(&self) -> u64 {
        let mut options = self.options;
        options.bold = false;
        if options == LayoutOptions::default() {
            return self.layout_id;
        }
        let mut id = BookId(self.layout_id);
        id.feed(b"layout-options-v1");
        for value in [self.left(), self.top(), self.width as usize, self.height] {
            id.feed(&(value as u64).to_le_bytes());
        }
        id.feed(&options.paragraph_gap.to_le_bytes());
        id.feed(&options.indent.to_le_bytes());
        id.feed(&[u8::from(options.hyphenate)]);
        if options.hyphenate {
            id.feed(b"liang-v1");
            id.feed(&[self.language as u8]);
        }
        id.0
    }
}
