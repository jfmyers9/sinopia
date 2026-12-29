//! Application controls above the page-only Input contract. Hosts map
//! physical buttons, provide a UI font and decide when to save and refresh.
use crate::{
    EpubError, Frame, Input, LayoutOptions, ReadingPosition, TextError, TextReader, TextStyle,
    View, text::draw_line,
};
use ab_glyph::{Font, FontRef, ScaleFont};
use alloc::{format, string::String};

pub mod bookshelf;
pub mod labels;
mod sheet;
pub mod type_draft;
mod typography;

/// Round the book estimate while reserving 100% for the actual end.
pub fn book_percent(permille: u16) -> u16 {
    if permille >= 1000 {
        100
    } else {
        ((permille + 5) / 10).min(99)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Menu,
    Up,
    Down,
    Left,
    Right,
    Select,
    Back,
    /// Direct page gestures never adjust a menu or turn through it.
    Turn(Input),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    None,
    Exit,
    Opened,
    Redraw,
    Closed,
    /// A new layout was committed and the menu closed.
    Reflow,
    /// Only a successful, deliberate page turn produces this result.
    Turned,
}

/// Host clock relative to a single open, including hidden/suspended time.
/// A menu hides the reading surface. Applying emits Reflow before Shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadingEvent {
    pub book: crate::BookId,
    pub position: ReadingPosition,
    pub elapsed: core::time::Duration,
    pub cause: Cause,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Open,
    Turn,
    Jump,
    Reflow,
    Hidden,
    Shown,
    Suspend,
    Resume,
    Close,
}

/// A font index is local to one host catalog, never a persistent identifier.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TypeSettings {
    pub font: usize,
    pub style: TextStyle,
}

/// A stable list for the lifetime of a reader. Hosts may load bytes lazily.
/// Only a deliberate Apply calls `applied`, even when no reflow was needed.
pub trait TypeCatalog {
    fn font_count(&self) -> usize;
    fn font_name(&self, index: usize) -> &str;
    fn font_bytes(&self, index: usize) -> Option<&[u8]>;
    fn applied(&self, settings: TypeSettings);

    /// Hosts that store logical margins and paragraph spacing can supply their
    /// physical values when display scale changes. Other hosts retain them.
    fn layout_at_scale(&self, _book: crate::BookId, _scale_percent: u16) -> Option<LayoutOptions> {
        None
    }

    /// Hosts with proportional defaults can keep them when resizing.
    fn resized(&self, style: TextStyle, font_size: u16) -> TextStyle {
        TextStyle { font_size, ..style }
    }

    /// Pass the identity from the screen that actually committed the draft.
    /// Global catalogs can keep handling Apply without tracking a current book.
    fn applied_to(&self, _book: crate::BookId, settings: TypeSettings) {
        self.applied(settings);
    }
}

/// Move within a visible list without wrapping or turning a page.
pub fn move_focus(focus: usize, count: usize, command: Command) -> usize {
    let last = count.saturating_sub(1);
    match command {
        Command::Up => focus.saturating_sub(1),
        Command::Down => focus.saturating_add(1),
        _ => focus,
    }
    .min(last)
}

#[derive(Clone, Copy)]
enum Mode<'a> {
    SizeOnly(&'a [u8]),
    Full(&'a dyn TypeCatalog),
}

impl<'a> Mode<'a> {
    fn font_bytes(self, index: usize) -> Option<&'a [u8]> {
        match self {
            Mode::SizeOnly(font) => Some(font),
            Mode::Full(catalog) => catalog.font_bytes(index),
        }
    }
}

struct Aa {
    draft: TypeSettings,
    focus: usize,
    touch_focus_changed: bool,
    error: Option<TextError>,
}

impl Aa {
    fn adjust(&mut self, mode: Mode<'_>, command: Command) -> bool {
        let right = command == Command::Right;
        use type_draft::{Bounds, Field, TypeDraft};
        let Some(&field) = Field::BASIC.get(self.focus) else {
            return false;
        };
        if let Mode::Full(catalog) = mode {
            let mut draft = TypeDraft {
                settings: self.draft,
                layout: LayoutOptions::default(),
                justified: false,
            };
            let changed = draft.adjust(field, right, catalog, Bounds::UNBOUNDED);
            self.draft = draft.settings;
            return changed;
        }
        if field != Field::Size {
            return false;
        }
        let before = self.draft.style;
        let size = before.font_size;
        let next = if right {
            size.saturating_add(1)
        } else {
            size.saturating_sub(1).max(1)
        };
        self.draft.style = TextStyle::new(next);
        self.draft.style != before
    }
}

/// Hosts can label the same controls with the gestures available on the device.
pub struct TypeLabels<'a> {
    pub smaller: &'a str,
    pub larger: &'a str,
    pub apply: &'a str,
    pub cancel: &'a str,
}

/// Scale logical typography pixels by a percentage (100 = 1.0x, 200 = 2.0x).
/// Keeps `font_size` at least 1 and saturates on `u16` overflow.
pub fn scale_style(style: TextStyle, scale_percent: u16) -> TextStyle {
    if scale_percent == 100 || scale_percent == 0 {
        return style;
    }
    let scale = |value: u16| -> u16 {
        let scaled = (u32::from(value) * u32::from(scale_percent) + 50) / 100;
        u16::try_from(scaled).unwrap_or(u16::MAX)
    };
    TextStyle {
        font_size: scale(style.font_size).max(1),
        margin: scale(style.margin),
        line_gap: scale(style.line_gap),
    }
}

