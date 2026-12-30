use super::*;
use crate::window::accessibility::{Action as Ax, Page};
use sinopia_appkit::accessibility::Role;

impl Tools {
    pub(in crate::progress) fn accessible(&self, frame: &Frame, scale: u16) -> Page {
        let mut page = if let Some((entry, selection)) = self.note_draft() {
            let mut page = Page::overlay("note-edit", "Edit Note");
            page.field(
                "Note",
                Role::Field {
                    value: entry.note.clone(),
                    selection,
                },
                None,
                true,
            );
            page.text(entry.mark.excerpt.clone());
            page.button(
                format!("Color {}, change color", entry.color.label()),
                Ax::Key(NamedKey::ArrowDown),
            );
            page.button(
                if entry.shared {
                    "Included in exchange, make local"
                } else {
                    "Local only, include in exchange"
                },
                Ax::Key(NamedKey::Tab),
            );
            page.command("Save note", Command::Select);
            page.command("Cancel", Command::Back);
            page
        } else if self.panel == Some(Panel::Remove) {
            let mut page = Page::overlay("remove-mark", "Remove saved passage?");
            if let Some(entry) = self
                .selected_mark()
                .and_then(|i| self.marks.entries().get(i))
            {
                page.text(entry.mark.excerpt.clone());
                page.text(entry.note.clone());
            }
            page.command("Remove", Command::Select);
            page.command("Cancel", Command::Back);
            page
        } else {
            let focus = self.index();
            let count = self.count();
            let rows = self.rows(frame, scale);
            let first = focus / rows * rows;
            let visible = first..count.min(first + rows);
            let mut page = if self.panel == Some(Panel::Find) {
                let status = self.find.status();
                let mut page = Page::overlay("find", "Find in Book");
                if !status.is_empty() {
                    page.heading.push_str(&format!(", {status}"));
                }
                let mut role = self.find.field.accessible();
                if self.find.replace
                    && let Role::Input { value, selection } = &mut role
                {
                    *selection = 0..value.len();
                }
                page.field("Find in Book", role, None, true);
                if !self.find.waiting() {
                    for i in visible {
                        let hit = &self.find.hits()[i];
                        page.button(
                            format!(
                                "Match {}, {}{}",
                                self.find.base + i + 1,
                                if i == focus { "current, " } else { "" },
                                hit.excerpt
                            ),
                            Ax::Choose(i as isize - focus as isize),
                        );
                    }
                }
                page
            } else {
                let mut page = Page::overlay("marks", format!("Saved passages, {count}"));
                for filter in Filter::TABS {
                    page.button(
                        format!(
                            "{}{}",
                            filter.label(),
                            if self.filter == filter {
                                ", selected"
                            } else {
                                ""
                            }
                        ),
                        Ax::Reader(Action::PassageFilter(filter)),
                    );
                }
                for (i, (_, e)) in
                    visible.zip(self.filter.page(self.marks.entries(), first / rows, rows))
                {
                    page.choice(
                        format!(
                            "{} {}, {}, {}, {}",
                            e.mark.kind(),
                            i + 1,
                            e.color.label(),
                            e.mark.excerpt,
                            e.note
                        ),
                        i,
                        focus,
                    );
                }
                if count > 0 {
                    page.button("Edit selected note", Ax::Notebook);
                    page.button("Remove selected passage", Ax::Reader(Action::Remove));
                }
                if !self.marks.entries().is_empty() {
                    page.button("Export saved passages", Ax::Export);
                }
                page
            };
            if count > rows {
                page.pages();
            }
            page.close();
            page
        };
        if let Some(message) = self.message {
            page.text(message);
        }
        page
    }
}
