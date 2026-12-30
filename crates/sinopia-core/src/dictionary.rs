//! Modal dictionary controls. The host supplies files and routes the
//! returned changes. All reader access is immutable.
mod portrait;
mod slots;
mod stardict;
mod view;
pub use view::{DefinitionPage, Word};

pub use slots::{SlotPicker, SlotSelection};
pub use stardict::{LookupError, StarDict, StarDictOpen};

use crate::{
    Frame, TextError, TextReader,
    controls::{Change, Command},
    text::{draw_line, line_len},
    touch::{Direction, Gesture},
};
use ab_glyph::{Font, FontRef, PxScaleFont, ScaleFont};
use alloc::{borrow::Cow, string::String, vec::Vec};
use core::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Entry,
    Miss,
    Setup,
}

/// Lazily checkpoint the start of each visited definition page. Forward
/// paging measures just the current page, even for a 100 KiB definition.
/// On exceptionally narrow screens cap the checkpoint vector at 16 KiB
/// and resume from its last offset. A failed reservation uses the same path.
#[derive(Default)]
struct Pages {
    first_line: usize,
    starts: Vec<u32>,
    // Native hosts and the compact panel use different line measurements.
    native: Option<(usize, usize)>,
}
impl Pages {
    fn reset(&mut self) {
        self.first_line = 0;
        self.starts.clear();
        self.native = None;
    }

    fn current<'b>(&self, panel: &Panel<'_>, body: &'b str) -> &'b str {
        if self.native.is_some() {
            return body;
        }
        &body[self.offset(panel.rows, body, |text| {
            line_len(&panel.font, text, panel.text_width as f32)
        })..]
    }

    fn offset(&self, rows: usize, body: &str, mut len: impl FnMut(&str) -> usize) -> usize {
        let pages = self.starts.len().min(self.first_line / rows);
        let mut at = if pages == 0 {
            0
        } else {
            self.starts[pages - 1] as usize
        };
        for _ in pages * rows..self.first_line {
            if at == body.len() {
                break;
            }
            at += len(&body[at..]);
        }
        at
    }

    fn advance(&mut self, rows: usize, next: usize) {
        if self.starts.len() < 4096
            && self.starts.len() == self.first_line / rows
            && let Ok(at) = u32::try_from(next)
            && self.starts.try_reserve(1).is_ok()
        {
            self.starts.push(at);
        }
        self.first_line += rows;
    }

    fn turn(&mut self, command: Command, panel: &Panel<'_>, body: &str) -> bool {
        if self.native.is_some() {
            self.reset();
        }
        match command {
            Command::Left | Command::Up if self.first_line > 0 => {
                self.first_line = self.first_line.saturating_sub(panel.rows)
            }
            Command::Right | Command::Down => {
                if self.first_line / panel.rows < self.starts.len() {
                    self.first_line += panel.rows;
                } else {
                    let mut rest = self.current(panel, body);
                    for _ in 0..panel.rows {
                        if rest.is_empty() {
                            return false;
                        }
                        rest = &rest[line_len(&panel.font, rest, panel.text_width as f32)..];
                    }
                    if rest.is_empty() {
                        return false;
                    }
                    self.advance(panel.rows, body.len() - rest.len());
                }
            }
            _ => return false,
        }
        true
    }
}

enum State {
    Select(Range<usize>),
    Definition {
        word: Option<Range<usize>>,
        body: Cow<'static, str>,
        pages: Pages,
        kind: Kind,
        expanded: bool,
    },
}

/// Button-driven dictionary modal for the currently displayed page.
/// Keep the underlying layout and page fixed while it is open.
#[derive(Default)]
pub struct DictionaryOverlay {
    state: Option<State>,
    highlights: bool,
    sources: Option<SlotPicker>,
    switching: bool,
}

impl DictionaryOverlay {
    /// Hosts opt in when they can hand the selection to an annotation editor.
    pub fn enable_highlights(&mut self) {
        self.highlights = true
    }

    /// Keep only the fixed-size picker snapshot, never the previous source files.
    pub fn set_sources(&mut self, picker: SlotPicker) {
        self.sources = Some(picker)
    }

    /// Return the current picker with the selected row focused. Release the
    /// old entry before the host validates the next source for this same word.
    pub fn switch_source(
        &mut self,
        reader: &TextReader<'_>,
        frame: &Frame,
        gesture: Gesture,
    ) -> Option<SlotPicker> {
        let picker = self.sources?;
        let State::Definition {
            word: Some(word),
            expanded,
            kind,
            ..
        } = self.state.as_ref()?
        else {
            return None;
        };
        if !portrait::matches(frame) {
            return None;
        }
        let target = if *expanded {
            portrait::SOURCE
        } else {
            portrait::Summary::new(reader, word, *kind, self.highlights).source()
        };
        if !matches!(gesture,Gesture::Tap(x,y) if target.contains(x,y)) {
            return None;
        }
        self.reselect().then_some(picker)
    }

