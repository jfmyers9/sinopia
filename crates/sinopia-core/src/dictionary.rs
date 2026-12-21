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
    /// activation and dismissal change reading visibility.
    pub fn command(
        &mut self,
        command: Command,
        reader: &TextReader<'_>,
        frame: &Frame,
        ui_font: &[u8],
        lookup: impl FnOnce(&str) -> Result<Option<String>, LookupError>,
    ) -> Option<Change> {
        let state = self.state.as_mut()?;
        if command == Command::Back
            || (command == Command::Select && matches!(state, State::Definition { .. }))
        {
            self.state = None;
            return Some(Change::Closed);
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
                let Ok(panel) = Panel::new(frame, ui_font) else {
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
            Panel::new(frame, ui_font)?.draw(
                frame,
                self.selected_word(reader).unwrap_or("Dictionary"),
                body,
                *first_line,
            );
        }
        Ok(true)
    }
}

struct Panel<'a> {
    font: PxScaleFont<FontRef<'a>>,
    left: usize,
    right: usize,
    top: usize,
    bottom: usize,
    step: usize,
    rows: usize,
}

impl<'a> Panel<'a> {
    fn new(frame: &Frame, font: &'a [u8]) -> Result<Self, TextError> {
        let unit = frame.width().min(frame.height()) / 24;
        if unit < 6 {
            return Err(TextError::PageTooSmall);
        }
        let font = FontRef::try_from_slice(font)
            .map_err(|_| TextError::InvalidFont)?
            .into_scaled(unit as f32 * 1.25);
        let step = unit * 2;
        Ok(Self {
            font,
            left: step,
            right: frame.width() - step,
            top: step,
            bottom: frame.height() - step,
            step,
            rows: (frame.height() - 2 * step) / step - 3,
        })
    }

    fn lines<'b>(&'b self, mut body: &'b str) -> impl Iterator<Item = &'b str> + 'b {
        let width = (self.right - self.left - 2 * self.step) as f32;
        core::iter::from_fn(move || {
            if body.is_empty() {
                return None;
            }
            let (line, rest) = body.split_at(line_len(&self.font, body, width));
            body = rest;
            Some(line.trim_end())
        })
    }

    fn draw(&self, frame: &mut Frame, word: &str, body: &str, first_line: usize) {
        for y in self.top..self.bottom {
            for x in self.left..self.right {
                let border =
                    x == self.left || x + 1 == self.right || y == self.top || y + 1 == self.bottom;
                frame.set_gray(x, y, if border { 0 } else { 255 });
            }
        }
        let draw = |frame: &mut Frame, line: &str, y: usize| {
            draw_line(
                frame,
                &self.font,
                self.left + self.step,
                y as f32 + self.font.ascent(),
                line,
                Some(self.right - self.step),
            );
        };
        draw(frame, word, self.top + self.step / 2);
        let mut lines = self.lines(body).skip(first_line);
        for (row, line) in lines.by_ref().take(self.rows).enumerate() {
            draw(frame, line, self.top + (row + 2) * self.step);
        }
        let footer = if first_line != 0 || lines.next().is_some() {
            "↑ / ↓ Scroll     Back Close"
        } else {
            "Back Close"
        };
        draw(frame, footer, self.bottom - self.step);
    }
}
