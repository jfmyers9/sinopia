//! The draft owns its selection, including across a resize. Commit before
//! dismissing it, so a write failure leaves the note available for editing.
use super::{Change, EventSink, Frame, Gesture, Key, NamedKey, Panel, ReadingView, Tools};
use crate::notebook::{Color, Entry, MAX_NOTE_BYTES};
use crate::window::WindowView;
use sinopia_core::controls::labels::draw;
use sinopia_fonts::{SANS, SERIF};
use std::fmt::Display;
#[cfg(any(target_os = "macos", test))]
use std::io::{self, Write};

pub(super) const COLORS: [Color; 4] = [Color::Yellow, Color::Green, Color::Blue, Color::Pink];

pub(super) struct Draft {
    index: Option<usize>,
    row: Entry,
    cursor: usize,
}

impl Tools {
    pub(crate) fn note_open(&self) -> bool {
        self.note.is_some()
    }
    pub(crate) fn showing_marks(&self) -> bool {
        self.note.is_none() && self.panel == Some(Panel::Marks)
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn take_export(&mut self) -> bool {
        std::mem::take(&mut self.export_requested)
    }
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn export(
        &self,
        file: &mut std::fs::File,
        reader: &sinopia_core::TextReader<'_>,
        fallback: Option<&str>,
    ) -> io::Result<usize> {
        if !self.showing_marks() {
            return Err(io::Error::other("Open Saved Passages first."));
        }
        let title = reader.title().or(fallback).unwrap_or("Untitled");
        writeln!(file, "# Sinopia Notebook\n")?;
        for row in self.marks.entries() {
            // Device records have short captions. Recover the quotation from
            // the same open book, keeping unavailable previews clearly marked.
            let mut entry = row.clone();
            if let Some(end) = entry.mark.end
                && entry.quote.is_empty()
            {
                entry.quote = crate::progress::passage::quotation(reader, entry.mark.start, end)
                    .unwrap_or_default();
            }
            crate::notebook_export::write_entry(file, title, reader.book_id(), &entry)?;
        }
        Ok(self.marks.entries().len())
    }
}

impl<S: crate::progress::DesktopStore<Error: Display>, F: EventSink> ReadingView<'_, S, F> {
    pub(in crate::progress) fn edit_note(&mut self) -> Change {
        let from_list = self.tools.showing_marks();
        if !self.session.accepts_input()
            || self.session.occluded()
            || !from_list && self.menu_open()
        {
            return Change::None;
        }
        let index = from_list.then_some(self.tools.mark_index);
        let (index, row) = match self.tools.marks.draft(&self.screen, index, true) {
            Ok(pair) => pair,
            Err(message) => return self.feedback(message),
        };
        self.tools.message = None;
        self.tools.note = Some(Draft {
            index,
            cursor: row.note.len(),
            row,
        });
        if from_list {
            Change::Redraw
        } else {
            self.overlay_changed(Change::Opened)
        }
    }

    pub(super) fn finish_note(&mut self, save: bool) -> Change {
        let Some(draft) = self.tools.note.as_ref() else {
            return Change::None;
        };
        if save && let Err(error) = self.tools.marks.save(draft.index, &draft.row) {
            return self.feedback(error);
        }
        self.tools.note = None;
        self.tools.message = None;
        if save {
            self.tools.clear(&mut self.screen);
            self.tools.refresh(&mut self.screen);
            if !self.tools.showing_marks() {
                self.tools.message = Some("Passage saved");
            }
        }
        if self.tools.showing_marks() {
            Change::Redraw
        } else {
            self.overlay_changed(Change::Closed)
        }
    }

    pub(super) fn note_input(&mut self, key: &Key) -> Change {
        let Some(draft) = self.tools.note.as_mut() else {
            return Change::None;
        };
        self.tools.message = None;
        let text = &mut draft.row.note;
        let at = draft.cursor;
        let previous = text[..at].char_indices().next_back().map_or(0, |(i, _)| i);
        let next = text[at..]
            .chars()
            .next()
            .map_or(at, |ch| at + ch.len_utf8());
        match key {
            Key::Named(NamedKey::Escape) => return self.finish_note(false),
            Key::Named(NamedKey::Enter) => return self.finish_note(true),
            Key::Named(NamedKey::Tab) => draft.row.shared = !draft.row.shared,
            Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                let i = COLORS
                    .iter()
                    .position(|&c| c == draft.row.color)
                    .unwrap_or_default();
                draft.row.color = COLORS[(i + if *key == Key::Named(NamedKey::ArrowUp) {
                    3
                } else {
                    1
                }) % 4];
            }
            Key::Named(NamedKey::ArrowLeft) => draft.cursor = previous,
            Key::Named(NamedKey::ArrowRight) => draft.cursor = next,
            Key::Named(NamedKey::Home) => draft.cursor = 0,
            Key::Named(NamedKey::End) => draft.cursor = text.len(),
            Key::Named(NamedKey::Delete) => {
                text.drain(at..next);
            }
            Key::Named(NamedKey::Backspace) => {
                text.drain(previous..at);
                draft.cursor = previous;
            }
            Key::Named(NamedKey::Clear) => {
                text.clear();
                draft.cursor = 0;
            }
            Key::Character(_) | Key::Named(NamedKey::Space) => {
                let input = if let Key::Character(value) = key {
                    value.as_str()
                } else {
                    " "
                };
                if input.len() > MAX_NOTE_BYTES - text.len() || input.contains('\0') {
                    return self.feedback("Note limit is 4,096 bytes.");
                }
                if text.try_reserve(input.len()).is_err() {
                    return self.feedback("Not enough memory.");
                }
                text.insert_str(at, input);
                draft.cursor += input.len();
            }
            _ => return Change::None,
        }
        Change::Redraw
    }

    pub(super) fn note_touch(&mut self, gesture: Gesture, frame: &Frame) -> Change {
        let Some(draft) = self.tools.note.as_mut() else {
            return Change::None;
        };
        let Gesture::Tap(x, y) = gesture else {
            return Change::None;
        };
        let (x, y) = (usize::from(x), usize::from(y));
        let u = unit(frame, self.screen.scale_percent());
        let bottom = frame.height();
        if bottom < 25 || frame.width() < 26 || x >= frame.width() || y >= bottom {
            return Change::None;
        }
        if y >= bottom - 3 * u {
            return self.finish_note(x >= frame.width() / 2);
        }
        if y >= bottom - 6 * u {
            draft.row.shared = !draft.row.shared;
        } else if y >= bottom - 9 * u {
            draft.row.color = COLORS[(x * 4 / frame.width()).min(3)];
        } else {
            return Change::None;
        }
        self.tools.message = None;
        Change::Redraw
    }
}

