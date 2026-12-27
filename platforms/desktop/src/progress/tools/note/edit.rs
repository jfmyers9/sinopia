//! All editor coordinates are UTF-8 byte offsets at grapheme boundaries.
//! Store only editable fields in undo history, never the quoted passage.
use super::{COLORS, Color, Draft, Entry, MAX_NOTE_BYTES, NoteEdit};
use sinopia_core::Input;
use std::{collections::VecDeque, ops::Range};
use unicode_segmentation::UnicodeSegmentation;
use winit::keyboard::NamedKey;

const LIMIT: usize = 32;
const MEMORY: &str = "Not enough memory.";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Copy, Clone, Default)]
struct Selection {
    anchor: usize,
    head: usize,
}

impl Selection {
    fn caret(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
        }
    }

    fn range(self) -> Range<usize> {
        self.head.min(self.anchor)..self.head.max(self.anchor)
    }
}

struct Snapshot {
    selection: Selection,
    text: String,
    color: Color,
    shared: bool,
}

#[derive(Default)]
pub(super) struct Editor {
    selection: Selection,
    undo: VecDeque<Snapshot>,
    redo: Vec<Snapshot>,
    typing: bool,
}

impl Draft {
    pub(super) fn new(index: Option<usize>, row: Entry) -> Self {
        let editor = Editor {
            selection: Selection::caret(row.note.len()),
            ..Editor::default()
        };
        Self {
            index,
            row,
            editor,
            first_line: Default::default(),
        }
    }

    pub(super) fn range(&self) -> Range<usize> {
        self.editor.selection.range()
    }

    pub(super) fn head(&self) -> usize {
        self.editor.selection.head
    }

    pub(super) fn select(&mut self, anchor: usize, head: usize) {
        self.editor.typing = false;
        self.editor.selection = Selection { anchor, head };
    }

    fn remember(&mut self) -> Result<()> {
        let mut text = String::new();
        text.try_reserve_exact(self.row.note.len())
            .map_err(|_| MEMORY)?;
        text.push_str(&self.row.note);
        self.editor.undo.try_reserve(1).map_err(|_| MEMORY)?;
        if self.editor.undo.len() == LIMIT {
            self.editor.undo.pop_front();
        }
        self.editor.undo.push_back(Snapshot {
            text,
            selection: self.editor.selection,
            color: self.row.color,
            shared: self.row.shared,
        });
        self.editor.redo.clear();
        self.editor.typing = false;
        Ok(())
    }

    fn restore(&mut self, redo: bool) -> Result<()> {
        let mut old = if redo {
            self.editor.undo.try_reserve(1).map_err(|_| MEMORY)?;
            self.editor.redo.pop().ok_or("Nothing to redo")?
        } else {
            self.editor.redo.try_reserve(1).map_err(|_| MEMORY)?;
            self.editor.undo.pop_back().ok_or("Nothing to undo")?
        };
        std::mem::swap(&mut self.row.note, &mut old.text);
        std::mem::swap(&mut self.row.color, &mut old.color);
        std::mem::swap(&mut self.row.shared, &mut old.shared);
        std::mem::swap(&mut self.editor.selection, &mut old.selection);
        self.editor.typing = false;
        if redo {
            self.editor.undo.push_back(old);
        } else {
            self.editor.redo.push(old);
        }
        Ok(())
    }

    pub(super) fn set_color(&mut self, color: Color) -> Result<()> {
        if self.row.color != color {
            self.remember()?;
            self.row.color = color;
        }
        Ok(())
    }

    pub(super) fn cycle_color(&mut self, up: bool) -> Result<()> {
        let i = COLORS
            .iter()
            .position(|&c| c == self.row.color)
            .unwrap_or_default();
        self.set_color(COLORS[(i + if up { 3 } else { 1 }) % 4])
    }

    pub(super) fn toggle_share(&mut self) -> Result<()> {
        self.remember()?;
        self.row.shared = !self.row.shared;
        Ok(())
    }

