#[cfg(target_os = "macos")]
mod accessibility;

#[cfg(feature = "networking")]
use super::super::actions::Action;
use super::super::sources::Edit;
use super::{
    paint::{display_title, format_name, jacket, progress},
    *,
};

impl Panel {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Details => "Book details",
            Self::Devices => "Reader exchange",
            Self::Collections { assign: true } => "Add to collections",
            Self::Collections { .. } => "Collections",
            Self::Options => "Library options",
            Self::Folders => "Watched folders",
            Self::Manage(_) => "Manage collection",
            Self::Edit {
                rename: Some(_), ..
            } => "Rename collection",
            Self::Edit { .. } => "New collection",
            Self::Delete(_) => "Delete collection?",
        }
    }
}

#[derive(Clone, Copy)]
enum Choice {
    Notebook,
    Devices,
    Exchange(exchange::Action),
    Open,
    Assign,
    Favourite,
    Finished,
    #[cfg(feature = "networking")]
    Sync,
    Option(usize),
    Folders,
    Watch,
    Subfolders,
    RemoveFolder(usize),
    New,
    Toggle(usize),
    View(usize),
    Rename(usize),
    Confirm(usize),
    Delete(usize),
    Save,
    Back,
}

impl Panel {
    fn choices(self, cat: &Catalog, exchange: &exchange::Exchange) -> Vec<(String, Choice)> {
        match self {
            Panel::Devices => exchange
                .rows()
                .into_iter()
                .map(|(name, a)| (name, Choice::Exchange(a)))
                .collect(),
            Panel::Details => {
                let Some(b) = cat.selected() else {
                    return Vec::new();
                };
                let flags = cat.book_marks(b);
                let rows = vec![
                    (flags.open_action(cat.resumable(b)).into(), Choice::Open),
                    ("Edit collections…".into(), Choice::Assign),
                    (flags.favourite_action().into(), Choice::Favourite),
                    (flags.finished_action().into(), Choice::Finished),
                ];
                #[cfg(feature = "networking")]
                let rows = if format_name(b) == "EPUB" {
                    let mut rows = rows;
                    rows.push(("KOReader sync…".into(), Choice::Sync));
                    rows
                } else {
                    rows
                };

                let mut rows = rows;
                if b.id.is_some() {
                    rows.push(("Reader exchange…".into(), Choice::Devices));
                }
                rows
            }
            Panel::Options => {
                let mut rows: Vec<_> = Actions::library(cat)
                    .rows
                    .into_iter()
                    .enumerate()
                    .map(|(i, (label, _))| (label.into(), Choice::Option(i)))
                    .collect();
                rows.insert(rows.len() - 1, ("Reader exchange…".into(), Choice::Devices));
                rows.insert(rows.len() - 1, ("Watched folders…".into(), Choice::Folders));
                rows.insert(rows.len() - 1, ("Notebook".into(), Choice::Notebook));
                rows
            }
            Panel::Folders => {
                let mut rows = vec![
                    ("Watch another folder…".into(), Choice::Watch),
                    (
                        if cat.sources.recursive {
                            "Exclude subfolders"
                        } else {
                            "Include subfolders"
                        }
                        .into(),
                        Choice::Subfolders,
                    ),
                ];
                for (index, path) in cat.sources.folders.iter().enumerate() {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    rows.push((
                        format!("Stop watching   ·   {name}"),
                        Choice::RemoveFolder(index),
                    ));
                }
                rows
            }
            Panel::Collections { assign } => {
                let mut rows = vec![("+   New collection".into(), Choice::New)];
                for (index, collection) in cat.collections().iter().enumerate() {
                    let name = collection.name();
                    if assign {
                        let marked = cat
                            .selected()
                            .is_some_and(|book| cat.in_collection(index, book));
                        rows.push((
                            format!("{}   {name}", if marked { "Added  ·" } else { "+" }),
                            Choice::Toggle(index),
                        ));
                    } else {
                        rows.push((
                            format!("{name}   ·   {}", collection.len()),
                            Choice::View(index),
                        ));
                    }
                }
                rows
            }
            Panel::Manage(i) => vec![
                ("View books".into(), Choice::View(i)),
                ("Rename…".into(), Choice::Rename(i)),
                ("Delete collection…".into(), Choice::Confirm(i)),
            ],
            Panel::Delete(i) => vec![
                ("Cancel".into(), Choice::Back),
                ("Delete collection".into(), Choice::Delete(i)),
            ],
            Panel::Edit { .. } => vec![
                ("Save".into(), Choice::Save),
                ("Cancel".into(), Choice::Back),
            ],
        }
    }
}