pub(super) fn unit(frame: &Frame, scale: u16) -> usize {
    (usize::from(scale) * 16 / 100)
        .min(frame.width() / 26)
        .min(frame.height() / 25)
        .max(1)
}

impl Draft {
    pub(super) fn draw(&self, frame: &mut Frame, scale: u16, message: Option<&str>) {
        frame.clear();
        let u = unit(frame, scale);
        let w = frame.width();
        let h = frame.height();
        if h < 25 || w < 26 {
            return;
        }
        let edge = w - u;
        let title = if self.row.mark.end.is_some() {
            "Highlight"
        } else {
            "Bookmark"
        };
        draw(frame, SERIF, title, u, u, 2 * u, edge);
        let mut quote = if self.row.quote.is_empty() {
            &self.row.mark.excerpt[..]
        } else {
            &self.row.quote[..]
        };
        for i in 0..3 {
            let n = draw(
                frame,
                SERIF,
                quote,
                u,
                4 * u + i * 3 * u / 2,
                5 * u / 4,
                edge,
            );
            quote = quote[n..].trim_start();
        }
        draw(frame, SANS, "Personal note", u, 9 * u, u, edge);
        let count = format!("{} / {MAX_NOTE_BYTES}", self.row.note.len());
        draw(
            frame,
            SANS,
            &count,
            edge.saturating_sub(6 * u),
            9 * u,
            u,
            edge,
        );
        let last = h - 10 * u;
        super::list::fill(frame, u / 2, 10 * u + u / 2, last - 10 * u - u / 2, 239);
        let mut display = self.row.note.clone();
        display.insert(self.cursor, '│');
        if self.row.note.is_empty() {
            display.push_str("  Write a note…");
        }
        let mut text = &display[..];
        // Keep the caret in view. Lay out only the bounded draft.
        let size = 5 * u / 4;
        let lines = ((last - 11 * u) / (3 * u / 2)).max(1);
        let mut starts = Vec::new();
        let mut offset = 0;
        while offset <= self.cursor {
            starts.push(offset);
            let len =
                sinopia_core::controls::labels::measure(SANS, &display[offset..], size, edge - u);
            if len == 0 {
                break;
            }
            offset += len;
        }
        if starts.len() > lines {
            text = &display[starts[starts.len() - lines]..];
        }
        for i in 0..lines {
            let len = draw(frame, SANS, text, u, 11 * u + i * (3 * u / 2), size, edge);
            text = &text[len..];
            if text.is_empty() {
                break;
            }
        }
        let choice = format!("Color    ↑ ↓     ·     {}", self.row.color.label());
        draw(frame, SANS, &choice, u, last, u, edge);
        for (i, color) in COLORS.iter().enumerate() {
            let left = i * w / 4;
            let right = (i + 1) * w / 4;
            if self.row.color == *color {
                for y in h - 9 * u..h - 7 * u {
                    for x in left + u / 3..right - u / 3 {
                        let border = y >= h - 7 * u - (u / 6).max(1);
                        frame.set_gray(x, y, if border { 32 } else { 202 });
                    }
                }
            }
            draw(
                frame,
                SANS,
                color.label(),
                left + u,
                h - 9 * u + u / 2,
                u,
                right,
            );
        }
        let scope = if self.row.shared {
            "In exchange list   ·   Tab to change"
        } else {
            "Local only   ·   Tab to change"
        };
        draw(frame, SANS, scope, u, h - 6 * u, u, edge);
        draw(
            frame,
            SANS,
            message.unwrap_or("Notes and colors stay local."),
            u,
            h - 4 * u,
            u,
            edge,
        );
        super::list::fill(frame, u, h - 3 * u, 1, 175);
        draw(frame, SANS, "Esc   Cancel", u, h - 2 * u, u, w / 2);
        draw(
            frame,
            SANS,
            "Enter   Save",
            edge.saturating_sub(6 * u),
            h - 2 * u,
            u,
            edge,
        );
    }
}