    fn change(&mut self, range: Range<usize>, input: &str, typing: bool) -> Result<()> {
        if range.is_empty() && input.is_empty() {
            return Ok(());
        }
        let remaining = self.row.note.len() - range.len();
        if input.len() > MAX_NOTE_BYTES - remaining || input.contains('\0') {
            return Err("Note limit is 4,096 bytes.");
        }
        self.row
            .note
            .try_reserve_exact(input.len().saturating_sub(range.len()))
            .map_err(|_| MEMORY)?;
        if !typing || !self.editor.typing {
            self.remember()?;
        }
        let target = range.start + input.len();
        self.row.note.replace_range(range, input);
        // Joining two previously separate clusters can invalidate a caret
        // even when deleting a whole grapheme (flags and ZWJ sequences).
        let head = self
            .row
            .note
            .grapheme_indices(true)
            .find(|&(i, _)| i >= target)
            .map_or(self.row.note.len(), |(i, _)| i);
        self.editor.selection = Selection::caret(head);
        self.editor.typing = typing;
        Ok(())
    }

    pub(super) fn insert(&mut self, input: &str) -> Result<()> {
        let typing =
            input.chars().count() == 1 && !input.trim().is_empty() && self.range().is_empty();
        self.change(self.range(), input, typing)
    }

    pub(super) fn clear(&mut self) -> Result<()> {
        self.change(0..self.row.note.len(), "", false)
    }

    fn step(&self, previous: bool, word: bool) -> usize {
        let text = &self.row.note;
        let head = self.head();
        if previous {
            let prefix = &text[..head];
            if word {
                let at = prefix
                    .unicode_word_indices()
                    .next_back()
                    .map_or(0, |(at, _)| at);
                prefix
                    .grapheme_indices(true)
                    .take_while(|&(i, _)| i <= at)
                    .last()
                    .map_or(0, |(i, _)| i)
            } else {
                prefix
                    .grapheme_indices(true)
                    .next_back()
                    .map_or(0, |(i, _)| i)
            }
        } else {
            let tail = &text[head..];
            let mut ends = tail.grapheme_indices(true).map(|(i, s)| head + i + s.len());
            if word {
                let at = tail
                    .unicode_word_indices()
                    .next()
                    .map_or(text.len(), |(i, s)| head + i + s.len());
                ends.find(|&i| i >= at).unwrap_or(text.len())
            } else {
                ends.next().unwrap_or(text.len())
            }
        }
    }

    pub(super) fn delete(&mut self, previous: bool, word: bool) -> Result<()> {
        let mut range = self.range();
        if range.is_empty() {
            let target = self.step(previous, word);
            range = self.head().min(target)..self.head().max(target);
        }
        self.change(range, "", false)
    }