pub struct ReaderScreen<'a> {
    reader: TextReader<'a>,
    mode: Mode<'a>,
    settings: TypeSettings,
    scale_percent: u16,
    // The visible page may begin before this byte after resume or reflow.
    anchor: ReadingPosition,
    menu: Option<Aa>,
    highlights: alloc::vec::Vec<(ReadingPosition, u64)>,
}

impl<'a> ReaderScreen<'a> {
    /// Supply the book font and TextStyle::new size used to open the reader.
    pub fn new(reader: TextReader<'a>, font: &'a [u8], size: u16) -> Self {
        Self {
            anchor: reader.position(),
            reader,
            mode: Mode::SizeOnly(font),
            settings: TypeSettings {
                font: 0,
                style: TextStyle::new(size),
            },
            scale_percent: 100,
            highlights: alloc::vec::Vec::new(),
            menu: None,
        }
    }

    /// Opt in to the full Aa menu using the settings used to lay out the book.
    pub fn with_typography(
        reader: TextReader<'a>,
        catalog: &'a dyn TypeCatalog,
        settings: TypeSettings,
    ) -> Self {
        Self::with_typography_scaled(reader, catalog, settings, 100)
    }

    /// Opt in to the full Aa menu with an initial display scale percentage.
    /// `settings` stays in logical pixels while `reader` is laid out at
    /// `scale_style(settings.style, scale_percent)`.
    pub fn with_typography_scaled(
        reader: TextReader<'a>,
        catalog: &'a dyn TypeCatalog,
        settings: TypeSettings,
        scale_percent: u16,
    ) -> Self {
        Self {
            anchor: reader.position(),
            reader,
            mode: Mode::Full(catalog),
            highlights: alloc::vec::Vec::new(),
            settings,
            scale_percent: if scale_percent == 0 {
                100
            } else {
                scale_percent
            },
            menu: None,
        }
    }

    /// The host supplies a bounded list of chapter-local ranges for this book.
    pub fn set_highlights(&mut self, ranges: alloc::vec::Vec<(ReadingPosition, u64)>) {
        self.discard_prerender();
        self.highlights = ranges;
    }

    pub fn settings(&self) -> TypeSettings {
        self.settings
    }

    pub fn scale_percent(&self) -> u16 {
        self.scale_percent
    }

    /// Reflow into a new viewport or display scale while preserving logical
    /// typography settings and the current reading anchor. On failure, keeps
    /// the previous layout and scale intact.
    pub fn resize(&mut self, frame: &Frame, scale_percent: u16) -> Result<bool, EpubError> {
        self.discard_prerender();
        let scale = if scale_percent == 0 {
            100
        } else {
            scale_percent
        };
        let bytes = self
            .mode
            .font_bytes(self.settings.font)
            .ok_or(EpubError::Layout(TextError::InvalidFont))?;
        let style = scale_style(self.settings.style, scale);
        let mut layout = self.reader.layout_options();
        if let Mode::Full(catalog) = self.mode
            && scale != self.scale_percent
            && let Some(scaled) = catalog.layout_at_scale(self.reader.book_id(), scale)
        {
            layout = scaled;
        }
        let reflowed = self
            .reader
            .try_relayout(bytes, Some(frame), style, layout, self.anchor)?;
        if reflowed {
            self.scale_percent = scale;
        }
        Ok(reflowed)
    }

    /// Apply the host's staged layout at the original reading anchor. The
    /// style is logical, while layout dimensions are physical panel pixels.
    /// Hosts own persistence and must wait for a successful commit.
    pub fn apply_layout(
        &mut self,
        settings: TypeSettings,
        layout: LayoutOptions,
        justified: bool,
    ) -> Result<bool, EpubError> {
        self.discard_prerender();
        if self.menu.is_some() {
            return Ok(false);
        }
        if settings != self.settings || layout != self.reader.layout_options() {
            let bytes = self
                .mode
                .font_bytes(settings.font)
                .ok_or(EpubError::Layout(TextError::InvalidFont))?;
            if !self.reader.try_relayout(
                bytes,
                None,
                scale_style(settings.style, self.scale_percent),
                layout,
                self.anchor,
            )? {
                return Ok(false);
            }
            self.settings = settings;
        }
        self.reader.set_justified(justified);
        Ok(true)
    }

