//! Build the assistive view from the same overlay that receives the next
//! command. No background scan, lookup, pagination or storage access here.
use super::*;
use crate::window::accessibility::{Action, Page};
use sinopia_appkit::accessibility::Role;

impl<S: DesktopStore<Error: Display>, F: EventSink> ReadingView<'_, S, F> {
    pub(super) fn accessible_overlay(&self, frame: &Frame) -> Page {
        if self.recovery.prompt.is_some() {
            return self.recovery.accessible();
        }
        if let Some(note) = &self.navigation.note {
            let note = note.borrow();
            let mut page = Page::overlay("preview", note.title());
            if note.text().is_empty() {
                for (i, name) in note.items().enumerate() {
                    page.choice(format!("Link {}, {name}", i + 1), i, note.selected());
                }
            } else {
                page.text(note.text());
                if note.truncated() {
                    page.text("Preview truncated");
                }
                if note.target().is_some() {
                    page.command("Go to passage", Command::Select);
                }
                if note.items().next().is_some() {
                    page.command("Nested links", Command::Menu);
                }
            }
            page.close();
            return page;
        }
        if let Some(image) = &self.navigation.image {
            let mut page = Page::overlay(
                "illustration",
                format!("Illustration, {}, zoom {} times", image.caption, image.zoom),
            );
            page.command("Change zoom", Command::Select);
            page.close();
            return page;
        }
        if let Some(panel) = &self.destination {
            let mut page = Page::overlay("destination", format!("Go to, {}", panel.status()));
            if !panel.busy() {
                let at = panel.input.len();
                page.field(
                    "Book page, chapter page or percentage",
                    Role::Input {
                        value: panel.input.clone(),
                        selection: at..at,
                    },
                    None,
                    true,
                );
                page.command("Go", Command::Select);
            }
            page.close();
            return page;
        }
        if self.tools.open() {
            return self.tools.accessible(frame, self.screen.scale_percent());
        }
        if let Some(panel) = &self.advanced {
            return panel.accessible();
        }
        if let Some(summary) = &self.summary {
            let mut page = Page::overlay("statistics", summary.title());
            page.command("Book", Command::Up);
            page.command("This session", Command::Down);
            page.close();
            return page;
        }
        if self.toc.is_open() {
            return self
                .navigation
                .accessible_list(&self.toc, &self.screen, frame);
        }
        if self.overlay.is_open() {
            let word = self
                .overlay
                .selected_word(self.screen.reader())
                .unwrap_or_default();
            let source = self
                .dictionary_title()
                .unwrap_or_else(|| "Dictionary".into());
            let mut page = Page::overlay("lookup", format!("{source}, {word}"));
            if self.lookup.pending() {
                page.command("Cancel lookup", Command::Back);
                page.button("Change dictionary", Action::Dictionary);
                return page;
            }
            if let Some(body) = self.overlay.definition() {
                page.text(body);
                if self.overlay.selected_word(self.screen.reader()).is_some() {
                    page.command("Return to word", Command::Select);
                }
            } else {
                page.command("Previous word", Command::Left);
                page.command("Next word", Command::Right);
                page.command("Look up", Command::Select);
            }
            if self.dictionary.is_some() {
                page.button("Change dictionary", Action::Dictionary);
            }
            page.close();
            return page;
        }
        let mut page = Page::overlay("typography", "Text and layout");
        if let Some((draft, i)) = self.screen.menu_draft() {
            let label = match i {
                0 => format!("Size {} pixels", draft.style.font_size),
                1 => {
                    use sinopia_core::controls::TypeCatalog;
                    self.typography.map_or_else(
                        || format!("Font {}", draft.font + 1),
                        |catalog| format!("Font {}", catalog.font_name(draft.font)),
                    )
                }
                2 => format!("Margins {} pixels", draft.style.margin),
                3 => format!("Line gap {} pixels", draft.style.line_gap),
                4 => "Apply".to_owned(),
                _ => "Cancel".to_owned(),
            };
            page.adjustments(label, i < 4);
        } else if let Some(size) = self.screen.menu_size() {
            page.adjustments(format!("Size {size} pixels"), true);
        }
        page
    }
}
