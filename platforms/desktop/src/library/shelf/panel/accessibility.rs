//! The same choices and cached previews that paint the current panel.
//! Only buttons with a live, unobscured target can be pressed.
use super::{
    Catalog, Choice, Hit, Input, Panel, Rect, Shelf, display_title, exchange::Action as Exchange,
};
use crate::window::accessibility::{Action, Page, label};

impl Shelf {
    fn describe_panel(&self, cat: &Catalog, panel: Panel, page: &mut Page) {
        match panel {
            Panel::Details => {
                let Some(book) = cat.selected() else { return };
                let preview = self.cache.get(&book.locations[0]);
                let path = preview
                    .and_then(|p| p.source.as_ref())
                    .unwrap_or(&book.locations[0]);
                let (format, progress) = Self::detail_labels(cat, book, preview);
                page.text(label(display_title(book)));
                page.text(label(&book.author));
                page.text(format);
                page.text(progress);
                page.text(label(
                    &path.file_name().unwrap_or_default().to_string_lossy(),
                ));
                let groups = Self::groups(cat, book);
                if !groups.is_empty() {
                    page.text(format!("Collections, {groups}"));
                }
                if let Some(location) = preview.and_then(|p| p.reading.location.as_ref()) {
                    page.text(format!("Saved passage, {}", label(location)));
                }
            }
            Panel::Devices => self.exchange.describe(cat, self.focus, page),
            Panel::Collections { assign } => {
                if assign {
                    if let Some(book) = cat.selected() {
                        page.text(label(display_title(book)));
                    }
                } else {
                    page.text("Select a collection to view its books");
                }
            }
            Panel::Manage(i) | Panel::Delete(i) => {
                if let Some(group) = cat.collections().get(i) {
                    page.text(group.name());
                }
                if matches!(panel, Panel::Delete(_)) {
                    page.text("Books and reading progress will be kept.");
                }
            }
            Panel::Edit { rename, .. } => {
                if let Some(group) = rename.and_then(|i| cat.collections().get(i)) {
                    page.text(format!("Renaming {}", group.name()));
                }
                page.field(
                    "Collection name",
                    self.field.accessible(),
                    None,
                    self.editing(),
                );
                page.text("Up to 48 characters");
            }
            Panel::Folders => {
                if let Some(folder) = self
                    .focus
                    .checked_sub(2)
                    .and_then(|i| cat.sources.folders.get(i))
                {
                    page.text(format!("Watching, {}", folder.display()));
                } else {
                    page.text(format!("Library, {}", cat.root().display()));
                }
                page.text(if cat.sources.recursive {
                    "Includes subfolders. Books stay in place."
                } else {
                    "Top level only. Books stay in place."
                });
            }
            Panel::Options => {}
        }
    }

