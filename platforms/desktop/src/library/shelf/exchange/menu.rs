use super::*;
use passages::Choice;

impl Page {
    pub(super) fn done(title: &str, detail: &str) -> Self {
        Self::Done([
            "Transfer complete".into(),
            title.into(),
            detail.into(),
            String::new(),
        ])
    }
}

pub(super) fn history(p: &HistoryPreview, done: bool) -> [String; 4] {
    [
        if done {
            "Import complete"
        } else {
            "All books · preview"
        }
        .into(),
        "Reading statistics".into(),
        format!(
            "{} {} · {} {}",
            p.added,
            if done { "added" } else { "new" },
            p.updated,
            if done { "updated" } else { "updates" }
        ),
        format!("{} unchanged · {} rejected", p.unchanged, p.rejected),
    ]
}

pub(super) fn books(n: books::Counts, import: bool, done: bool) -> [String; 4] {
    [
        if done {
            "Transfer complete"
        } else {
            "EPUB preview"
        }
        .into(),
        if import {
            "Reader → Desktop"
        } else {
            "Desktop → reader"
        }
        .into(),
        format!(
            "{} {} · {} unchanged",
            n.added,
            if done { "added" } else { "new" },
            n.unchanged
        ),
        format!("{} rejected · Existing books kept", n.rejected),
    ]
}