    /// The returned selection uses page-relative bytes and is anchored at
    /// the chosen word so the caller can adjust it before committing.
    pub fn highlight(
        &self,
        reader: &TextReader<'_>,
        frame: &Frame,
        gesture: Gesture,
    ) -> Option<crate::selection::Selection> {
        let Gesture::Tap(x, y) = gesture else {
            return None;
        };
        if !self.highlights || !portrait::matches(frame) {
            return None;
        }
        let State::Definition {
            kind: Kind::Entry,
            word: Some(word),
            expanded,
            ..
        } = self.state.as_ref()?
        else {
            return None;
        };
        let target = if *expanded {
            portrait::HIGHLIGHT
        } else {
            portrait::Summary::new(reader, word, Kind::Entry, true).highlight()
        };
        if !target.contains(x, y) {
            return None;
        }
        self.highlight_selection(reader)
    }

    fn validated_selection(
        reader: &TextReader<'_>,
        range: Range<usize>,
    ) -> Option<crate::selection::Selection> {
        let page = reader.page_text();
        let last = page.get(range.clone())?.char_indices().next_back()?.0;
        let selection =
            crate::selection::Selection::between(page, range.start, range.start + last)?;
        (selection.range() == range).then_some(selection)
    }

    /// Look up the full selection, including multi-word dictionary entries.
    pub fn open_selection(
        &mut self,
        reader: &TextReader<'_>,
        selection: &crate::selection::Selection,
    ) -> Change {
        let range = selection.range();
        if self.is_open() || Self::validated_selection(reader, range.clone()).is_none() {
            return Change::None;
        }
        self.state = Some(State::Select(range));
        Change::Opened
    }

    /// Open the word under a held contact. A miss leaves the page alone.
    pub fn open_at(&mut self, reader: &TextReader<'_>, x: u16, y: u16) -> Change {
        if self.is_open() {
            return Change::None;
        }
        let Some(word) = Self::word_at(reader, x, y) else {
            return Change::None;
        };
        self.state = Some(State::Select(word));
        Change::Opened
    }

    /// Open the exact word at a normalized chapter position. Validate both
    /// the word boundaries and the spelling against the visible page. A
    /// stale, clipped or partial selection must not pick a neighboring word.
    pub fn open_word(
        &mut self,
        reader: &TextReader<'_>,
        start: crate::ReadingPosition,
        expected: &str,
    ) -> Change {
        let page = reader.position();
        if self.is_open() || page.chapter != start.chapter {
            return Change::None;
        }
        let Some(offset) = start
            .byte_offset
            .checked_sub(page.byte_offset)
            .and_then(|n| usize::try_from(n).ok())
        else {
            return Change::None;
        };
        let Some(word) = Self::word_containing(reader, offset) else {
            return Change::None;
        };
        if word.start != offset || reader.page_text().get(word.clone()) != Some(expected) {
            return Change::None;
        }
        self.state = Some(State::Select(word));
        Change::Opened
    }

    /// Retarget an exposed word without interpreting compact panel controls.
    pub fn select_word_at(&mut self, reader: &TextReader<'_>, x: u16, y: u16) -> Option<Command> {
        let State::Select(word) = self.state.as_mut()? else {
            return None;
        };
        *word = Self::word_at(reader, x, y)?;
        Some(Command::Select)
    }

    fn word_at(reader: &TextReader<'_>, x: u16, y: u16) -> Option<Range<usize>> {
        Self::word_containing(reader, reader.page_byte_at(x, y)?)
    }

    fn word_containing(reader: &TextReader<'_>, byte: usize) -> Option<Range<usize>> {
        // Segment the page, not the visual line. A wrapped word remains
        // one selection just as it does for directional navigation.
        reader
            .page_text()
            .unicode_word_indices()
            .take_while(|(at, _)| *at <= byte)
            .find(|(at, word)| byte < at + word.len())
            .map(|(at, word)| at..at + word.len())
    }

    pub fn is_open(&self) -> bool {
        self.state.is_some()
    }