    pub(in crate::library) fn accessible_panel(&self, cat: &Catalog) -> Page {
        let Some(panel) = self.panel else {
            return Page::default();
        };
        let mut page = Page::overlay("library-panel", self.panel_title(panel));
        // Equal titles must not authorize a new selection after a refresh.
        if let Some(book) = cat.selected() {
            page.books.push((book.locations[0].clone(), book.id));
        }
        self.describe_panel(cat, panel, &mut page);
        let rows = panel.choices(cat, &self.exchange);
        let capacity = self.capacity(panel).max(1);
        let start = self.focus / capacity * capacity;
        let visible = start..(start + capacity).min(rows.len());
        let paging = rows.len() > capacity && self.error.is_none();
        if let Some(error) = self.error {
            page.text(error);
        } else if paging {
            page.text(format!(
                "Page {} of {}",
                1 + start / capacity,
                rows.len().div_ceil(capacity)
            ));
        }
        let hits = self.hits.borrow();
        for &(Rect(left, top, w, h), hit) in hits.iter() {
            let name = match hit {
                Hit::Back if panel == (Panel::Collections { assign: true }) => "Done".into(),
                Hit::Back => "Back".into(),
                Hit::Page(Input::Previous) if paging => "Previous page".into(),
                Hit::Page(Input::Next) if paging => "Next page".into(),
                Hit::Manage(i)
                    if panel == (Panel::Collections { assign: false })
                        && visible.contains(&(i + 1)) =>
                {
                    let Some(group) = cat.collections().get(i) else {
                        continue;
                    };
                    format!("Manage collection {}", group.name())
                }
                Hit::Item(i) if visible.contains(&i) => {
                    let (name, choice) = &rows[i];
                    match choice {
                        Choice::RemoveFolder(index) => {
                            // Two folders can have the same last component.
                            let folder = &cat.sources.folders[*index];
                            page.books.push((folder.clone(), None));
                            format!("Stop watching {}", folder.display())
                        }
                        Choice::Exchange(Exchange::ToggleDeletion(_) | Exchange::Toggle(_)) => {
                            if let Some(rest) = name.strip_prefix("[x]") {
                                format!("Checked, {}", label(rest.trim()))
                            } else {
                                format!(
                                    "Unchecked, {}",
                                    label(name.trim_start_matches("[  ]").trim())
                                )
                            }
                        }
                        _ => label(name),
                    }
                }
                _ => continue,
            };
            let x = ((left + w / 2) as f32 * self.scale).round() as u16;
            let y = ((top + h / 2) as f32 * self.scale).round() as u16;
            // Match shelf_touch, including its reverse draw order at small sizes.
            if hits
                .iter()
                .rev()
                .find(|(r, _)| {
                    r.contains(
                        (x as f32 / self.scale) as i32,
                        (y as f32 / self.scale) as i32,
                    )
                })
                .map(|entry| entry.1)
                != Some(hit)
            {
                continue;
            }
            if hit == Hit::Item(self.focus) && !self.editing() {
                page.selected = page.items.len();
            }
            page.button(name, Action::Tap(x, y));
        }
        page
    }
}

#[cfg(test)]
#[test]
fn collection_edit_and_delete_expose_current_name_and_safe_default() {
    use crate::{library::tests::LibraryDir, window::WindowView};
    use sinopia_appkit::accessibility::Role;
    use sinopia_core::{Frame, touch::Gesture};
    let temp = LibraryDir::new();
    let mut app = temp.browser();
    let frame = Frame::new(640, 720, 640 * 720).unwrap();
    app.layout_shelf(&frame, 200);
    let index = app
        .catalog
        .create_collection("航海", false, &frame)
        .unwrap();
    let mut pixels = vec![0; 640 * 720];
    app.shelf.show(Some(Panel::Manage(index)));
    app.choose_item(1, &frame);
    app.paint_shelf(&mut pixels, 640, 0xffffff, 0);
    let edit = app.shelf.accessible_panel(&app.catalog);
    assert_eq!(edit.items[edit.selected], "Collection name");
    assert_eq!(
        edit.roles[edit.selected],
        Role::Input {
            value: "航海".into(),
            selection: 6..6
        }
    );
    app.panel_back();
    app.choose_item(2, &frame);
    app.paint_shelf(&mut pixels, 640, 0xffffff, 0);
    let delete = app.shelf.accessible_panel(&app.catalog);
    assert_eq!(delete.heading, "Delete collection?");
    assert!(delete.items.iter().any(|s| s == "航海"));
    assert!(
        delete
            .items
            .iter()
            .any(|s| s == "Books and reading progress will be kept.")
    );
    assert_eq!(delete.items[delete.selected], "Cancel");
    let Some(Action::Tap(x, y)) = delete.actions[delete.selected] else {
        panic!("missing cancel")
    };
    app.touch(Gesture::Tap(x, y), &frame);
    assert!(app.shelf.panel == Some(Panel::Manage(index)));
    assert_eq!(app.catalog.collections()[index].name(), "航海");
}