impl Shelf {
    fn capacity(&self, p: Panel) -> usize {
        if p == Panel::Folders {
            // Four controls and the pager fit even at the minimum 360 pt height.
            self.panel_rows.saturating_sub(1).max(4)
        } else if p == Panel::Devices && self.exchange.paging() {
            self.panel_rows.saturating_sub(2).max(3)
        } else if p == Panel::Devices {
            4
        } else if p == Panel::Details {
            6
        } else {
            self.panel_rows
        }
    }

    fn detail_labels(
        cat: &Catalog,
        b: &paint::Volume,
        preview: Option<&cache::Preview>,
    ) -> (String, String) {
        let reading = preview.map(|p| &p.reading);
        let mut format = format_name(b).to_string();
        if let Some(bytes) = preview.and_then(|p| p.bytes) {
            format.push_str(&format!("   ·   {} KB", bytes.div_ceil(1024)));
        }
        if b.locations.len() > 1 {
            format.push_str(&format!("   ·   {} copies", b.locations.len()));
        }
        let (mut label, _) = progress(cat, b, preview);
        if let Some(total) = reading.and_then(|r| r.chapters) {
            if let Some(n) = reading.and_then(|r| r.chapter) {
                label.push_str(&format!("   ·   Chapter {n} of {total}"));
            } else {
                label.push_str(&format!("   ·   {total} chapters"));
            }
        }
        (format, label)
    }

    fn groups(cat: &Catalog, b: &paint::Volume) -> String {
        cat.collections()
            .iter()
            .enumerate()
            .filter(|(i, _)| cat.in_collection(*i, b))
            .map(|(_, group)| group.name())
            .collect::<Vec<_>>()
            .join("  ·  ")
    }

    fn draw_details(
        &self,
        cat: &Catalog,
        c: &mut Canvas<'_>,
        x: i32,
        width: i32,
        top: i32,
        bottom: i32,
    ) {
        let Some(b) = cat.selected() else { return };
        let preview = self.cache.get(&b.locations[0]);
        let path = preview
            .and_then(|p| p.source.as_ref())
            .unwrap_or(&b.locations[0]);
        let reading = preview.map(|p| &p.reading);
        let available = bottom - top;
        let height = (available - 12).min(width * 3 / 5).min(285);
        jacket(
            c,
            Rect(x, top + 4, height * 2 / 3, height),
            b,
            preview.and_then(|p| p.cover.as_ref()),
            c.paper,
        );
        let gap = height * 2 / 3 + 16;
        let left = x + gap;
        let span = width - gap;
        let title_size = if span > 280 { 24 } else { 18 };
        c.text(
            Rect(left, top, span, 28),
            display_title(b),
            title_size,
            Face::Strong,
            c.ink,
            false,
        );
        c.label(Rect(left, top + 29, span, 20), &b.author, 15, c.muted);
        let (format, label) = Self::detail_labels(cat, b, preview);
        c.label(Rect(left, top + 52, span, 20), &format, 13, c.muted);
        c.text(
            Rect(left, top + 77, span, 20),
            &label,
            13,
            Face::Strong,
            c.accent,
            false,
        );
        if available > 125 {
            c.label(
                Rect(left, top + 102, span, 20),
                &path.file_name().unwrap_or_default().to_string_lossy(),
                13,
                c.muted,
            );
        }
        if available > 155 {
            let groups = Self::groups(cat, b);
            if !groups.is_empty() {
                c.label(Rect(left, top + 130, span, 20), &groups, 13, c.ink);
            }
        }
        Self::excerpt(c, reading, x, width, top + height.max(155) + 15, bottom);
    }

