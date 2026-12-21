//! Modal dictionary controls. The host supplies files and routes the
//! returned changes. All reader access is immutable.
mod stardict;

pub use stardict::{LookupError, StarDict, StarDictOpen};

use crate::{
    Frame, TextError, TextReader,
    controls::{Change, Command},
    text::{draw_line, line_len},
};
use ab_glyph::{Font, FontRef, PxScaleFont, ScaleFont};
use alloc::{borrow::Cow, string::String};
use core::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

enum State {
    Select(Range<usize>),
    Definition {
        word: Option<Range<usize>>,
        body: Cow<'static, str>,
        first_line: usize,
    },
}

/// Button-driven dictionary modal for the currently displayed page.
/// Keep the underlying layout and page fixed while it is open.
#[derive(Default)]
pub struct DictionaryOverlay {
    state: Option<State>,
}

impl DictionaryOverlay {
    /// Open the word under a held contact. A miss leaves the page alone.
    pub fn open_at(&mut self, _reader: &TextReader<'_>, _x: u16, _y: u16) -> Change {
        Change::None
    }

    pub fn is_open(&self) -> bool {
        self.state.is_some()
    }

    /// Show setup guidance when the host has no dictionary configured.
    pub fn message(&mut self, body: &'static str) -> Change {
        if self.is_open() {
            return Change::None;
        }
        self.state = Some(State::Definition {
            word: None,
            body: body.into(),
            first_line: 0,
        });
        Change::Opened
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
                first_line: 0,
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

    pub fn selected_word<'a>(&self, reader: &'a TextReader<'_>) -> Option<&'a str> {
        reader.page_text().get(self.word()?.clone())
    }

    fn word(&self) -> Option<&Range<usize>> {
        match self.state.as_ref()? {
            State::Select(word) => Some(word),
            State::Definition { word, .. } => word.as_ref(),
        }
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
            && let State::Definition { word, .. } = state
        {
            self.state = word.take().map(State::Select);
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
                Command::Select => {
                    let Some(text) = page.get(word.clone()) else {
                        return Some(Change::None);
                    };
                    let body = match lookup(text) {
                        Ok(Some(definition)) => definition.into(),
                        Ok(None) => "No definition found.".into(),
                        Err(error) => alloc::format!("{error}").into(),
                    };
                    *state = State::Definition {
                        word: Some(word.clone()),
                        body,
                        first_line: 0,
                    };
                    Change::Redraw
                }
                _ => Change::None,
            },
            State::Definition {
                body, first_line, ..
            } => {
                let Ok(panel) = Panel::new(frame, ui_font, reader.font_size()) else {
                    return Some(Change::None);
                };
                let next = match command {
                    Command::Left | Command::Up => first_line.saturating_sub(panel.rows),
                    Command::Right | Command::Down
                        if panel.lines(body).nth(*first_line + panel.rows).is_some() =>
                    {
                        *first_line + panel.rows
                    }
                    _ => *first_line,
                };
                let changed = next != *first_line;
                *first_line = next;
                if changed {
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
        let selection = self
            .word()
            .filter(|range| reader.page_text().get((*range).clone()).is_some())
            .cloned();
        reader.render_selection(frame, selection);
        if let State::Definition {
            body, first_line, ..
        } = state
        {
            Panel::new(frame, ui_font, reader.font_size())?.draw(
                frame,
                self.selected_word(reader),
                body,
                *first_line,
            );
        }
        Ok(true)
    }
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
        let inset = 2 * (side / 24);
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
        Ok(Self {
            font: face.into_scaled(height),
            inset,
            text_width: frame.width() - 4 * inset,
            step,
            // Two outer margins, two heading units and one footer unit.
            rows: (frame.height() - 5 * inset) / step,
        })
    }

    fn lines<'b>(&'b self, mut body: &'b str) -> impl Iterator<Item = &'b str> + 'b {
        core::iter::from_fn(move || {
            if body.is_empty() {
                return None;
            }
            let (line, rest) = body.split_at(line_len(&self.font, body, self.text_width as f32));
            body = rest;
            Some(line.trim_end())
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
            let mut lines = self.lines(body).skip(first_line);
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

    const FONT: &[u8] = include_bytes!("../tests/fixtures/LiberationSerif-Regular.ttf");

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
}