    pub fn reader(&self) -> &TextReader<'a> {
        &self.reader
    }

    /// Apply paragraph alignment on the next redraw without changing the anchor.
    pub fn set_justified(&mut self, enabled: bool) {
        self.discard_prerender();
        self.reader.set_justified(enabled);
    }

    /// One idle slice for the next page of this streamed chapter. The host
    /// supplies a spare frame on first use. False means no more work here.
    pub fn prerender_next(&mut self, allocate: impl FnOnce() -> Option<Frame>) -> bool {
        !self.menu_open() && self.reader.prerender_next(&self.highlights, allocate)
    }

    /// True only for a fully painted next page.
    pub fn next_ready(&self) -> bool {
        self.reader.next_ready()
    }

    /// Release speculative storage before opening overlays or changing layout.
    pub fn discard_prerender(&mut self) {
        self.reader.discard_prerender();
    }

    /// After a Next, replace the body once. Draw live decorations afterwards.
    pub fn use_prerender(&mut self, frame: &mut Frame) -> bool {
        self.reader.use_prerender(frame)
    }

    /// One cancellable background step. The visible page and anchor stay put.
    pub fn index_chapter_idle(&mut self) -> Result<bool, crate::EpubError> {
        self.reader.index_chapter_idle()
    }

    /// Index at most the first `limit` pages of a streamed chapter for
    /// this layout. Redrawing a page must not extend that budget.
    pub fn index_chapter(&mut self, limit: usize) -> Option<usize> {
        let remaining = limit.saturating_sub(self.reader.indexed_pages());
        self.reader.index_more(remaining)
    }

    pub fn anchor(&self) -> ReadingPosition {
        self.anchor
    }

    pub fn size(&self) -> u16 {
        self.settings.style.font_size
    }

    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    pub fn menu_error(&self) -> Option<TextError> {
        self.menu.as_ref().and_then(|menu| menu.error)
    }

    /// Draft and row index for hosts that map limited physical controls.
    pub fn menu_draft(&self) -> Option<(TypeSettings, usize)> {
        self.menu.as_ref().map(|menu| (menu.draft, menu.focus))
    }

    /// Three-button hosts have separate apply/cancel gestures. Cycle only
    /// through the editable rows without mutating the draft.
    pub fn cycle_type_field(&mut self) -> Change {
        let (Some(menu), Mode::Full(_)) = (&mut self.menu, self.mode) else {
            return Change::None;
        };
        menu.focus = (menu.focus + 1) % 4;
        Change::Redraw
    }

    /// Pending value, separate from the applied size until reflow succeeds.
    pub fn menu_size(&self) -> Option<u16> {
        self.menu.as_ref().map(|menu| menu.draft.style.font_size)
    }

    pub fn restore(&mut self, position: ReadingPosition) -> Result<bool, EpubError> {
        self.discard_prerender();
        let restored = self.reader.try_restore_position(position)?;
        if restored {
            self.anchor = position;
        }
        Ok(restored)
    }

    /// Jump directly to a chapter by zero-based index, updating the anchor
    /// only when the visible passage changes.
    pub fn jump_to_chapter(&mut self, index: usize) -> Result<bool, EpubError> {
        self.discard_prerender();
        let moved = self.reader.go_to_chapter(index)?;
        if moved {
            self.anchor = self.reader.position();
        }
        Ok(moved)
    }

    /// Target the visible Aa row without intermediate redraws. Route the
    /// returned command through the host's usual save and presentation path.
    pub fn type_touch(&mut self, frame: &Frame, gesture: crate::touch::Gesture) -> Option<Command> {
        let crate::touch::Gesture::Tap(x, y) = gesture else {
            return None;
        };
        let fields = match self.mode {
            Mode::SizeOnly(_) => 1,
            Mode::Full(_) => 4,
        };
        let i = if fields == 4 && typography::portrait(frame) {
            typography::row(x, y)?
        } else {
            crate::touch::list_row(frame, fields + 2, x, y)?
        };
        self.type_row(i, usize::from(x) >= frame.width() / 2)
    }

    /// Hosts with custom geometry route their hit targets through Aa too.
    pub fn type_row(&mut self, i: usize, right: bool) -> Option<Command> {
        let menu = self.menu.as_mut()?;
        let fields = if matches!(self.mode, Mode::Full(_)) {
            4
        } else {
            1
        };
        if i > fields + 1 {
            return None;
        }
        menu.touch_focus_changed = menu.focus != i;
        menu.focus = i;
        Some(if i == fields + 1 {
            Command::Back
        } else if i == fields {
            Command::Select
        } else if !right {
            Command::Left
        } else {
            Command::Right
        })
    }

    pub fn handle(&mut self, command: Command, frame: &Frame) -> Result<Change, EpubError> {
        if self.menu_open() || !matches!(command, Command::Right | Command::Turn(Input::Next)) {
            self.discard_prerender();
        }
        let Some(menu) = &mut self.menu else {
            let input = match command {
                Command::Menu | Command::Select => {
                    self.menu = Some(Aa {
                        draft: self.settings,
                        focus: 0,
                        touch_focus_changed: false,
                        error: None,
                    });
                    return Ok(Change::Opened);
                }
                Command::Back => return Ok(Change::Exit),
                Command::Up | Command::Down => return Ok(Change::None),
                Command::Left => Input::Previous,
                Command::Right => Input::Next,
                Command::Turn(input) => input,
            };
            return if self.reader.try_turn(input)? {
                self.anchor = self.reader.position();
                Ok(Change::Turned)
            } else {
                Ok(Change::None)
            };
        };

        let focus_changed = core::mem::take(&mut menu.touch_focus_changed);
        let cancel = match self.mode {
            Mode::SizeOnly(_) => 2,
            Mode::Full(_) => 5,
        };
        match command {
            Command::Up | Command::Down => {
                let next = move_focus(menu.focus, cancel + 1, command);
                if next == menu.focus {
                    return Ok(Change::None);
                }
                menu.focus = next;
            }
            Command::Left | Command::Right => {
                if !menu.adjust(self.mode, command) {
                    // A tap on a clamped setting can still move the highlight.
                    return Ok(if focus_changed {
                        Change::Redraw
                    } else {
                        Change::None
                    });
                }
                menu.error = None;
            }
            Command::Select if menu.focus != cancel => {
                let draft = menu.draft;
                let changed = draft != self.settings;
                if changed {
                    let style = scale_style(draft.style, self.scale_percent);
                    let result = self
                        .mode
                        .font_bytes(draft.font)
                        .ok_or(EpubError::Layout(TextError::InvalidFont))
                        .and_then(|bytes| self.reader.try_reflow(bytes, frame, style, self.anchor));
                    match result {
                        Ok(true) => self.settings = draft,
                        Ok(false) => return Ok(Change::None),
                        Err(EpubError::Layout(error)) if matches!(self.mode, Mode::Full(_)) => {
                            menu.error = Some(error);
                            return Ok(Change::Redraw);
                        }
                        Err(error) => return Err(error),
                    }
                }
                if let Mode::Full(catalog) = self.mode {
                    catalog.applied_to(self.reader.book_id(), draft);
                }
                self.menu = None;
                return Ok(if changed {
                    Change::Reflow
                } else {
                    Change::Closed
                });
            }
            Command::Select | Command::Back | Command::Menu => {
                self.menu = None;
                return Ok(Change::Closed);
            }
            Command::Turn(_) => return Ok(Change::None),
        }
        Ok(Change::Redraw)
    }

    pub fn render(&self, frame: &mut Frame, ui_font: &[u8]) -> Result<(), TextError> {
        self.render_with_labels(
            frame,
            ui_font,
            TypeLabels {
                smaller: "←",
                larger: "→",
                apply: "Apply",
                cancel: "Cancel",
            },
        )
    }

    /// Draw a reading page with transient, chapter-local link ranges.
    /// Keep persistent marks and transient selection independent of links.
    #[cfg(feature = "references")]
    pub fn render_references(&self, frame: &mut Frame, links: &[(ReadingPosition, u64)]) {
        let mut ranges = crate::selection::visible(&self.reader, &self.highlights);
        let visible = crate::selection::visible(&self.reader, links);
        if ranges.try_reserve(visible.len()).is_ok() {
            ranges.extend(visible);
        }
        self.reader.render_highlights(frame, &ranges);
    }

    pub fn render_with_labels(
        &self,
        frame: &mut Frame,
        ui_font: &[u8],
        labels: TypeLabels<'_>,
    ) -> Result<(), TextError> {
        if self.highlights.is_empty() {
            self.reader.render(frame);
        } else {
            let ranges = crate::selection::visible(&self.reader, &self.highlights);
            self.reader.render_highlights(frame, &ranges);
        }
        if let Some(menu) = &self.menu {
            let style = menu.draft.style;
            if let Mode::Full(catalog) = self.mode {
                if typography::portrait(frame) {
                    return typography::draw(frame, ui_font, menu, catalog, labels);
                }
                let title = match menu.error {
                    Some(TextError::InvalidFont) => String::from("Font unavailable"),
                    Some(_) => String::from("Text does not fit"),
                    None if (labels.smaller.is_empty() && labels.larger.is_empty())
                        || (labels.smaller == "−" && labels.larger == "+") =>
                    {
                        String::from("Aa    Typography")
                    }
                    None => format!("Aa    Typography     {}  {}", labels.smaller, labels.larger),
                };
                let index = menu.draft.font;
                let name = catalog.font_name(index);
                if sheet::fits(frame) {
                    let size = format!("Size    {} px", style.font_size);
                    let margin = format!("Margins    {} px", style.margin);
                    let gap = format!("Line gap    {} px", style.line_gap);
                    let heading = if menu.error.is_none() {
                        "Typography"
                    } else {
                        &title
                    };
                    return sheet::draw(
                        frame,
                        ui_font,
                        heading,
                        &[&size, name, &margin, &gap, labels.apply, labels.cancel],
                        menu.focus,
                        4,
                        catalog
                            .font_bytes(index)
                            .map(|bytes| (bytes, scale_style(style, self.scale_percent).font_size)),
                    );
                }
                let mut short: String = name.chars().take(16).collect();
                if short.len() < name.len() {
                    short.push('…');
                }
                let font = format!("Font  {}/{}  {}", index + 1, catalog.font_count(), short);
                let size = format!("Size   {} px", style.font_size);
                let margin = format!("Margins   {} px", style.margin);
                let gap = format!("Line gap   {} px", style.line_gap);
                return draw_rows(
                    frame,
                    ui_font,
                    &title,
                    &[&size, &font, &margin, &gap, labels.apply, labels.cancel],
                    menu.focus,
                    4,
                );
            }
            let size = format!(
                "{}   {} px   {}",
                labels.smaller, style.font_size, labels.larger
            );
            draw_list(
                frame,
                ui_font,
                "Aa    Type size",
                &[&size, labels.apply, labels.cancel],
                menu.focus,
            )?;
        }
        Ok(())
    }
}