    /// Reconcile page-relative word offsets after the underlying reader reflows.
    /// Pass `reader.page_range().start` captured before reflow.
    pub fn remap_after_reflow(&mut self, old_page_start: usize, reader: &TextReader<'_>) {
        let Some(state) = &mut self.state else {
            return;
        };
        let new_range = reader.page_range();
        let page = reader.page_text();
        let remap = |range: &Range<usize>| -> Option<Range<usize>> {
            let abs_start = old_page_start.checked_add(range.start)?;
            let abs_end = old_page_start.checked_add(range.end)?;
            if abs_start < new_range.start || abs_end > new_range.end {
                return None;
            }
            let rel = (abs_start - new_range.start)..(abs_end - new_range.start);
            page.get(rel.clone()).map(|_| rel)
        };
        match state {
            State::Select(range) => {
                if let Some(mapped) = remap(range) {
                    *range = mapped;
                } else if let Some((start, word)) = page.unicode_word_indices().next() {
                    *range = start..start + word.len();
                } else {
                    *state = State::Definition {
                        word: None,
                        body: "There are no words on this page.".into(),
                        pages: Pages::default(),
                        kind: Kind::Miss,
                        expanded: false,
                    };
                }
            }
            State::Definition { word, pages, .. } => {
                *word = word.as_ref().and_then(remap);
                pages.reset();
            }
        }
    }

    /// Show setup guidance when the host has no dictionary configured.
    pub fn message(&mut self, body: &'static str) -> Change {
        if self.is_open() {
            return Change::None;
        }
        self.state = Some(State::Definition {
            word: None,
            body: body.into(),
            pages: Pages::default(),
            kind: Kind::Setup,
            expanded: false,
        });
        Change::Opened
    }

    /// Keep the held word visible when validation fails. The selection is
    /// visual context only. Without a usable index Select dismisses the notice.
    pub fn message_at_selection(&mut self, body: &'static str) -> Change {
        let Some(State::Select(word)) = &self.state else {
            return self.message(body);
        };
        self.state = Some(State::Definition {
            word: Some(word.clone()),
            body: body.into(),
            pages: Pages::default(),
            kind: Kind::Setup,
            expanded: core::mem::take(&mut self.switching),
        });
        Change::Redraw
    }

    /// Activate on the first visible word. Hosts can bind this to D or a
    /// device menu item. A second activation leaves the current modal intact.
    pub fn open(&mut self, reader: &TextReader<'_>) -> Change {
        if self.is_open() {
            return Change::None;
        }
        let first = reader.page_text().unicode_word_indices().next();
        self.state = Some(match first {
            Some((start, word)) => State::Select(start..start + word.len()),
            None => State::Definition {
                word: None,
                body: "There are no words on this page.".into(),
                pages: Pages::default(),
                kind: Kind::Miss,
                expanded: false,
            },
        });
        Change::Opened
    }

    /// In the same source coordinates as `TextReader::page_range`. The
    /// range is absolute for contiguous text and chapter-local for streams.
    pub fn selected_range(&self, reader: &TextReader<'_>) -> Option<Range<usize>> {
        let word = self.word()?;
        let page_start = reader.page_range().start;
        Some(page_start + word.start..page_start + word.end)
    }

    /// Text of the current lookup, including setup or error messages.
    pub fn definition(&self) -> Option<&str> {
        match self.state.as_ref()? {
            State::Definition { body, .. } => Some(body.as_ref()),
            State::Select(_) => None,
        }
    }

    pub fn selected_word<'a>(&self, reader: &'a TextReader<'_>) -> Option<&'a str> {
        reader.page_text().get(self.word()?.clone())
    }

    fn word(&self) -> Option<&Range<usize>> {
        match self.state.as_ref()? {
            State::Select(word) => Some(word),
            State::Definition { word, .. } => word.as_ref(),
        }
    }

    /// Resolve a selection after validation, without retaining the host's
    /// framebuffer or font during the intervening batches.
    pub fn lookup_selected(
        &mut self,
        reader: &TextReader<'_>,
        lookup: impl FnOnce(&str) -> Result<Option<String>, LookupError>,
    ) -> Change {
        let Some(State::Select(word)) = &self.state else {
            return Change::None;
        };
        let Some(text) = reader.page_text().get(word.clone()) else {
            return Change::None;
        };
        let (body, kind) = match lookup(text) {
            Ok(Some(definition)) if !definition.trim().is_empty() => {
                (definition.into(), Kind::Entry)
            }
            Ok(_) => (
                "No definition found.\n\nTry another word on this page.".into(),
                Kind::Miss,
            ),
            Err(error) => (alloc::format!("{error}").into(), Kind::Miss),
        };
        self.state = Some(State::Definition {
            word: Some(word.clone()),
            body,
            pages: Pages::default(),
            kind,
            expanded: core::mem::take(&mut self.switching) && kind == Kind::Entry,
        });
        Change::Redraw
    }

