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
}

impl DefinitionPage {
    pub fn number(self) -> usize {
        self.first / self.rows + 1
    }

    pub(super) fn visit<'a>(
        first: usize,
        rows: usize,
        lines: impl Iterator<Item = &'a str>,
        mut draw: impl FnMut(usize, &'a str),
    ) -> Self {
        let rows = rows.max(1);
        let mut visible = lines.skip(first);
        for (i, line) in visible.by_ref().take(rows).enumerate() {
            draw(i, line);
        }
        Self {
            first,
            rows,
            more: visible.next().is_some(),
        }
    }

    pub(super) fn turn(self, first: &mut usize, command: Command) -> Change {
        if *first != self.first {
            return Change::None;
        }
        match command {
            Command::Left | Command::Up if *first != 0 => *first = first.saturating_sub(self.rows),
            Command::Right | Command::Down if self.more => *first += self.rows,
            _ => return Change::None,
        }
        Change::Redraw
    }
}

pub(super) fn lines<'a>(
    mut body: &'a str,
    mut fit: impl FnMut(&str) -> usize + 'a,
) -> impl Iterator<Item = &'a str> + 'a {
    core::iter::from_fn(move || {
        let first = body.chars().next()?;
        let len = body
            .floor_char_boundary(fit(body).min(body.len()))
            .max(first.len_utf8());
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
            expanded,
            first_line,
            ..
        }) = &mut self.state
        {
            *expanded = !*expanded;
            *first_line = 0;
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

    /// Measure through one lookahead line. No line table or body copy.
    pub fn definition_page(
        &self,
        rows: usize,
        fit: impl FnMut(&str) -> usize,
        draw: impl FnMut(usize, &str),
    ) -> Option<DefinitionPage> {
        let State::Definition {
            body, first_line, ..
        } = self.state.as_ref()?
        else {
            return None;
        };
        Some(DefinitionPage::visit(
            *first_line,
            rows,
            lines(body, fit),
            draw,
        ))
    }

    pub fn turn_definition(&mut self, page: DefinitionPage, key: Command) -> Change {
        let Some(State::Definition { first_line, .. }) = &mut self.state else {
            return Change::None;
        };
        page.turn(first_line, key)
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
        let mut first = 0;
        let mut measured = 0;
        let rows = ["one", "two", "three", "four"]
            .into_iter()
            .inspect(|_| measured += 1);
        let page = DefinitionPage::visit(first, 2, rows, |i, line| {
            assert_eq!(line, ["one", "two"][i]);
        });
        assert_eq!(measured, 3);
        assert_eq!(page.number(), 1);
        assert_eq!(page.turn(&mut first, Command::Up), Change::None);
        assert_eq!(page.turn(&mut first, Command::Down), Change::Redraw);
        assert_eq!(page.turn(&mut first, Command::Down), Change::None);
        let last = DefinitionPage::visit(first, 2, "one two three four".split(' '), |i, line| {
            assert_eq!(line, ["three", "four"][i]);
        });
        assert_eq!(last.number(), 2);
        assert!(!last.more);
        assert_eq!(last.turn(&mut first, Command::Down), Change::None);
        assert_eq!(last.turn(&mut first, Command::Left), Change::Redraw);
        assert_eq!(first, 0);
    }
}