/// Draw a centered list over the current page. The caller supplies a visible
/// slice and a focus index relative to that slice. No backing image is needed.
pub fn draw_list(
    frame: &mut Frame,
    font: &[u8],
    title: &str,
    rows: &[&str],
    focus: usize,
) -> Result<(), TextError> {
    draw_rows(frame, font, title, rows, focus, 0)
}

fn draw_rows(
    frame: &mut Frame,
    font: &[u8],
    title: &str,
    rows: &[&str],
    focus: usize,
    adjustments: usize,
) -> Result<(), TextError> {
    let unit = crate::touch::list_unit(frame, rows.len());
    if unit < 6 {
        return Err(TextError::PageTooSmall);
    }
    if sheet::fits(frame) {
        return sheet::draw(frame, font, title, rows, focus, adjustments, None);
    }
    let face = FontRef::try_from_slice(font).map_err(|_| TextError::InvalidFont)?;
    let font = face.into_scaled(unit as f32 * 1.25);
    let width = 16 * unit;
    let height = (2 * rows.len() + 4) * unit;
    let left = (frame.width() - width) / 2;
    let right = left + width;
    let top = (frame.height() - height) / 2;
    let stroke = (unit / 10).max(1);
    // Clear a gutter so surrounding book text cannot touch the outline.
    let gutter = unit / 3;
    let bottom = top + height;
    for y in top - gutter..bottom + gutter {
        for x in left - gutter..right + gutter {
            let inside = (left..right).contains(&x) && (top..bottom).contains(&y);
            let inset = (left + stroke..right - stroke).contains(&x)
                && (top + stroke..bottom - stroke).contains(&y);
            frame.set_gray(x, y, if inside && !inset { 0 } else { 255 });
        }
    }
    draw_line(
        frame,
        &font,
        left + unit,
        (top + unit) as f32 + font.ascent(),
        title,
        Some(right - unit),
    );
    for (i, label) in rows.iter().enumerate() {
        let y = top + (3 + 2 * i) * unit;
        let baseline = y as f32 + (2.0 * unit as f32 - font.height()) / 2.0 + font.ascent();
        // Align stepper hints with the two tap zones, including on a
        // monochrome panel. Keep them inside the highlighted row.
        if i < adjustments {
            draw_line(
                frame,
                &font,
                left + unit + unit / 6,
                baseline,
                "−",
                Some(left + 2 * unit),
            );
            draw_line(
                frame,
                &font,
                right - 2 * unit + unit / 6,
                baseline,
                "+",
                Some(right - unit),
            );
        }
        let inset = 2 * unit + if i < adjustments { unit / 3 } else { 0 };
        let compact;
        let row_font = if i < adjustments
            && crate::text::line_len(&font, label, (width - 2 * inset) as f32) < label.len()
        {
            // Preserve the bundled face names between the two stepper hints.
            compact = font.font.clone().into_scaled(unit as f32 * 1.05);
            &compact
        } else {
            &font
        };
        let baseline = y as f32 + (2.0 * unit as f32 - row_font.height()) / 2.0 + row_font.ascent();
        draw_line(
            frame,
            row_font,
            left + inset,
            baseline,
            label,
            Some(right - inset),
        );
        if i == focus {
            invert_row(frame, left + unit, right - unit, y, 2 * unit);
        }
    }
    Ok(())
}

