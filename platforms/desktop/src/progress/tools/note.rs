//! The draft owns its selection, including across a resize. Commit before
//! dismissing it, so a write failure leaves the note available for editing.
use super::{Change, EventSink, Frame, Gesture, Key, NamedKey, Panel, ReadingView, Tools};
use crate::notebook::{Color, Entry, MAX_NOTE_BYTES};
use crate::window::{NoteEdit, WindowView};
mod edit;
mod field;
use sinopia_core::controls::labels::draw;
use sinopia_fonts::{SANS, SERIF};
use std::fmt::Display;
#[cfg(any(target_os = "macos", test))]
use std::io::{self, Write};

pub(super) const COLORS: [Color; 4] = [Color::Yellow, Color::Green, Color::Blue, Color::Pink];

pub(super) struct Draft {
    index: Option<usize>,
    row: Entry,
    editor: edit::Editor,
    first_line: std::cell::Cell<usize>,
}

impl Tools {
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn note_draft(&self) -> Option<(&Entry, std::ops::Range<usize>)> {
        let draft = self.note.as_ref()?;
        Some((&draft.row, draft.range()))
    }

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
        let mut output = io::BufWriter::with_capacity(64 << 10, file);
        writeln!(output, "# Sinopia Notebook\n")?;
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
            crate::notebook_export::write_entry(&mut output, title, reader.book_id(), &entry)?;
        }
        output.flush()?;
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
        let index = if from_list {
            let Some(i) = self.tools.selected_mark() else {
                return Change::None;
            };
            Some(i)
        } else {
            None
        };
        let (index, row) = match self.tools.marks.draft(&self.screen, index, true) {
            Ok(pair) => pair,
            Err(message) => return self.feedback(message),
        };
        self.tools.message = None;
        self.tools.layout.set(None);
        self.tools.note = Some(Draft::new(index, row));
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

    pub(super) fn note_edit(&mut self, edit: NoteEdit) -> Change {
        let Some(draft) = self.tools.note.as_mut() else {
            return Change::None;
        };
        self.tools.message = draft.apply(edit, super::copy).err();
        Change::Redraw
    }

    pub(super) fn note_input(&mut self, key: &Key) -> Change {
        let Some(draft) = self.tools.note.as_mut() else {
            return Change::None;
        };
        self.tools.message = match key {
            Key::Named(NamedKey::Escape) => return self.finish_note(false),
            Key::Named(NamedKey::Enter) => return self.finish_note(true),
            Key::Named(NamedKey::Tab) => draft.toggle_share(),
            Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                draft.cycle_color(*key == Key::Named(NamedKey::ArrowUp))
            }
            Key::Named(
                key @ (NamedKey::ArrowLeft | NamedKey::ArrowRight | NamedKey::Home | NamedKey::End),
            ) => draft.apply(
                NoteEdit::Move {
                    key: *key,
                    extend: false,
                    word: false,
                },
                super::copy,
            ),
            Key::Named(NamedKey::Delete) => draft.delete(false, false),
            Key::Named(NamedKey::Backspace) => draft.delete(true, false),
            Key::Named(NamedKey::Clear) => draft.clear(),
            Key::Named(NamedKey::Space) => draft.insert(" "),
            Key::Character(value) => draft.insert(value),
            _ => return Change::None,
        }
        .err();
        Change::Redraw
    }

    pub(super) fn note_drag(&mut self, from: (u16, u16), to: (u16, u16), frame: &Frame) -> Change {
        let Some(draft) = self.tools.note.as_mut() else {
            return Change::None;
        };
        let u = unit(frame, self.screen.scale_percent());
        if !draft.select_points(from, to, frame, u) {
            return Change::None;
        }
        self.tools.message = None;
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
        self.tools.message = if y >= bottom - 6 * u {
            draft.toggle_share().err()
        } else if y >= bottom - 9 * u {
            draft
                .set_color(COLORS[(x * 4 / frame.width()).min(3)])
                .err()
        } else {
            return self.note_drag((x as u16, y as u16), (x as u16, y as u16), frame);
        };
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
        self.draw_field(frame, u);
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