    fn excerpt(
        c: &mut Canvas<'_>,
        reading: Option<&super::super::reading::Reading>,
        x: i32,
        width: i32,
        mut y: i32,
        bottom: i32,
    ) {
        if let Some(location) = reading.and_then(|r| r.location.as_ref())
            && y + 49 <= bottom
        {
            c.text(
                Rect(x, y, width, 20),
                "Saved passage",
                13,
                Face::Strong,
                c.muted,
                false,
            );
            y += 27;
            let mut excerpt = location.clone();
            if excerpt.chars().count() >= 95
                && let Some(last) = excerpt.rfind(' ')
            {
                excerpt.truncate(last);
                excerpt.push('…');
            }
            let mut rest = excerpt.trim();
            while !rest.is_empty() && y + 22 <= bottom {
                // Leave the last line to Canvas so it can ellipsize the remainder.
                let end = if y + 45 > bottom {
                    rest.len()
                } else {
                    c.line_end(rest, width, 17, Face::Serif)
                };
                c.text(
                    Rect(x, y, width, 22),
                    rest[..end].trim_end(),
                    17,
                    Face::Serif,
                    c.ink,
                    false,
                );
                rest = rest[end..].trim_start();
                y += 23;
            }
        }
    }

    /// The inspector borrows exactly the same cached jacket and saved
    /// passage as Details. Changing keyboard focus never opens another file.
    pub(super) fn inspector(&self, cat: &Catalog, c: &mut Canvas<'_>, span: i32) {
        let Some(book) = cat.selected() else { return };
        let preview = self.cache.get(&book.locations[0]);
        let flags = cat.book_marks(book);
        let left = c.w - span;
        let x = left + 16;
        let width = span - 40;
        let top = 144;
        let bottom = c.h - 58;
        c.rect(Rect(left - 9, top, 1, bottom - top), 0, c.line);
        let height = (bottom - top - 320).clamp(120, 245);
        let cover = Rect(
            x + (width - height * 2 / 3) / 2,
            top + 6,
            height * 2 / 3,
            height,
        );
        jacket(
            c,
            cover,
            book,
            preview.and_then(|p| p.cover.as_ref()),
            c.paper,
        );
        let mut y = top + height + 21;
        let title = display_title(book);
        let end = c.line_end(title, width, 23, Face::Serif);
        c.text(
            Rect(x, y, width, 27),
            &title[..end],
            23,
            Face::Serif,
            c.ink,
            true,
        );
        y += 28;
        if end < title.len() {
            c.text(
                Rect(x, y, width, 25),
                title[end..].trim_start(),
                21,
                Face::Serif,
                c.ink,
                true,
            );
            y += 25;
        }
        let (format, status) = Self::detail_labels(cat, book, preview);
        for (text, color) in [
            (&book.author, c.muted),
            (&format, c.muted),
            (&status, c.accent),
        ] {
            if !text.is_empty() {
                c.text(Rect(x, y, width, 21), text, 14, Face::Body, color, true);
                y += 21;
            }
        }
        y += 15;
        let available = matches!(
            book.availability,
            sinopia_storage::library::Availability::Available
                | sinopia_storage::library::Availability::Unchecked
        );
        if available {
            let saved = cat.resumable(book) || preview.is_some_and(|p| p.reading.percent.is_some());
            c.button(
                Rect(x, y, width, 38),
                flags.open_action(saved),
                true,
                Hit::ReadSelected,
            );
            y += 47;
            let half = (width - 8) / 2;
            c.button(
                Rect(x, y, half, 34),
                flags.favourite_action(),
                false,
                Hit::ToggleFavourite,
            );
            c.button(
                Rect(x + half + 8, y, half, 34),
                flags.finished_action(),
                false,
                Hit::ToggleFinished,
            );
            y += 43;
        }
        c.button(Rect(x, y, width, 34), "Book details", false, Hit::Details);
        Self::excerpt(c, preview.map(|p| &p.reading), x, width, y + 56, bottom);
    }