fn invert_row(frame: &mut Frame, left: usize, right: usize, y: usize, height: usize) {
    for row in y..y + height {
        for x in left..right {
            frame.set_gray(x, row, 255 - frame.gray_at(x, row));
        }
    }
}

/// Presentation only. Locations, progress and file handles stay with the host.
pub struct LibraryRow<'a> {
    pub title: &'a str,
    pub detail: &'a str,
    pub status: &'a str,
}

/// Draw a single page directly into the reader's framebuffer. Row geometry
/// stays fixed on the last page, even when only one book remains.
pub fn draw_library(
    frame: &mut Frame,
    font: &[u8],
    rows: &[LibraryRow<'_>],
    focus: Option<usize>,
    page: &str,
    footer: &str,
) -> Result<(), TextError> {
    let unit = frame.width().min(frame.height()) / 20;
    if unit < 8 || rows.len() > (frame.height() / unit - 5) / 3 {
        return Err(TextError::PageTooSmall);
    }
    let face = FontRef::try_from_slice(font).map_err(|_| TextError::InvalidFont)?;
    let heading = face.clone().into_scaled(unit as f32 * 1.8);
    let title = face.clone().into_scaled(unit as f32 * 1.3);
    let small = face.into_scaled(unit as f32);
    let mid = frame.width() / 2;
    let right = frame.width() - unit;
    let footer_y = frame.height() - 2 * unit;
    frame.clear();
    let line = |frame: &mut Frame,
                font: &ab_glyph::PxScaleFont<FontRef<'_>>,
                x,
                y: usize,
                text: &str,
                end| {
        draw_line(frame, font, x, y as f32 + font.ascent(), text, Some(end));
    };
    let right_align = |label: &str| {
        let width = label
            .chars()
            .map(|ch| small.h_advance(small.glyph_id(ch)))
            .sum::<f32>();
        right.saturating_sub(width as usize).max(mid)
    };
    let page_x = right_align(page);
    line(frame, &heading, unit, unit / 4, "Library", page_x - unit);
    line(frame, &small, page_x, unit, page, right);
    for x in unit..right {
        frame.set_gray(x, 2 * unit + unit / 4, 0);
        frame.set_gray(x, footer_y + unit / 4, 0);
    }
    for (i, row) in rows.iter().enumerate() {
        let y = 5 * unit / 2 + i * 3 * unit;
        let x = right_align(row.status);
        line(frame, &title, unit, y + unit / 4, row.title, x - unit / 2);
        line(frame, &small, x, y + unit / 2, row.status, right);
        line(frame, &small, unit, y + 3 * unit / 2, row.detail, right);
        if focus == Some(i) {
            invert_row(frame, unit / 2, right + unit / 2, y, 3 * unit);
        }
    }
    line(frame, &small, unit, footer_y + 2 * unit / 3, footer, right);
    Ok(())
}

/// A five-slot 480 × 800 library with a fixed footer, including on short
/// pages. The host supplies only the current window. See touch::portrait_shelf.
pub struct PortraitLibrary<'a> {
    pub folder: &'a str,
    pub page: &'a str,
    pub hint: &'a str,
    pub previous: bool,
    pub next: bool,
}

#[derive(Clone, Copy, Default)]
pub struct PortraitRow<'a> {
    pub title: &'a str,
    pub author: &'a str,
    pub filename: &'a str,
    pub status: &'a str,
}

impl PortraitRow<'_> {
    // Imported books use a canonical local BookId as the filename. It can
    // appear in either field when the EPUB does not supply a title.
    pub fn labels(&self) -> (&str, &str) {
        fn stem(name: &str) -> &str {
            if let Some((base, ext)) = name.rsplit_once('.')
                && ext.eq_ignore_ascii_case("epub")
            {
                return base;
            }
            name
        }
        let title = self.title.trim();
        let filename = self.filename.trim();
        let author = self.author.trim();
        let generated = |s: &str| crate::BookId::from_key(stem(s)).is_some();
        let primary = if title.is_empty() || generated(title) {
            if filename.is_empty() || generated(filename) {
                "Untitled book"
            } else {
                stem(filename)
            }
        } else if title == filename {
            stem(title)
        } else {
            title
        };
        let secondary = if !author.is_empty() {
            author
        } else if generated(filename) || stem(filename) == primary {
            ""
        } else {
            filename
        };
        (primary, secondary)
    }
}