    /// Route the result through `command`. Consume misses while open.
    /// Tap a word to look it up. The X4 summary expands via Full entry
    /// or Next. In a full definition use the sides or swipe to page.
    pub fn touch_command(
        &mut self,
        reader: &TextReader<'_>,
        frame: &Frame,
        gesture: Gesture,
    ) -> Option<Command> {
        let state = self.state.as_mut()?;
        let (x, y) = match gesture {
            Gesture::Swipe(Direction::Left | Direction::Up) => return Some(Command::Down),
            Gesture::Swipe(Direction::Right | Direction::Down) => return Some(Command::Up),
            Gesture::Tap(x, y) | Gesture::Hold(x, y) => (x, y),
        };
        let (w, h) = (frame.width(), frame.height());
        if usize::from(x) >= w || usize::from(y) >= h {
            return None;
        }
        let inset = panel_inset(frame);
        if let State::Select(word) = state {
            if portrait::matches(frame) && portrait::picker_contains(x, y) {
                return match gesture {
                    Gesture::Tap(..) => portrait::picker_command(x, y),
                    _ => None,
                };
            }
            if let Some(hit) = Self::word_at(reader, x, y) {
                *word = hit;
                return Some(Command::Select);
            }
            return (matches!(gesture, Gesture::Tap(..))
                && (usize::from(y) < inset || usize::from(y) >= h - inset))
                .then_some(Command::Back);
        }
        if matches!(gesture, Gesture::Hold(..)) {
            return None;
        }
        if portrait::matches(frame) {
            if let State::Definition {
                word: Some(word),
                kind,
                expanded,
                ..
            } = state
            {
                if !*expanded {
                    return portrait::Summary::new(reader, word, *kind, self.highlights)
                        .command(x, y);
                }
                if portrait::RETURN.contains(x, y) {
                    return Some(Command::Menu);
                }
                if self.sources.is_some() && portrait::SOURCE.contains(x, y) {
                    return None;
                }
                return portrait::definition_command(
                    x,
                    y,
                    *kind != Kind::Setup,
                    self.highlights && *kind == Kind::Entry,
                );
            }
            return portrait::definition_command(x, y, false, false);
        }
        let (x, y) = (usize::from(x), usize::from(y));
        Some(
            if x < inset || x >= w - inset || y < 3 * inset || y >= h - inset {
                Command::Back
            } else if y >= h - 2 * inset {
                if x < w / 2 {
                    Command::Select
                } else {
                    Command::Back
                }
            } else if x < w / 3 {
                Command::Up
            } else if x >= w - w / 3 {
                Command::Down
            } else {
                Command::Back
            },
        )
    }

    /// `None` lets the host forward the command to the reader. Every
    /// `Some` result consumes it, including `Some(Change::None)`. Only
    /// activation and dismissal change reading visibility. Select returns
    /// from a lookup to the same word, or dismisses a standalone message.
    /// Back closes the overlay from any state.
    pub fn command(
        &mut self,
        command: Command,
        reader: &TextReader<'_>,
        frame: &Frame,
        ui_font: &[u8],
        lookup: impl FnOnce(&str) -> Result<Option<String>, LookupError>,
    ) -> Option<Change> {
        let state = self.state.as_mut()?;
        if command == Command::Back {
            self.state = None;
            return Some(Change::Closed);
        }
        if command == Command::Select
            && let State::Definition { word, kind, .. } = state
        {
            self.state = if *kind == Kind::Setup {
                None
            } else {
                word.take().map(State::Select)
            };
            return Some(if self.is_open() {
                Change::Redraw
            } else {
                Change::Closed
            });
        }
        let page = reader.page_text();
        let change = match state {
            State::Select(word) => match command {
                Command::Left | Command::Up | Command::Right | Command::Down => {
                    let mut words = page.unicode_word_indices();
                    let next = if matches!(command, Command::Left | Command::Up) {
                        words.take_while(|(start, _)| *start < word.start).last()
                    } else {
                        words.find(|(start, _)| *start >= word.end)
                    };
                    if let Some((start, text)) = next {
                        *word = start..start + text.len();
                        Change::Redraw
                    } else {
                        Change::None
                    }
                }
                Command::Select => self.lookup_selected(reader, lookup),
                _ => Change::None,
            },
            State::Definition {
                body,
                pages,
                word,
                kind,
                expanded,
            } => {
                if portrait::matches(frame) && word.is_some() {
                    if !*expanded {
                        if matches!(command, Command::Right | Command::Down) && *kind != Kind::Miss
                        {
                            *expanded = true;
                            return Some(Change::Redraw);
                        }
                        return Some(Change::None);
                    }
                    if command == Command::Menu
                        || (pages.first_line == 0 && matches!(command, Command::Left | Command::Up))
                    {
                        *expanded = false;
                        pages.reset();
                        return Some(Change::Redraw);
                    }
                }
                let Ok(panel) = Panel::new(frame, ui_font, reader.font_size()) else {
                    return Some(Change::None);
                };
                if pages.turn(command, &panel, body) {
                    Change::Redraw
                } else {
                    Change::None
                }
            }
        };
        Some(change)
    }

