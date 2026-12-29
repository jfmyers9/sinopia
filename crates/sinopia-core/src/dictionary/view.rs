//! Borrow the displayed word and definition. Native renderers supply font
//! measurements and row counts. The overlay owns the only scroll position.
use super::{Change, Command, DictionaryOverlay, Kind, State, TextReader};
use crate::selection::Selection;
use unicode_segmentation::UnicodeSegmentation;

pub struct Word<'a> {
    pub text: &'a str,
    pub previous: bool,
    pub next: bool,
    /// Bottom of the last displayed line occupied by this word.
    pub bottom: usize,
    /// A bounded excerpt of the visible page. Never fetch adjacent pages.
    pub context: &'a str,
}

#[derive(Clone, Copy)]
pub struct DefinitionPage {
    first: usize,
    rows: usize,
    pub more: bool,
    width: usize,
    next: usize,
}

impl DefinitionPage {
    pub fn number(self) -> usize {
        self.first / self.rows + 1
    }

    fn turn(self, pages: &mut super::Pages, command: Command) -> Change {
        let geometry = Some((self.rows, self.width));
        if pages.native != geometry {
            if self.first != 0 {
                return Change::None;
            }
            pages.reset();
            pages.native = geometry;
        }
        if pages.first_line != self.first {
            return Change::None;
        }
        match command {
            Command::Left | Command::Up if self.first != 0 => pages.first_line -= self.rows,
            Command::Right | Command::Down if self.more => pages.advance(self.rows, self.next),
            _ => return Change::None,
        }
        Change::Redraw
    }
}

fn length(body: &str, fit: &mut impl FnMut(&str) -> usize) -> usize {
    body.floor_char_boundary(fit(body).min(body.len()))
        .max(body.chars().next().map_or(0, char::len_utf8))
}

pub(super) fn lines<'a>(
    mut body: &'a str,
    mut fit: impl FnMut(&str) -> usize + 'a,
) -> impl Iterator<Item = &'a str> + 'a {
    core::iter::from_fn(move || {
        if body.is_empty() {
            return None;
        }
        let len = length(body, &mut fit);
        let (line, rest) = body.split_at(len);
        body = rest;
        Some(line.trim_end())
    })
}

impl DictionaryOverlay {
    pub fn selected<'a>(&self, reader: &'a TextReader<'_>) -> Option<Word<'a>> {
        let range = self.word()?;
        let page = reader.page_text();
        let text = page.get(range.clone())?;
        let before = &page[..range.start];
        let after = &page[range.end..];
        let left = before.rsplit(['\r', '\n']).next().unwrap_or("");
        let right = after.split(['\r', '\n']).next().unwrap_or("");
        let start = left.char_indices().rev().nth(43).map_or(0, |(i, _)| i);
        let end = right.char_indices().nth(64).map_or(right.len(), |(i, _)| i);
        Some(Word {
            text,
            previous: before.unicode_words().next().is_some(),
            next: after.unicode_words().next().is_some(),
            bottom: reader
                .page_line_bottom(range.end.saturating_sub(1))
                .unwrap_or(0),
            context: page[range.start - left.len() + start..range.end + end].trim(),
        })
    }

    pub fn expanded(&self) -> bool {
        matches!(self.state, Some(State::Definition { expanded: true, .. }))
    }

    pub fn toggle_full_entry(&mut self) -> Change {
        if let Some(State::Definition {
            expanded, pages, ..
        }) = &mut self.state
        {
            *expanded = !*expanded;
            pages.reset();
            Change::Redraw
        } else {
            Change::None
        }
    }

    pub fn can_change_word(&self) -> bool {
        matches!(
            self.state,
            Some(State::Definition {
                word: Some(_),
                kind: Kind::Entry | Kind::Miss,
                ..
            })
        )
    }

    pub fn highlight_selection(&self, reader: &TextReader<'_>) -> Option<Selection> {
        let State::Definition {
            word: Some(word),
            kind: Kind::Entry,
            ..
        } = self.state.as_ref()?
        else {
            return None;
        };
        Self::validated_selection(reader, word.clone())
    }