struct Comparison<'a> {
    passages: [(String, &'a str); 2],
    status: &'a str,
}

impl Exchange {
    pub(in crate::library::shelf) fn paging(&self) -> bool {
        #[cfg(feature = "networking")]
        if matches!(self.page, Page::Pending(_)) {
            return true;
        }
        self.titles || matches!(self.page, Page::Decisions(_))
    }

    pub(in crate::library::shelf) fn rows(&self) -> Vec<(String, Action)> {
        use Action::*;
        if self.busy() {
            return vec![];
        }
        let mut rows = vec![];
        let mut add = |name: &str, a| rows.push((name.to_owned(), a));
        match &self.page {
            Page::Picker => {
                for kind in [Kind::X4, Kind::Kindle] {
                    if self.remembered[kind as usize].is_some() {
                        add(&format!("{} · saved folder…", kind.name()), Manage(kind))
                    } else {
                        add(&format!("Choose {} folder…", kind.name()), Pick(kind))
                    }
                }
                #[cfg(feature = "networking")]
                add("Local and KOReader positions…", Sync);
                #[cfg(feature = "networking")]
                if self.pending_count > 0 {
                    add(&format!("Pending sync ({})…", self.pending_count), Pending);
                }
            }
            Page::Manage(k) => {
                add("Reconnect", Reconnect(*k));
                add("Choose a different folder…", Pick(*k));
                add("Forget saved path", Forget(*k));
            }
            Page::Home => {
                if self.folder.as_ref().is_some_and(|f| f.book.is_some()) {
                    add("Compare reading positions…", Position);
                    add("Bookmarks and highlights…", Marks);
                }
                add("Transfer EPUBs…", Books);
                add("Review reading statistics…", Statistics);
            }
            Page::Positions(p) => {
                if p.desktop.at != p.reader.at {
                    if p.desktop.at.is_some() && p.reader.at.is_some() {
                        add("Keep both unchanged", Back)
                    }
                    if p.reader.at.is_some() {
                        add("Use reader position on Desktop", UseReader)
                    }
                    if p.desktop.at.is_some() {
                        add("Use Desktop position on reader", UseDesktop)
                    }
                }
            }
            Page::Marks(p) => {
                if p.deleted_on_desktop + p.deleted_on_reader > 0 {
                    add("Keep both unchanged", Back);
                    add("Review individual deletions…", ChooseDeletions);
                }
                for (choice, label) in [
                    (
                        Choice::Merge,
                        if p.to_reader + p.to_desktop == 0 {
                            "Remember shared passages"
                        } else {
                            "Merge both ways"
                        },
                    ),
                    (Choice::Import, "Copy to Desktop"),
                    (Choice::Export, "Copy to reader"),
                    (Choice::Keep, "Merge and restore deletions"),
                    (Choice::Delete, "Merge and apply deletions"),
                ] {
                    if p.can_apply(choice) {
                        add(label, ApplyMarks(choice))
                    }
                }
            }
            Page::Decisions(p) => {
                add("Review choices…", ReviewDeletions);
                for (i, d) in p.deletions().enumerate() {
                    let mark = d.mark;
                    let checked = if d.restore { "[x]" } else { "[  ]" };
                    let kind = if mark.end.is_some() {
                        "Highlight"
                    } else {
                        "Bookmark"
                    };
                    let excerpt = mark
                        .excerpt
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    let location = if excerpt.is_empty() {
                        format!("offset {}", mark.start.byte_offset)
                    } else {
                        excerpt
                    };
                    add(
                        &format!("{checked}  {kind} {} · {location}", i + 1),
                        ToggleDeletion(i),
                    );
                }
            }
            Page::Reviewed(p) => {
                add("Adjust choices…", ChooseDeletions);
                if p.can_apply(Choice::Custom) {
                    add("Merge and apply choices", ApplyMarks(Choice::Custom));
                }
            }
            Page::Books => {
                if self.folder.as_ref().is_some_and(|f| f.book.is_some()) {
                    add("Send selected EPUB…", Send);
                }
                add("Send all missing EPUBs…", SendAll);
                add("Receive all missing EPUBs…", Receive);
            }
            Page::Delivery(p, _) if self.titles => {
                for (i, (title, included)) in p.titles().enumerate() {
                    add(
                        &format!("{}  {title}", if included { "[x]" } else { "[  ]" }),
                        Toggle(i),
                    );
                }
            }
            Page::Delivery(p, _) => {
                if p.titles().len() > 0 {
                    add("Choose books…", Titles)
                }
                let n = p.counts().added;
                if n != 0 {
                    add(
                        &format!("Copy {n} {}", if n == 1 { "book" } else { "books" }),
                        ApplyBooks,
                    )
                }
            }
            #[cfg(feature = "networking")]
            Page::Sync(..) => add("Open KOReader review…", ReviewSync),
            #[cfg(feature = "networking")]
            Page::Pending(items) => {
                for (index, item) in items.iter().enumerate() {
                    add(&item.label, Reopen(index));
                }
            }
            Page::History(p) if p.added + p.updated != 0 => {
                add("Import reviewed statistics", ApplyStatistics)
            }
            _ => (),
        }
        if rows.is_empty() {
            rows.push(("Done".into(), Back))
        }
        rows
    }

    pub(super) fn lines(&self, cat: &Catalog, focus: usize) -> [String; 4] {
        let title = cat
            .selected()
            .map_or("No book selected", |b| b.title.as_str());
        let f = self.folder.as_ref();
        let name = f.map_or("Reader", |f| f.kind.name());
        let path = |p: &Profile| p.path.to_string_lossy().into_owned();
        match &self.page {
            Page::Picker => [
                "Selected book".into(),
                title.into(),
                "Close Sinopia on the reader first.".into(),
                "X4 Pro uses Sinopia. Kindle uses state.".into(),
            ],
            Page::Manage(k) => [
                "Saved reader".into(),
                k.name().into(),
                self.remembered[*k as usize]
                    .as_ref()
                    .map(path)
                    .unwrap_or_default(),
                "Reconnect to review changes.".into(),
            ],
            Page::Home => [
                format!(
                    "{name} · {}",
                    f.map(|d| path(&d.device)).unwrap_or_default()
                ),
                title.into(),
                if f.is_some_and(|d| d.book.is_some()) {
                    "Review changes before copying."
                } else {
                    "Select an EPUB to compare positions."
                }
                .into(),
                "Back to choose another reader".into(),
            ],
            Page::Books => [
                name.into(),
                title.into(),
                "Only missing books will be added.".into(),
                "Review a transfer before copying.".into(),
            ],
            Page::Delivery(plan, import) => {
                let mut lines = books(plan.counts(), *import, false);
                lines[0] = format!("To {}", plan.destination().display());
                if plan.unavailable_sources() > 0 {
                    lines[3] = format!(
                        "{} rejected · {} offline folders skipped",
                        plan.counts().rejected,
                        plan.unavailable_sources()
                    );
                }
                if self.titles {
                    lines[1] = format!(
                        "{} of {} selected",
                        plan.counts().added,
                        plan.titles().len()
                    );
                    lines[2] = "Select a title to include or skip it.".into();
                    lines[3] = "Back to review your selection".into();
                }
                lines
            }
            Page::Marks(p) => {
                let removed = p.deleted_on_desktop + p.deleted_on_reader;
                let status = if !p.changed() {
                    "Passages match.".into()
                } else if !p.can_apply(Choice::Merge) && !p.can_apply(Choice::Delete) {
                    "Over 32 passages · remove some first".into()
                } else if removed != 0 {
                    format!(
                        "Removed · {} here · {} on reader",
                        p.deleted_on_desktop, p.deleted_on_reader
                    )
                } else {
                    "Only new passages will be added.".into()
                };
                [
                    format!("{name} · Saved passages"),
                    title.into(),
                    format!(
                        "New · {} on Desktop · {} on reader",
                        p.to_reader, p.to_desktop
                    ),
                    status,
                ]
            }
            Page::Decisions(p) => {
                let detail = focus.checked_sub(1).and_then(|i| p.deletions().nth(i));
                let (label, location) = match detail {
                    Some(d) => {
                        let side = if d.deleted_on_desktop {
                            "Desktop"
                        } else {
                            name
                        };
                        let mark = d.mark;
                        let chapter = mark
                            .start
                            .chapter
                            .map_or(String::new(), |n| format!("Ch. {} · ", u64::from(n) + 1));
                        let end = mark.end.map_or(String::new(), |n| format!("–{n}"));
                        (
                            format!("Removed on {side}"),
                            format!("{chapter}Offset {}{end}", mark.start.byte_offset),
                        )
                    }
                    None => ("Review shared passages".into(), title.into()),
                };
                [
                    label,
                    location,
                    "Checked = restore on both".into(),
                    "Unchecked = remove from both".into(),
                ]
            }
            Page::Reviewed(p) => {
                let restore = p.deletions().filter(|d| d.restore).count();
                let remove = p.deletions().count() - restore;
                [
                    format!("{name} · Shared passages"),
                    format!("Restore {restore} · Remove {remove}"),
                    format!("Also merge {} new passages", p.to_desktop + p.to_reader),
                    if p.can_apply(Choice::Custom) {
                        "Personal notes stay on Desktop."
                    } else {
                        "Over 32 slots · restore fewer."
                    }
                    .into(),
                ]
            }
            #[cfg(feature = "networking")]
            Page::Pending(items) => [
                "KOReader · Pending sync".into(),
                format!("{} saved locally", items.len()),
                "Open a book to check its progress.".into(),
                "Close to send if positions agree.".into(),
            ],
            Page::History(p) => history(p, false),
            Page::Done(lines) => lines.clone(),
            _ => Default::default(),
        }
    }

    fn message(&self) -> Option<&'static str> {
        self.pending.as_ref().map(|j| j.message).or(self.error)
    }

    fn comparison(&self) -> Option<Comparison<'_>> {
        let (a, b, source, status) = match &self.page {
            Page::Positions(p) => Some((
                &p.desktop,
                &p.reader,
                self.folder.as_ref().map_or("Reader", |f| f.kind.name()),
                if p.desktop.at == p.reader.at {
                    if p.desktop.at.is_none() {
                        "No saved positions yet"
                    } else {
                        "Positions match"
                    }
                } else {
                    "Choose the passage to keep"
                },
            )),
            #[cfg(feature = "networking")]
            Page::Sync(a, b, msg) => Some((a, b, "Last confirmed", *msg)),
            _ => None,
        }?;
        let show_offset = a.at != b.at && a.label == b.label;
        let passages = [("Desktop", a), (source, b)].map(|(name, p)| {
            let mut label = format!("{name} · {}", p.label);
            if show_offset && let Some(at) = p.at {
                label.push_str(&format!(" · byte {}", at.byte_offset));
            }
            (label, p.excerpt.as_str())
        });
        Some(Comparison { passages, status })
    }

    #[cfg(target_os = "macos")]
    pub(in crate::library::shelf) fn describe(
        &self,
        cat: &Catalog,
        focus: usize,
        page: &mut crate::window::accessibility::Page,
    ) {
        use crate::window::accessibility::label;
        if let Some(folder) = &self.folder {
            page.books.push((folder.device.path.clone(), None));
        }
        if let Some(comparison) = self.comparison() {
            if let Some(book) = cat.selected() {
                page.text(label(&book.title));
            }
            for (name, excerpt) in comparison.passages {
                page.text(name);
                page.text(label(excerpt));
            }
            page.text(self.message().unwrap_or(comparison.status));
        } else {
            let [info, title, description, status] = self.lines(cat, focus);
            for text in [&info, &title, &description] {
                page.text(label(text));
            }
            page.text(label(self.message().unwrap_or(&status)));
        }
    }

    pub(in crate::library::shelf) fn draw(
        &self,
        cat: &Catalog,
        c: &mut Canvas<'_>,
        x: i32,
        y: i32,
        w: i32,
        focus: usize,
    ) -> i32 {
        let message = self.message();
        if let Some(comparison) = self.comparison() {
            let mut top = y;
            if c.h >= 428
                && let Some(book) = cat.selected()
            {
                c.text(
                    Rect(x, top, w, 26),
                    &book.title,
                    20,
                    Face::Serif,
                    c.ink,
                    false,
                );
                top += 34;
            }
            let lines = if c.h >= 520 {
                3
            } else if c.h >= 462 {
                2
            } else {
                1
            };
            for (label, excerpt) in comparison.passages {
                c.text(Rect(x, top, w, 21), &label, 14, Face::Strong, c.ink, false);
                top += 23;
                if !excerpt.is_empty() {
                    // Excerpts have at most 96 characters. Keep the whole
                    // remaining text on the last line for Canvas ellipsis.
                    let mut rest = excerpt;
                    for i in 0..lines {
                        let end = if i + 1 == lines {
                            rest.len()
                        } else {
                            let limit = rest
                                .char_indices()
                                .nth((w / 9) as usize)
                                .map_or(rest.len(), |(at, _)| at);
                            if limit == rest.len() {
                                limit
                            } else {
                                rest[..limit].rfind(' ').unwrap_or(limit)
                            }
                        };
                        c.text(
                            Rect(x, top, w, 21),
                            &rest[..end],
                            16,
                            Face::Serif,
                            c.muted,
                            false,
                        );
                        top += 21;
                        rest = rest[end..].trim_start();
                        if rest.is_empty() {
                            break;
                        }
                    }
                }
                top += if lines > 1 { 15 } else { 6 };
            }
            c.label(
                Rect(x, top, w, 20),
                message.unwrap_or(comparison.status),
                13,
                c.accent,
            );
            return top - y + 30;
        }
        let [info, title, description, status] = self.lines(cat, focus);
        c.label(Rect(x, y, w, 21), &info, 14, c.muted);
        c.text(
            Rect(x, y + 22, w, 23),
            &title,
            17,
            Face::Strong,
            c.ink,
            false,
        );
        c.label(Rect(x, y + 47, w, 20), &description, 13, c.muted);
        c.label(
            Rect(x, y + 69, w, 20),
            message.unwrap_or(&status),
            13,
            c.accent,
        );
        100
    }
}