    /// Draw into the existing framebuffer. Returns false when closed so the
    /// host can draw its usual reading view, including any other menus.
    pub fn draw(
        &self,
        reader: &TextReader<'_>,
        frame: &mut Frame,
        ui_font: &[u8],
    ) -> Result<bool, TextError> {
        let Some(state) = &self.state else {
            return Ok(false);
        };
        let portrait = portrait::matches(frame);
        let selection = self
            .word()
            .filter(|_| {
                portrait
                    || !matches!(
                        state,
                        State::Definition {
                            kind: Kind::Setup,
                            ..
                        }
                    )
            })
            .filter(|word| reader.page_text().get((*word).clone()).is_some());
        // The compact definition and picker share the reading surface.
        // Full entries replace it without rendering the underlying book.
        let summary = portrait
            && selection.is_some()
            && matches!(
                state,
                State::Definition {
                    expanded: false,
                    ..
                }
            );
        if !portrait || summary || matches!(state, State::Select(_)) {
            reader.render_selection(frame, selection.cloned());
        }
        match state {
            State::Select(_) => {
                if portrait && let Some(word) = self.selected(reader) {
                    portrait::picker(frame, ui_font, word)?;
                }
            }
            State::Definition {
                body, pages, kind, ..
            } => {
                let word = selection.and_then(|range| reader.page_text().get(range.clone()));
                if summary && let (Some(range), Some(text)) = (selection, word) {
                    let mut panel = Panel::new(frame, ui_font, reader.font_size().clamp(22, 30))?;
                    portrait::Summary::new(reader, range, *kind, self.highlights).draw(
                        frame,
                        &mut panel,
                        text,
                        body,
                        self.sources.map(|p| p.slots()[p.focus()]),
                    );
                    return Ok(true);
                }
                let panel = Panel::new(frame, ui_font, reader.font_size())?;
                let body = pages.current(&panel, body);
                if portrait {
                    portrait::definition(
                        frame,
                        panel,
                        word,
                        body,
                        pages.first_line,
                        portrait::Actions {
                            setup: *kind == Kind::Setup,
                            highlight: self.highlights && *kind == Kind::Entry,
                            source: self.sources.map(|p| p.slots()[p.focus()]),
                        },
                    );
                } else {
                    panel.draw(frame, word, body, pages.first_line);
                }
            }
        }
        Ok(true)
    }
}

fn panel_inset(frame: &Frame) -> usize {
    2 * (frame.width().min(frame.height()) / 24)
}

struct Panel<'a> {
    font: PxScaleFont<FontRef<'a>>,
    inset: usize,
    text_width: usize,
    step: usize,
    rows: usize,
}

impl<'a> Panel<'a> {
    fn new(frame: &Frame, font: &'a [u8], size: u16) -> Result<Self, TextError> {
        let side = frame.width().min(frame.height());
        let inset = panel_inset(frame);
        if inset < 12 {
            return Err(TextError::PageTooSmall);
        }
        // Match TextReader's em size using the host's UI face. Bound the
        // line box for readability, glyph raster memory and at least three
        // body rows between the fixed heading and controls.
        let face = FontRef::try_from_slice(font).map_err(|_| TextError::InvalidFont)?;
        let em = face.units_per_em().ok_or(TextError::InvalidFont)?;
        let height = f32::from(size) * face.height_unscaled() / em;
        if !height.is_finite() || height <= 0.0 {
            return Err(TextError::InvalidFont);
        }
        let height = height.clamp(16.0, (side / 8).min(96) as f32);
        let step = (height * 1.25) as usize;
        let (text_width, body_height) = if portrait::matches(frame) {
            (portrait::BODY.width, portrait::BODY.height)
        } else {
            // Two outer margins, two heading units and one footer unit.
            (frame.width() - 4 * inset, frame.height() - 5 * inset)
        };
        Ok(Self {
            font: face.into_scaled(height),
            inset,
            text_width,
            step,
            rows: body_height / step,
        })
    }

