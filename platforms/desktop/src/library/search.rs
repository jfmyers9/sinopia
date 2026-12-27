//! The active query survives leaving the field and opening a book.
//! Cursor offsets are always UTF-8 boundaries, including after IME commits.
use winit::keyboard::{Key, NamedKey};

const MAX_BYTES: usize = 256;

#[derive(Default)]
pub struct Search {
    query: String,
    cursor: Option<usize>,
}

impl Search {
    #[cfg(target_os = "macos")]
    pub(crate) fn accessible(&self) -> sinopia_appkit::accessibility::Role {
        let at = self.cursor.unwrap_or(self.query.len());
        sinopia_appkit::accessibility::Role::Input {
            value: self.query.clone(),
            selection: at..at,
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn focused(&self) -> bool {
        self.cursor.is_some()
    }

    pub fn focus(&mut self) {
        self.cursor = Some(self.query.len());
    }

    pub fn finish(&mut self) {
        self.cursor = None;
    }

    // Keep the insertion point visible on narrow panels. The native window
    // title can show the full query even if the book font lacks a glyph.
    pub fn field(&self) -> String {
        let Some(at) = self.cursor else {
            return format!("Search   {}   ·   Esc clears", self.query);
        };
        let before = &self.query[..at];
        let start = before.char_indices().rev().nth(11).map_or(0, |(i, _)| i);
        let more = if start > 0 { "…" } else { "" };
        format!("Search   {more}{}|{}", &before[start..], &self.query[at..])
    }

    /// Only changes to the text require filtering the catalog again.
    pub fn edit(&mut self, key: &Key) -> bool {
        let Some(at) = self.cursor.as_mut() else {
            return false;
        };
        let old_len = self.query.len();
        let prev = self.query.floor_char_boundary(at.saturating_sub(1));
        let next = self.query.ceil_char_boundary(*at + 1);
        match key {
            Key::Named(NamedKey::Backspace) => {
                self.query.replace_range(prev..*at, "");
                *at = prev;
            }
            Key::Named(NamedKey::Delete) => self.query.replace_range(*at..next, ""),
            Key::Named(NamedKey::Clear) => {
                self.query.clear();
                *at = 0;
            }
            Key::Named(NamedKey::ArrowLeft) => *at = prev,
            Key::Named(NamedKey::ArrowRight) => *at = next,
            Key::Named(NamedKey::Home) => *at = 0,
            Key::Named(NamedKey::End) => *at = old_len,
            Key::Character(_) | Key::Named(NamedKey::Space) => {
                let text = key.to_text().unwrap_or_default();
                let text = &text[..text.floor_char_boundary(MAX_BYTES - old_len)];
                if !text.chars().any(char::is_control) {
                    self.query.insert_str(*at, text);
                    *at += text.len();
                }
            }
            _ => {}
        }
        old_len != self.query.len()
    }
}