impl PortraitLibrary<'_> {
    /// Draw into the existing framebuffer without allocating a line buffer.
    pub fn draw(
        &self,
        frame: &mut Frame,
        font: &[u8],
        rows: &[PortraitRow<'_>],
        focus: Option<usize>,
    ) -> Result<(), TextError> {
        use crate::touch::{PAGER_TOP, ROW_PITCH, ROW_TOP};
        if (frame.width(), frame.height()) != (480, 800) || rows.len() > 5 {
            return Err(TextError::PageTooSmall);
        }
        let face = FontRef::try_from_slice(font).map_err(|_| TextError::InvalidFont)?;
        let labels = bookshelf::Labels(face.clone());
        let line = |frame: &mut Frame, size, text: &str, left, right, cy, centered| {
            labels.line(frame, size, text, left..right, cy, centered);
        };
        let rule = |frame: &mut Frame, y| {
            for x in 12..468 {
                frame.set_gray(x, y, 0);
            }
        };
        let outline = |frame: &mut Frame, left: usize, top: usize, width: usize, height: usize| {
            for y in [top, top + 1, top + height - 2, top + height - 1] {
                for x in left..left + width {
                    frame.set_gray(x, y, 0);
                }
            }
            for x in [left, left + 1, left + width - 2, left + width - 1] {
                for y in top..top + height {
                    frame.set_gray(x, y, 0);
                }
            }
        };
        frame.clear();
        outline(frame, 8, 7, 102, 50);
        line(frame, 28.0, "‹ Home", 10, 108, 32, true);
        line(frame, 43.0, "Library", 112, 368, 32, true);
        if !self.folder.is_empty() {
            // Small tabbed folder distinguishes its index from the page count.
            for x in 374..402 {
                let top = if x < 386 { 21 } else { 25 };
                for y in top..44 {
                    if y < top + 2 || y >= 42 || !(376..400).contains(&x) || (x == 385 && y < 26) {
                        frame.set_gray(x, y, 0);
                    }
                }
            }
            line(frame, 23.0, self.folder, 406, 472, 32, true);
        }
        rule(frame, 64);
        for (i, row) in rows.iter().enumerate() {
            let y = ROW_TOP + ROW_PITCH * i;
            if i != 0 {
                rule(frame, y);
            }
            let (title, secondary) = row.labels();
            let status = row.status;
            let details = !secondary.is_empty() || !status.is_empty();
            // Keep the full row width for the title. Spend a second line
            // on longer titles before shortening them at a grapheme boundary.
            let large = face.clone().into_scaled(36.0);
            let long = crate::text::line_len(&large, title, 424.0) < title.len();
            if long {
                let compact = face.clone().into_scaled(31.0);
                let cut = crate::text::line_len(&compact, title, 424.0);
                let rest = title[cut..].trim_start();
                let middle = if details { 45 } else { 62 };
                let offset = if rest.is_empty() { 0 } else { 17 };
                line(
                    frame,
                    31.0,
                    title[..cut].trim_end(),
                    28,
                    452,
                    y + middle - offset,
                    false,
                );
                if !rest.is_empty() {
                    line(frame, 31.0, rest, 28, 452, y + middle + offset, false);
                }
            } else {
                line(
                    frame,
                    36.0,
                    title,
                    28,
                    452,
                    y + if details { 41 } else { 62 },
                    false,
                );
            }
            let cy = y + if long { 96 } else { 85 };
            let mut end = 452;
            if !status.is_empty() {
                let w = bookshelf::Labels::width(&face.clone().into_scaled(24.0), status).min(192);
                let x = 452 - w;
                line(frame, 24.0, status, x, 454, cy, false);
                if !secondary.is_empty() {
                    for dy in cy - 10..cy + 11 {
                        frame.set_gray(x - 14, dy, 0);
                    }
                    end = x - 28;
                }
            }
            if !secondary.is_empty() {
                line(frame, 26.0, secondary, 28, end, cy, false);
            }
            if focus == Some(i) {
                invert_row(frame, 12, 468, y + 4, ROW_PITCH - 8);
            }
        }
        if self.hint.is_empty() {
            rule(frame, PAGER_TOP - 8);
        } else {
            rule(frame, ROW_TOP + 5 * ROW_PITCH);
            line(frame, 25.0, self.hint, 16, 464, 710, true);
        }
        line(frame, 27.0, self.page, 148, 332, PAGER_TOP + 32, true);
        for (enabled, left, caption) in [(self.previous, 12, "‹ Prev"), (self.next, 332, "Next ›")]
        {
            if enabled {
                line(frame, 29.0, caption, left, left + 136, PAGER_TOP + 32, true);
                outline(frame, left, PAGER_TOP + 4, 136, 56);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod portrait_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PixelFormat;
    use Command::*;

    const FONT: &[u8] = include_bytes!("../tests/fixtures/LiberationSerif-Regular.ttf");

    fn open(frame: &Frame) -> ReaderScreen<'static> {
        let text = "Sur l’île, la marée monte et le vent se lève.\n".repeat(120);
        let reader = TextReader::new(text, FONT, frame, TextStyle::new(24)).unwrap();
        ReaderScreen::new(reader, FONT, 24)
    }

    #[test]
    fn overlay_reuses_the_panel_and_cancel_restores_the_page() {
        for (width, height) in [(480, 800), (800, 480)] {
            for (format, budget) in [(PixelFormat::Mono1, 48000), (PixelFormat::Gray8, 384000)] {
                let mut frame = Frame::with_format(width, height, format, budget).unwrap();
                let buffer = frame.pixels().as_ptr();
                let mut screen = open(&frame);
                screen.render(&mut frame, FONT).unwrap();
                let page = frame.pixels().to_vec();
                assert_eq!(screen.handle(Select, &frame), Ok(Change::Opened));
                assert_eq!(screen.handle(Up, &frame), Ok(Change::None));
                assert_eq!(screen.handle(Right, &frame), Ok(Change::Redraw));
                assert_eq!(screen.handle(Turn(Input::Next), &frame), Ok(Change::None));
                screen.render(&mut frame, FONT).unwrap();
                let menu = frame.pixels().to_vec();
                assert_ne!(menu, page);
                assert_eq!(screen.handle(Down, &frame), Ok(Change::Redraw));
                screen.render(&mut frame, FONT).unwrap();
                assert_ne!(menu, frame.pixels());
                assert_eq!(screen.handle(Down, &frame), Ok(Change::Redraw));
                assert_eq!(screen.handle(Down, &frame), Ok(Change::None));
                assert_eq!(screen.handle(Select, &frame), Ok(Change::Closed));
                screen.render(&mut frame, FONT).unwrap();
                assert_eq!(frame.pixels().as_ptr(), buffer);
                assert_eq!(frame.pixels().len(), budget);
                assert_eq!(frame.pixels(), page);
                assert_eq!(screen.size(), 24);
                assert_eq!(screen.handle(Right, &frame), Ok(Change::Turned));
                assert_eq!(screen.handle(Left, &frame), Ok(Change::Turned));
                assert_eq!(screen.handle(Back, &frame), Ok(Change::Exit));
            }
        }
    }

    #[test]
    fn taps_on_size_only_rows_use_the_rendered_bounds_and_do_not_move_the_page() {
        use crate::touch::{Direction, Gesture::*};
        let frame = Frame::new(480, 800, 48000 * 8).unwrap();
        let mut screen = open(&frame);
        let anchor = screen.anchor();
        assert_eq!(screen.type_touch(&frame, Tap(310, 376)), None);
        screen.handle(Menu, &frame).unwrap();
        for miss in [
            Tap(479, 380),
            Tap(250, 340),
            Hold(310, 376),
            Swipe(Direction::Left),
        ] {
            assert_eq!(screen.type_touch(&frame, miss), None);
        }
        // Three rows, top 280, first row starts at 352.
        for (tap, expected) in [
            (Tap(310, 376), Right),
            (Tap(120, 376), Left),
            (Tap(310, 376), Right),
            (Tap(250, 472), Back),
        ] {
            let command = screen.type_touch(&frame, tap).unwrap();
            assert_eq!(command, expected);
            screen.handle(command, &frame).unwrap();
        }
        assert_eq!(screen.size(), 24);
        assert_eq!(screen.anchor(), anchor);
        assert!(!screen.menu_open());
    }

    #[test]
    fn focus_stays_in_the_visible_list() {
        assert_eq!(move_focus(0, 0, Down), 0);
        assert_eq!(move_focus(0, 4, Up), 0);
        assert_eq!(move_focus(2, 4, Down), 3);
        assert_eq!(move_focus(3, 4, Down), 3);
        assert_eq!(move_focus(3, 2, Right), 1);
    }

    #[test]
    fn full_menu_keeps_failed_changes_pending_and_cancel_discards_them() {
        struct Catalog;
        impl TypeCatalog for Catalog {
            fn font_count(&self) -> usize {
                2
            }
            fn font_name(&self, _: usize) -> &str {
                "Book"
            }
            fn font_bytes(&self, index: usize) -> Option<&[u8]> {
                (index == 0).then_some(FONT)
            }
            fn applied(&self, _: TypeSettings) {
                panic!("cancelled or invalid changes must not be saved");
            }
        }
        let frame = Frame::new(480, 800, 384000).unwrap();
        let initial = open(&frame);
        let settings = initial.settings();
        let mut screen = ReaderScreen::with_typography(initial.reader, &Catalog, settings);
        screen.handle(Right, &frame).unwrap();
        let anchor = screen.anchor();
        let original = screen.reader().page_range();
        for command in [Menu, Right, Down, Left, Down, Left, Down, Right, Down] {
            screen.handle(command, &frame).unwrap();
        }
        assert_eq!(screen.handle(Select, &frame), Ok(Change::Redraw));
        assert_eq!(screen.menu_size(), Some(25));
        assert_eq!(screen.settings(), settings);
        screen.handle(Down, &frame).unwrap();
        assert_eq!(screen.handle(Select, &frame), Ok(Change::Closed));
        assert_eq!(screen.reader().page_range(), original);
        assert_eq!(screen.anchor(), anchor);
        assert_eq!(screen.settings(), settings);
    }

    #[test]
    fn arrows_on_size_only_actions_leave_the_draft_alone() {
        let frame = Frame::new(480, 800, 384000).unwrap();
        let mut screen = open(&frame);
        screen.handle(Menu, &frame).unwrap();
        for _ in 0..2 {
            screen.handle(Down, &frame).unwrap();
            assert_eq!(screen.handle(Right, &frame), Ok(Change::None));
            assert_eq!(screen.menu_size(), Some(24));
        }
    }

    #[test]
    fn invalid_size_keeps_the_old_layout_and_allows_cancelling() {
        let frame = Frame::new(120, 120, 14400).unwrap();
        let mut screen = open(&frame);
        assert_eq!(screen.handle(Right, &frame), Ok(Change::Turned));
        let saved = screen.anchor();
        let original = screen.reader().page_range();
        screen.handle(Menu, &frame).unwrap();
        for _ in 0..12 {
            screen.handle(Right, &frame).unwrap();
        }
        assert_eq!(
            screen.handle(Select, &frame),
            Err(EpubError::Layout(TextError::PageTooSmall))
        );
        assert!(screen.menu_open());
        assert_eq!(screen.size(), 24);
        assert_eq!(screen.reader().page_range(), original);
        assert_eq!(screen.anchor(), saved);
        assert_eq!(screen.handle(Back, &frame), Ok(Change::Closed));
        assert_eq!(screen.handle(Left, &frame), Ok(Change::Turned));
    }

    #[test]
    fn apply_layout_preserves_source_anchor_and_rejects_invalid_geometry() {
        let frame = Frame::new(480, 800, 384000).unwrap();
        let mut screen = open(&frame);
        assert_eq!(screen.handle(Right, &frame), Ok(Change::Turned));
        let anchor = screen.anchor();
        let settings = screen.settings();
        let layout = LayoutOptions {
            left: Some(70),
            indent: 16,
            paragraph_gap: 8,
            bold: true,
            hyphenate: true,
            ..Default::default()
        };
        assert_eq!(screen.apply_layout(settings, layout, true), Ok(true));
        assert_eq!(screen.anchor(), anchor);
        assert!(
            screen
                .reader()
                .page_range()
                .contains(&(anchor.byte_offset as usize))
        );
        let visible = screen.reader().page_range();
        let invalid = LayoutOptions {
            right: Some(510),
            ..layout
        };
        assert_eq!(
            screen.apply_layout(settings, invalid, false),
            Err(EpubError::Layout(TextError::PageTooSmall))
        );
        assert_eq!(screen.anchor(), anchor);
        assert_eq!(screen.reader().page_range(), visible);
        assert_eq!(screen.reader().layout_options(), layout);
        assert!(screen.reader().justified());
    }

    #[test]
    fn scale_style_rounds_and_bounds_values() {
        let base = TextStyle {
            font_size: 24,
            margin: 30,
            line_gap: 6,
        };
        assert_eq!(scale_style(base, 100), base);
        assert_eq!(scale_style(base, 0), base);
        assert_eq!(
            scale_style(base, 200),
            TextStyle {
                font_size: 48,
                margin: 60,
                line_gap: 12,
            }
        );
        assert_eq!(
            scale_style(base, 125),
            TextStyle {
                font_size: 30,
                margin: 38,
                line_gap: 8,
            }
        );
        let tiny = TextStyle {
            font_size: 1,
            margin: 0,
            line_gap: 0,
        };
        assert_eq!(scale_style(tiny, 10).font_size, 1);
        let huge = TextStyle {
            font_size: u16::MAX,
            margin: u16::MAX,
            line_gap: u16::MAX,
        };
        assert_eq!(scale_style(huge, 200), huge);
    }

    #[test]
    fn resize_reflows_with_display_scale_and_keeps_logical_settings() {
        use core::cell::Cell;
        struct Catalog {
            applied: Cell<Option<TypeSettings>>,
        }
        impl TypeCatalog for Catalog {
            fn font_count(&self) -> usize {
                1
            }
            fn font_name(&self, _: usize) -> &str {
                "Book"
            }
            fn font_bytes(&self, index: usize) -> Option<&[u8]> {
                (index == 0).then_some(FONT)
            }
            fn applied(&self, settings: TypeSettings) {
                self.applied.set(Some(settings));
            }
        }
        let catalog = Catalog {
            applied: Cell::new(None),
        };
        let frame_1x = Frame::new(480, 800, 480 * 800).unwrap();
        let initial = open(&frame_1x);
        let logical = initial.settings();
        let mut screen = ReaderScreen::with_typography(initial.reader, &catalog, logical);
        assert_eq!(screen.handle(Right, &frame_1x), Ok(Change::Turned));
        let anchor = screen.anchor();

        // Resize to a 2x Retina viewport: physical font size doubles, logical stays 24.
        let frame_2x = Frame::new(1280, 1720, 1280 * 1720).unwrap();
        assert_eq!(screen.resize(&frame_2x, 200), Ok(true));
        assert_eq!(screen.scale_percent(), 200);
        assert_eq!(screen.settings(), logical);
        assert_eq!(screen.reader().font_size(), 48);
        assert_eq!(screen.anchor(), anchor);
        assert!(
            screen
                .reader()
                .page_range()
                .contains(&(anchor.byte_offset as usize))
        );
        assert_eq!(catalog.applied.get(), None);

        // Applying Aa +1 px saves logical 25 and lays out physical 50.
        assert_eq!(screen.handle(Menu, &frame_2x), Ok(Change::Opened));
        assert_eq!(screen.handle(Right, &frame_2x), Ok(Change::Redraw));
        assert_eq!(screen.handle(Select, &frame_2x), Ok(Change::Reflow));
        assert_eq!(screen.size(), 25);
        assert_eq!(screen.reader().font_size(), 50);
        assert_eq!(catalog.applied.get().unwrap().style.font_size, 25);
        assert_eq!(screen.anchor(), anchor);

        // Shrinking too small fails cleanly without losing scale, layout or anchor.
        let tiny = Frame::new(80, 80, 80 * 80).unwrap();
        assert_eq!(
            screen.resize(&tiny, 200),
            Err(EpubError::Layout(TextError::PageTooSmall))
        );
        assert_eq!(screen.scale_percent(), 200);
        assert_eq!(screen.reader().font_size(), 50);
        assert_eq!(screen.anchor(), anchor);
    }
}