    pub(super) fn apply(
        &mut self,
        edit: NoteEdit,
        copy: impl FnOnce(&str) -> Result<()>,
    ) -> Result<()> {
        match edit {
            NoteEdit::Undo => self.restore(false)?,
            NoteEdit::Redo => self.restore(true)?,
            NoteEdit::Copy | NoteEdit::Cut => {
                let range = self.range();
                if !range.is_empty() {
                    copy(&self.row.note[range.clone()])?;
                    if edit == NoteEdit::Cut {
                        self.change(range, "", false)?;
                    }
                }
            }
            NoteEdit::SelectAll => self.select(0, self.row.note.len()),
            #[cfg(target_os = "macos")]
            NoteEdit::SelectRange(start, end) => {
                let valid = |offset| {
                    offset == self.row.note.len()
                        || self
                            .row
                            .note
                            .grapheme_indices(true)
                            .any(|(at, _)| at == offset)
                };
                if !valid(start) || !valid(end) {
                    return Err("Choose complete characters.");
                }
                self.select(start, end);
            }
            #[cfg(target_os = "macos")]
            NoteEdit::DeleteSelection => self.change(self.range(), "", false)?,
            NoteEdit::DeleteWord(direction) => self.delete(direction == Input::Previous, true)?,
            NoteEdit::Move { key, extend, word } => {
                let range = self.range();
                let at = match key {
                    NamedKey::Home => 0,
                    NamedKey::End => self.row.note.len(),
                    NamedKey::ArrowLeft if !extend && !range.is_empty() => range.start,
                    NamedKey::ArrowRight if !extend && !range.is_empty() => range.end,
                    _ => self.step(key == NamedKey::ArrowLeft, word),
                };
                let anchor = if extend {
                    self.editor.selection.anchor
                } else {
                    at
                };
                self.select(anchor, at);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::ReadingPosition;
    use sinopia_device::annotations::Mark;

    fn draft(note: &str) -> Draft {
        Draft::new(
            None,
            Entry {
                mark: Mark {
                    start: ReadingPosition {
                        chapter: None,
                        byte_offset: 0,
                    },
                    end: None,
                    excerpt: String::new(),
                },
                note: note.into(),
                quote: String::new(),
                color: Color::Blue,
                shared: false,
            },
        )
    }

    #[test]
    fn cut_requires_successful_copy_and_restores_the_exact_selection_on_undo() {
        let mut draft = draft("a🇳🇴bc");
        draft.select("a🇳🇴".len(), 1);
        let fail = draft.apply(NoteEdit::Cut, |_| Err("denied"));
        assert_eq!(fail, Err("denied"));
        assert!(draft.editor.undo.is_empty());
        for edit in [NoteEdit::Copy, NoteEdit::Cut] {
            let mut clipboard = String::new();
            draft
                .apply(edit, |text| {
                    clipboard.push_str(text);
                    Ok(())
                })
                .unwrap();
            assert_eq!(clipboard, "🇳🇴");
        }
        assert_eq!(draft.row.note, "abc");
        assert_eq!(draft.range(), 1..1);
        draft.restore(false).unwrap();
        assert_eq!(draft.row.note, "a🇳🇴bc");
        assert_eq!(draft.head(), 1);
        assert_eq!(draft.range(), 1.."a🇳🇴".len());
        draft.insert("x").unwrap();
        assert_eq!(draft.row.note, "axbc");
        assert!(draft.restore(true).is_err());
    }

    #[test]
    fn edits_that_join_graphemes_keep_a_valid_caret_and_typing_groups() {
        let mut draft = draft("🇳x🇴");
        draft.select(4, 4);
        draft.delete(false, false).unwrap();
        assert_eq!(draft.row.note, "🇳🇴");
        assert_eq!(draft.head(), "🇳🇴".len());
        for key in ["c", "a", "f", "e", "\u{301}"] {
            draft.insert(key).unwrap();
        }
        draft.restore(false).unwrap();
        assert_eq!(draft.row.note, "🇳🇴");
        draft.restore(true).unwrap();
        draft.delete(true, false).unwrap();
        assert_eq!(draft.row.note, "🇳🇴caf");
        draft.delete(true, true).unwrap();
        assert_eq!(draft.row.note, "🇳🇴");
    }

    #[test]
    fn history_retains_only_bounded_editable_state() {
        let mut draft = draft(&"a".repeat(MAX_NOTE_BYTES));
        draft.row.quote = "b".repeat(crate::notebook::MAX_QUOTE_BYTES);
        let usage = allocation_counter::measure(|| {
            for _ in 0..100 {
                draft.toggle_share().unwrap();
            }
            for _ in 0..LIMIT {
                draft.restore(false).unwrap();
            }
            assert!(draft.restore(false).is_err());
            for _ in 0..LIMIT {
                draft.restore(true).unwrap();
            }
            assert!(draft.restore(true).is_err());
        });
        assert!(usage.bytes_max < 160 * 1024, "{usage:?}");
    }
}