    pub(super) fn draw_panel(&self, cat: &Catalog, c: &mut Canvas<'_>, panel: Panel) {
        let width = (c.w - 32).min(570);
        let x = (c.w - width) / 2;
        let top = ((c.h - 715) / 2).max(12);
        let bottom = c.h - top;
        c.text(
            Rect(x, top, width - 75, 36),
            self.panel_title(panel),
            if width < 365 { 21 } else { 26 },
            Face::Serif,
            c.ink,
            false,
        );
        c.button(
            Rect(x + width - 63, top + 3, 63, 30),
            if matches!(panel, Panel::Collections { assign: true }) {
                "Done"
            } else {
                "Back"
            },
            false,
            Hit::Back,
        );
        c.rect(Rect(x, top + 44, width, 1), 0, c.line);
        let mut y = top + 60;
        let mut cols = 1;
        match panel {
            Panel::Details => {
                cols = 2;
                let start = bottom - 147;
                self.draw_details(cat, c, x, width, y, start);
                y = start;
            }
            Panel::Collections { assign } => {
                let subtitle = if assign {
                    cat.selected().map_or("", |b| &b.title)
                } else {
                    "Select a collection to view its books"
                };
                c.label(Rect(x, y, width, 22), subtitle, 14, c.muted);
                y += 34;
            }
            Panel::Manage(i) | Panel::Delete(i) => {
                c.text(
                    Rect(x, y, width, 26),
                    cat.collections()[i].name(),
                    17,
                    Face::Strong,
                    c.ink,
                    false,
                );
                y += 34;
                if matches!(panel, Panel::Delete(_)) {
                    c.label(
                        Rect(x, y, width, 20),
                        "Books and reading progress will be kept.",
                        14,
                        c.muted,
                    );
                    y += 40;
                }
            }
            Panel::Edit { .. } => {
                c.rect(Rect(x, y, width, 42), 8, c.accent);
                c.rect(Rect(x + 2, y + 2, width - 4, 38), 6, c.paper);
                let field = self.field.field();
                c.label(
                    Rect(x + 12, y, width - 24, 42),
                    field.strip_prefix("Search   ").unwrap_or(&field),
                    16,
                    c.ink,
                );
                c.label(
                    Rect(x, y + 50, width, 24),
                    "Up to 48 characters",
                    13,
                    c.muted,
                );
                y += 87;
                cols = 2;
            }
            Panel::Devices => {
                y += self.exchange.draw(cat, c, x, y, width, self.focus);
            }
            Panel::Folders => {
                let selected = self
                    .focus
                    .checked_sub(2)
                    .and_then(|i| cat.sources.folders.get(i));
                let (caption, path) =
                    selected.map_or(("Library", cat.root()), |p| ("Watching", p.as_path()));
                c.label(
                    Rect(x, y, width, 22),
                    &format!("{caption}   ·   {}", path.display()),
                    14,
                    c.muted,
                );
                c.label(
                    Rect(x, y + 25, width, 22),
                    if cat.sources.recursive {
                        "Includes subfolders. Books stay in place."
                    } else {
                        "Top level only. Books stay in place."
                    },
                    14,
                    c.muted,
                );
                y += 62;
            }
            Panel::Options => {}
        }
        let rows = panel.choices(cat, &self.exchange);
        let capacity = self.capacity(panel);
        let start = self.focus / capacity * capacity;
        for (i, (label, action)) in rows.iter().enumerate().skip(start).take(capacity) {
            let n = (i - start) as i32;
            let w = (width + 8) / cols - 8;
            let r = Rect(x + (n % cols) * (w + 8), y + (n / cols) * 42, w, 36);
            if matches!(panel, Panel::Collections { assign: false })
                && let Choice::View(group) = action
            {
                c.button(
                    Rect(r.0, r.1, r.2 - 46, 36),
                    label,
                    self.focus == i,
                    Hit::Item(i),
                );
                c.more(Rect(r.0 + r.2 - 40, r.1, 40, 36), Hit::Manage(*group));
            } else {
                c.button(r, label, self.focus == i, Hit::Item(i));
            }
        }
        if let Some(error) = self.error {
            c.label(Rect(x, bottom - 24, width, 22), error, 13, c.accent);
        } else if rows.len() > capacity {
            c.button(
                Rect(x, bottom - 32, 80, 30),
                "Previous",
                false,
                Hit::Page(Input::Previous),
            );
            c.button(
                Rect(x + width - 80, bottom - 32, 80, 30),
                "Next",
                false,
                Hit::Page(Input::Next),
            );
            c.text(
                Rect(x + 80, bottom - 32, width - 160, 30),
                &format!(
                    "{} / {}",
                    1 + self.focus / capacity,
                    rows.len().div_ceil(capacity)
                ),
                13,
                Face::Body,
                c.muted,
                true,
            );
        } else if matches!(panel, Panel::Collections { assign: false }) && rows.len() > 1 {
            c.label(
                Rect(x, bottom - 24, width, 22),
                "Use … or → to rename or delete",
                13,
                c.muted,
            );
        }
    }
}