    fn lines<'b>(&'b self, body: &'b str) -> impl Iterator<Item = &'b str> + 'b {
        view::lines(body, |text| {
            line_len(&self.font, text, self.text_width as f32)
        })
    }

    fn draw(self, frame: &mut Frame, word: Option<&str>, body: &str, first_line: usize) {
        let inset = self.inset;
        let right = frame.width() - inset;
        let bottom = frame.height() - inset;
        for y in inset..bottom {
            for x in inset..right {
                let border = x == inset || x + 1 == right || y == inset || y + 1 == bottom;
                frame.set_gray(x, y, if border { 0 } else { 255 });
            }
        }
        let mut draw = |font: &PxScaleFont<FontRef<'_>>, line: &str, y: usize, margin: usize| {
            draw_line(
                frame,
                font,
                margin,
                y as f32 + font.ascent(),
                line,
                Some(frame.width() - margin),
            );
        };
        let below = {
            let mut lines = self.lines(body);
            for (row, line) in lines.by_ref().take(self.rows).enumerate() {
                draw(&self.font, line, 3 * inset + row * self.step, 2 * inset);
            }
            lines.next().is_some()
        };
        let labels = self
            .font
            .with_scale((inset as f32 * 0.625).clamp(10.0, 96.0));
        draw(
            &labels,
            word.unwrap_or("Dictionary"),
            inset + inset / 2,
            2 * inset,
        );
        let hints = labels.with_scale((inset as f32 * 0.5).clamp(10.0, 96.0));
        let [full, compact] = footer(word.is_some(), first_line > 0, below);
        // Half an inset on each side of the controls leaves room for both
        // bundled faces at the minimum panel width.
        let width = self.text_width + inset;
        let hint = if line_len(&hints, full, width as f32) == full.len() {
            full
        } else {
            compact
        };
        draw(&hints, hint, bottom - inset, inset + inset / 2);
    }
}

