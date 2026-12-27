//! Single-line keyboard and IME text input field with optional password masking.
//! Cursor offsets always stay on UTF-8 boundaries.

use winit::keyboard::{Key, NamedKey};

const VISIBLE_BEFORE_CURSOR: usize = 22;

#[derive(Clone)]
pub struct TextField {
    value: String,
    cursor: usize,
    masked: bool,
    max_bytes: usize,
}

impl TextField {
    pub fn new(initial: impl Into<String>, masked: bool, max_bytes: usize) -> Self {
        let mut value = initial.into();
        if value.len() > max_bytes {
            value.truncate(value.floor_char_boundary(max_bytes));
        }
        let cursor = value.len();
        Self {
            value,
            cursor,
            masked,
            max_bytes,
        }
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    #[cfg(target_os = "macos")]
    pub(super) fn cursor(&self) -> usize {
        self.cursor
    }

    /// Insert a whole string if it fits in this single-line field.
    pub fn insert(&mut self, text: &str) -> bool {
        if text.is_empty()
            || text.len() > self.max_bytes - self.value.len()
            || text.chars().any(char::is_control)
        {
            return false;
        }
        self.value.insert_str(self.cursor, text);
        self.cursor += text.len();
        true
    }

    #[cfg(test)]
    pub fn masked(&self) -> bool {
        self.masked
    }

    /// Render the field with a visible insertion bar `|`. Masked fields show
    /// `•` glyphs only and never reveal plaintext characters.
    pub fn display(&self) -> String {
        if self.masked {
            let before_chars = self.value[..self.cursor].chars().count();
            let after_chars = self.value[self.cursor..].chars().count();
            let shown_before = before_chars.min(VISIBLE_BEFORE_CURSOR);
            let shown_after = after_chars.min(VISIBLE_BEFORE_CURSOR);
            let mut out = String::new();
            if before_chars > shown_before {
                out.push('…');
            }
            for _ in 0..shown_before {
                out.push('•');
            }
            out.push('|');
            for _ in 0..shown_after {
                out.push('•');
            }
            if after_chars > shown_after {
                out.push('…');
            }
            return out;
        }
        let before = &self.value[..self.cursor];
        let start = before
            .char_indices()
            .rev()
            .nth(VISIBLE_BEFORE_CURSOR)
            .map_or(0, |(i, _)| i);
        let more = if start > 0 { "…" } else { "" };
        format!("{more}{}|{}", &before[start..], &self.value[self.cursor..])
    }

    /// Apply one keyboard or IME editing event. Returns `true` if the field
    /// contents or cursor changed.
    pub fn edit(&mut self, key: &Key) -> bool {
        let old_len = self.value.len();
        let old_cursor = self.cursor;
        let prev = self
            .value
            .floor_char_boundary(self.cursor.saturating_sub(1));
        let next = self.value.ceil_char_boundary(self.cursor + 1);
        match key {
            Key::Named(NamedKey::Backspace) => {
                if self.cursor > 0 {
                    self.value.replace_range(prev..self.cursor, "");
                    self.cursor = prev;
                }
            }
            Key::Named(NamedKey::Delete) => {
                if self.cursor < self.value.len() {
                    self.value.replace_range(self.cursor..next, "");
                }
            }
            Key::Named(NamedKey::Clear) => {
                self.value.clear();
                self.cursor = 0;
            }
            Key::Named(NamedKey::ArrowLeft) => self.cursor = prev,
            Key::Named(NamedKey::ArrowRight) => self.cursor = next,
            Key::Named(NamedKey::Home) => self.cursor = 0,
            Key::Named(NamedKey::End) => self.cursor = old_len,
            Key::Character(_) | Key::Named(NamedKey::Space) => {
                let text = key.to_text().unwrap_or_default();
                let room = self.max_bytes.saturating_sub(old_len);
                let text = &text[..text.floor_char_boundary(room)];
                self.insert(text);
            }
            _ => {}
        }
        self.value.len() != old_len || self.cursor != old_cursor
    }
}