impl<'a, F: FnMut(&Path, &Frame, u16, Option<sinopia_core::BookId>) -> Result<Opened<'a>>>
    Browser<'a, F>
{
    pub(super) fn panel_back(&mut self) -> Change {
        #[cfg(feature = "networking")]
        if self.stop_pending() {
            return Change::Redraw;
        }
        if self.shelf.exchange.back() {
            self.shelf.focus = 0;
            return Change::Redraw;
        }
        let next = match self.shelf.panel {
            Some(Panel::Folders) => Some(Panel::Options),
            Some(Panel::Collections { assign: true }) => Some(Panel::Details),
            Some(Panel::Manage(_)) => Some(Panel::Collections { assign: false }),
            Some(Panel::Edit {
                assign,
                rename: None,
            }) => Some(Panel::Collections { assign }),
            Some(
                Panel::Edit {
                    rename: Some(i), ..
                }
                | Panel::Delete(i),
            ) => Some(Panel::Manage(i)),
            _ => None,
        };
        self.shelf.show(next);
        Change::Closed
    }
    pub(in crate::library) fn panel_command(&mut self, cmd: Command, frame: &Frame) -> Change {
        let Some(p) = self.shelf.panel else {
            return Change::None;
        };
        let i = self.shelf.focus;
        let count = p.choices(&self.catalog, &self.shelf.exchange).len();
        let cap = self.shelf.capacity(p);
        let step = if p == Panel::Details { 2 } else { 1 };
        let next = match cmd {
            Command::Back => return self.panel_back(),
            Command::Select => return self.choose_item(i, frame),
            Command::Up => i.saturating_sub(step),
            Command::Down => i + step,
            Command::Turn(Input::Next) => i + cap,
            Command::Turn(Input::Previous) => i.saturating_sub(cap),
            Command::Left => i.saturating_sub(1),
            Command::Right if matches!(p, Panel::Collections { assign: false }) && i > 0 => {
                self.shelf.show(Some(Panel::Manage(i - 1)));
                return Change::Redraw;
            }
            Command::Right => i + 1,
            _ => return Change::None,
        };
        self.shelf.focus = next.min(count.saturating_sub(1));
        self.shelf.error = None;
        Change::Redraw
    }

    pub(super) fn choose_item(&mut self, i: usize, frame: &Frame) -> Change {
        let Some(panel) = self.shelf.panel else {
            return Change::None;
        };
        let Some(&(_, action)) = panel.choices(&self.catalog, &self.shelf.exchange).get(i) else {
            return Change::None;
        };
        let cat = &mut self.catalog;
        let shelf = &mut self.shelf;
        let choice = match action {
            Choice::Notebook => {
                shelf.show(None);
                return self.show_notebook();
            }
            Choice::Devices => return self.show_exchange(),
            Choice::Exchange(action) => return self.exchange_action(action, frame),
            Choice::Back => return self.panel_back(),
            Choice::Open => {
                shelf.show(None);
                return self.select(frame);
            }
            Choice::Folders => Some(Panel::Folders),
            Choice::Watch | Choice::Subfolders | Choice::RemoveFolder(_) => {
                let edit = match action {
                    Choice::Subfolders => Edit::ToggleSubfolders,
                    Choice::RemoveFolder(index) => Edit::Remove(cat.sources.folders[index].clone()),
                    _ => {
                        #[cfg(target_os = "macos")]
                        if sinopia_appkit::choose_watch_folder() {
                            return Change::None;
                        }
                        match (self.pick_folder)() {
                            crate::launcher::Picked::Path(path) => Edit::Watch(path),
                            crate::launcher::Picked::Cancelled => return Change::None,
                            crate::launcher::Picked::Unavailable => {
                                shelf.error = Some("Folder picker unavailable");
                                return Change::Redraw;
                            }
                        }
                    }
                };
                if let Err(error) = self.edit_sources(edit) {
                    self.shelf.error = Some(error);
                }
                return Change::Redraw;
            }
            Choice::Option(index) => {
                shelf.show(None);
                self.actions = Some(Actions::library(cat));
                return self.choose_action(index, frame);
            }
            #[cfg(feature = "networking")]
            Choice::Sync => {
                let menu = Actions::book(cat);
                let Some(index) = menu
                    .rows
                    .iter()
                    .position(|(_, a)| matches!(a, Action::SyncProgress))
                else {
                    return Change::None;
                };
                shelf.show(None);
                self.actions = Some(menu);
                return self.choose_action(index, frame);
            }
            Choice::Favourite | Choice::Finished => {
                let mark = if matches!(action, Choice::Favourite) {
                    Mark::Favourite
                } else {
                    Mark::Finished
                };
                cat.toggle_mark(mark, frame);
                None
            }
            Choice::Assign => Some(Panel::Collections { assign: true }),
            Choice::Toggle(index) => {
                shelf.focus = i;
                shelf.error = cat.toggle_collection(index, frame).err();
                if cat.active_collection() == Some(index) && shelf.error.is_none() {
                    shelf.show(None);
                }
                return Change::Redraw;
            }
            Choice::View(index) => {
                cat.clear_filters();
                cat.set_collection(Some(index));
                None
            }

            Choice::New => Some(Panel::Edit {
                rename: None,
                assign: panel == Panel::Collections { assign: true },
            }),
            Choice::Rename(index) => {
                shelf.show(Some(Panel::Edit {
                    rename: Some(index),
                    assign: false,
                }));
                shelf
                    .field
                    .edit(&Key::Character(cat.collections()[index].name().into()));
                return Change::Redraw;
            }
            Choice::Confirm(index) => Some(Panel::Delete(index)),
            Choice::Delete(index) => {
                if let Err(error) = cat.delete_collection(index) {
                    shelf.error = Some(error);
                    return Change::Redraw;
                }
                Some(Panel::Collections { assign: false })
            }
            Choice::Save => {
                let Panel::Edit { rename, assign } = panel else {
                    return Change::None;
                };
                let name = shelf.field.query();
                let result = match rename {
                    Some(index) => cat.rename_collection(index, name).map(|_| index),
                    None => cat.create_collection(name, assign, frame),
                };
                match result {
                    Err(error) => {
                        shelf.error = Some(error);
                        return Change::Redraw;
                    }
                    Ok(index) => {
                        if !assign && rename.is_none() {
                            cat.clear_filters();
                            cat.set_collection(Some(index));
                            None
                        } else {
                            Some(Panel::Collections { assign })
                        }
                    }
                }
            }
        };
        shelf.show(choice);
        Change::Redraw
    }
}