// Only advertise possible directions. Keep both actions on narrow screens
// without shrinking the text or taking a row away from the definition.
fn footer(has_word: bool, above: bool, below: bool) -> [&'static str; 2] {
    match (has_word, above, below) {
        (true, false, false) => [
            "Select to pick a word    Back to close",
            "Select word   Back exit",
        ],
        (true, false, true) => [
            "↓ Scroll   Select for words   Back to close",
            "↓ Select word  Back exit",
        ],
        (true, true, true) => [
            "↑↓ Scroll   Select for words   Back to close",
            "↑↓ Select word  Back exit",
        ],
        (true, true, false) => [
            "↑ Scroll   Select for words   Back to close",
            "↑ Select word  Back exit",
        ],
        (false, false, false) => ["Select or Back to close", "Select or Back exits"],
        (false, false, true) => [
            "↓ Scroll   Select or Back to close",
            "↓ Select or Back exits",
        ],
        (false, true, true) => [
            "↑↓ Scroll   Select or Back to close",
            "↑↓ Select or Back exits",
        ],
        (false, true, false) => [
            "↑ Scroll   Select or Back to close",
            "↑ Select or Back exits",
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Input, PixelFormat, Publication, TextStyle, View};

    const FONT: &[u8] = include_bytes!("../tests/fixtures/LiberationSerif-Regular.ttf");

    #[test]
    fn large_entry_pages_preserve_every_line_in_both_directions() {
        let body = "Café and sea. High tide, low tide.\n".repeat(2600);
        for (width, height) in [(480, 800), (800, 480)] {
            let frame = Frame::with_format(width, height, PixelFormat::Mono1, 48000).unwrap();
            let panel = Panel::new(&frame, FONT, 28).unwrap();
            let mut pages = Pages::default();
            let lines: Vec<_> = panel.lines(&body).collect();
            let check = |pages: &Pages| {
                let start = pages.first_line;
                let actual = panel.lines(pages.current(&panel, &body)).take(panel.rows);
                assert!(
                    actual.eq(lines[start..(start + panel.rows).min(lines.len())]
                        .iter()
                        .copied())
                );
            };
            loop {
                check(&pages);
                if !pages.turn(Command::Down, &panel, &body) {
                    break;
                }
            }
            assert!(pages.first_line > 1000 && pages.first_line + panel.rows >= lines.len());
            while pages.turn(Command::Up, &panel, &body) {
                check(&pages);
            }
            assert_eq!(pages.first_line, 0);
            assert_eq!(pages.starts.len(), lines.len().div_ceil(panel.rows) - 1);
            pages.reset();
            assert!(pages.starts.is_empty());
        }
    }

    #[test]
    fn held_word_uses_visible_heading_geometry_and_chapter_bytes() {
        let source = include_bytes!("../tests/fixtures/the-tide-clock.epub");
        for (w, h, format, size, x, y) in [
            (480, 800, PixelFormat::Mono1, 24, 135, 50),
            (800, 480, PixelFormat::Mono1, 24, 135, 50),
            (1236, 1648, PixelFormat::Gray8, 42, 235, 86),
            (1264, 1680, PixelFormat::Gray8, 44, 245, 90),
        ] {
            let mut frame = Frame::with_format(w, h, format, usize::MAX).unwrap();
            let book = Publication::open(&source[..]).unwrap();
            let mut reader =
                TextReader::from_publication(book.into(), 0, FONT, &frame, TextStyle::new(size))
                    .unwrap();
            for (chapter, word) in [(0, "Harbour"), (1, "Green")] {
                reader.go_to_chapter(chapter).unwrap();
                assert_eq!(reader.chapter_index(), Some(chapter));
                let anchor = reader.position();
                reader.render(&mut frame);
                assert!((x - 8..=x + 8).any(|px| {
                    (y - 8..=y + 8).any(|py| frame.gray_at(usize::from(px), usize::from(py)) < 255)
                }));
                let mut overlay = DictionaryOverlay::default();
                assert_eq!(overlay.open_at(&reader, x, y), Change::Opened);
                assert_eq!(overlay.selected_word(&reader), Some(word));
                assert_eq!(overlay.selected_range(&reader), Some(4..4 + word.len()));
                assert_eq!(overlay.open_at(&reader, 0, 0), Change::None);
                assert_eq!(overlay.selected_word(&reader), Some(word));
                assert_eq!(reader.position(), anchor);
            }
        }
    }

    #[test]
    fn inset_tabs_punctuation_and_blank_lines_do_not_select_a_neighbor() {
        let frame = Frame::new(480, 800, 480 * 800).unwrap();
        let source = "Wi\t“Cafe\u{301},” Reader’s!\n\nWide";
        let reader =
            TextReader::with_first_page_inset(source, FONT, &frame, TextStyle::new(24), 40)
                .unwrap();
        let mut overlay = DictionaryOverlay::default();
        for (x, y) in [
            (0, 80),
            (32, 32),
            (35, 68),
            (70, 80),
            (87, 80),
            (300, 80),
            (34, 100),
            (34, 112),
            (34, 600),
            (u16::MAX, u16::MAX),
        ] {
            assert_eq!(overlay.open_at(&reader, x, y), Change::None, "{x}, {y}");
            assert!(!overlay.is_open());
        }
        for (x, y, word) in [
            (105, 80, "Cafe\u{301}"),
            (178, 80, "Reader’s"),
            (40, 147, "Wide"),
        ] {
            let mut overlay = DictionaryOverlay::default();
            assert_eq!(overlay.open_at(&reader, x, y), Change::Opened);
            assert_eq!(overlay.selected_word(&reader), Some(word));
            let start = source.find(word).unwrap();
            assert_eq!(
                overlay.selected_range(&reader),
                Some(start..start + word.len())
            );
        }
    }

    #[test]
    fn wrapped_words_use_page_relative_hits_and_absolute_ranges_after_a_turn() {
        let frame = Frame::new(144, 146, 144 * 146).unwrap();
        let source = "One\nTwo\nThree\nExtraordinary";
        let mut reader = TextReader::new(source, FONT, &frame, TextStyle::new(20)).unwrap();
        assert!(reader.try_turn(Input::Next).unwrap());
        assert_eq!(reader.page_text(), "Extraordinary");
        let mut overlay = DictionaryOverlay::default();
        assert_eq!(overlay.open_at(&reader, 33, 62), Change::Opened);
        assert_eq!(overlay.selected_word(&reader), Some("Extraordinary"));
        assert_eq!(overlay.selected_range(&reader), Some(14..source.len()));
    }

    #[test]
    fn both_actions_and_available_scroll_directions_fit_the_smallest_panel() {
        let frame = Frame::new(144, 144, 144 * 144).unwrap();
        let panel = Panel::new(&frame, FONT, 16).unwrap();
        let font = panel.font.with_scale(10.0);
        for has_word in [true, false] {
            for (above, below) in [(false, false), (false, true), (true, true), (true, false)] {
                let hints = footer(has_word, above, below);
                for hint in hints {
                    assert_eq!(hint.contains('↑'), above);
                    assert_eq!(hint.contains('↓'), below);
                    assert!(hint.contains("Select") && hint.contains("Back"));
                    assert_eq!(hint.contains("word"), has_word);
                }
                let compact = hints[1];
                assert_eq!(
                    line_len(&font, compact, (frame.width() - 3 * panel.inset) as f32),
                    compact.len(),
                    "{compact}"
                );
            }
        }
    }

    #[test]
    fn standalone_messages_and_empty_pages_dismiss_with_select_or_back() {
        let mut frame = Frame::new(144, 144, 144 * 144).unwrap();
        let reader = TextReader::new("…", FONT, &frame, crate::TextStyle::new(16)).unwrap();
        let mut overlay = DictionaryOverlay::default();
        for close in [Command::Select, Command::Back] {
            for setup in [true, false] {
                let change = if setup {
                    overlay.message("Install a dictionary.")
                } else {
                    overlay.open(&reader)
                };
                assert_eq!(change, Change::Opened);
                assert!(overlay.selected_word(&reader).is_none());
                assert!(overlay.draw(&reader, &mut frame, FONT).unwrap());
                assert_eq!(
                    overlay.command(close, &reader, &frame, FONT, |_| panic!(
                        "unexpected lookup"
                    )),
                    Some(Change::Closed)
                );
                assert!(!overlay.is_open());
                assert!(!overlay.draw(&reader, &mut frame, FONT).unwrap());
            }
        }
    }

    #[test]
    fn tiny_panel_bounds_body_height_and_keeps_wrapped_text_inside_border() {
        let mut frame = Frame::new(144, 144, 144 * 144).unwrap();
        let tiny = Panel::new(&frame, FONT, 1).unwrap();
        assert_eq!(tiny.font.height(), 16.0);
        let large = Panel::new(&frame, FONT, u16::MAX).unwrap();
        assert_eq!(large.font.height(), 18.0);
        assert!(large.rows >= 3);
        let body = "Cafe\u{301}".repeat(32);
        assert!(large.lines(&body).all(|line| !line.starts_with('\u{301}')));
        assert!(large.lines(&body).count() > large.rows);
        let edge = large.inset;
        large.draw(&mut frame, Some("Supercalifragilistic"), &body, 0);
        for y in 0..frame.height() {
            for x in 0..frame.width() {
                let distance = x
                    .min(y)
                    .min(frame.width() - 1 - x)
                    .min(frame.height() - 1 - y);
                if distance <= edge {
                    assert_eq!(frame.gray_at(x, y), if distance == edge { 0 } else { 255 });
                }
            }
        }
        let small = Frame::new(143, 144, 143 * 144).unwrap();
        assert!(matches!(
            Panel::new(&small, FONT, 1),
            Err(TextError::PageTooSmall)
        ));
    }

    #[test]
    fn remap_after_reflow_preserves_or_clears_page_relative_word() {
        let wide = Frame::new(480, 800, 480 * 800).unwrap();
        let source = "Alpha beta gamma delta epsilon zeta eta theta iota kappa.";
        let mut reader = TextReader::new(source, FONT, &wide, TextStyle::new(24)).unwrap();
        let mut overlay = DictionaryOverlay::default();
        assert_eq!(overlay.open(&reader), Change::Opened);
        assert_eq!(
            overlay.command(Command::Right, &reader, &wide, FONT, |_| Ok(None)),
            Some(Change::Redraw)
        );
        assert_eq!(overlay.selected_word(&reader), Some("beta"));

        // Reflow wider: "beta" stays on the visible page and keeps its selection.
        let wider = Frame::new(640, 800, 640 * 800).unwrap();
        let old_start = reader.page_range().start;
        assert!(
            reader
                .try_reflow(FONT, &wider, TextStyle::new(24), reader.position())
                .unwrap()
        );
        overlay.remap_after_reflow(old_start, &reader);
        assert_eq!(overlay.selected_word(&reader), Some("beta"));

        // Open a definition for a late word, then shrink so it moves off page.
        for _ in 0..8 {
            overlay.command(Command::Right, &reader, &wider, FONT, |_| Ok(None));
        }
        assert_eq!(overlay.selected_word(&reader), Some("kappa"));
        assert_eq!(
            overlay.command(Command::Select, &reader, &wider, FONT, |_| Ok(Some(
                "Tenth letter".into()
            ))),
            Some(Change::Redraw)
        );
        let narrow = Frame::new(160, 160, 160 * 160).unwrap();
        let old_start = reader.page_range().start;
        assert!(
            reader
                .try_reflow(FONT, &narrow, TextStyle::new(24), reader.position())
                .unwrap()
        );
        overlay.remap_after_reflow(old_start, &reader);
        // Definition remains readable without panicking; word is cleared if off-page.
        assert!(overlay.is_open());
        let mut canvas = Frame::new(160, 160, 160 * 160).unwrap();
        assert!(overlay.draw(&reader, &mut canvas, FONT).unwrap());
        assert_eq!(overlay.selected_word(&reader), None);
    }
}