    pub fn sources(&self) -> Option<super::SlotPicker> {
        self.sources
    }

    /// Return to this exact word before starting a replacement lookup.
    pub fn reselect(&mut self) -> bool {
        let Some(State::Definition {
            word: Some(word),
            expanded,
            ..
        }) = &self.state
        else {
            return false;
        };
        self.switching = *expanded;
        self.state = Some(State::Select(word.clone()));
        true
    }

    /// Measure only the displayed rows. Changing native wrap geometry
    /// starts a new sequence without reusing incompatible byte offsets.
    pub fn definition_page(
        &self,
        rows: usize,
        width: usize,
        mut fit: impl FnMut(&str) -> usize,
        mut draw: impl FnMut(usize, &str),
    ) -> Option<DefinitionPage> {
        let State::Definition { body, pages, .. } = self.state.as_ref()? else {
            return None;
        };
        let rows = rows.max(1);
        let (first, mut next) = if pages.native == Some((rows, width)) {
            (
                pages.first_line,
                pages.offset(rows, body, |s| length(s, &mut fit)),
            )
        } else {
            (0, 0)
        };
        for row in 0..rows {
            if next == body.len() {
                break;
            }
            let start = next;
            next += length(&body[start..], &mut fit);
            draw(row, body[start..next].trim_end());
        }
        Some(DefinitionPage {
            first,
            rows,
            width,
            next,
            more: next < body.len(),
        })
    }

    pub fn turn_definition(&mut self, page: DefinitionPage, key: Command) -> Change {
        let Some(State::Definition { pages, body, .. }) = &mut self.state else {
            return Change::None;
        };
        if !body.is_char_boundary(page.next) || page.more != (page.next < body.len()) {
            return Change::None;
        }
        page.turn(pages, key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_or_invalid_measurement_still_consumes_complete_characters() {
        let mut rows = lines("é水Z", |_| 1);
        assert_eq!(rows.next(), Some("é"));
        assert_eq!(rows.next(), Some("水"));
        assert_eq!(rows.next(), Some("Z"));
        assert_eq!(rows.next(), None);
        assert_eq!(lines("😀", |_| 0).next(), Some("😀"));
        assert_eq!(lines("word", |_| usize::MAX).next(), Some("word"));
    }

    #[test]
    fn page_turns_stop_at_the_last_line_and_ignore_stale_controls() {
        let mut overlay = DictionaryOverlay {
            state: Some(State::Definition {
                word: None,
                body: "one two three four".into(),
                pages: Default::default(),
                kind: Kind::Entry,
                expanded: true,
            }),
            ..Default::default()
        };
        let fit = |s: &str| s.find(' ').map_or(s.len(), |n| n + 1);
        let page = overlay
            .definition_page(2, 100, fit, |i, line| assert_eq!(line, ["one", "two"][i]))
            .unwrap();
        assert_eq!(overlay.turn_definition(page, Command::Up), Change::None);
        assert_eq!(overlay.turn_definition(page, Command::Down), Change::Redraw);
        assert_eq!(overlay.turn_definition(page, Command::Down), Change::None);
        let mut measured = 0;
        let last = overlay
            .definition_page(
                2,
                100,
                |s| {
                    measured += 1;
                    fit(s)
                },
                |i, line| assert_eq!(line, ["three", "four"][i]),
            )
            .unwrap();
        assert_eq!(measured, 2);
        assert_eq!(last.number(), 2);
        assert!(!last.more);
        assert_eq!(overlay.turn_definition(last, Command::Down), Change::None);
        assert_eq!(overlay.turn_definition(last, Command::Left), Change::Redraw);
        assert_eq!(overlay.turn_definition(page, Command::Down), Change::Redraw);
        assert_eq!(
            overlay
                .definition_page(2, 90, fit, |_, _| {})
                .unwrap()
                .number(),
            1
        );
        overlay.toggle_full_entry();
        assert_eq!(
            overlay
                .definition_page(2, 100, fit, |_, _| {})
                .unwrap()
                .number(),
            1
        );
    }
}
