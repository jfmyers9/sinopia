use super::super::{artwork::Thumbnail, catalog::Order};
use super::canvas::mix;
use super::{Canvas, Catalog, Face, Hit, Rect, Shelf, cache::Preview};
use sinopia_core::Input;
use sinopia_storage::library::{Availability, Book, views::Filter};
use std::path::PathBuf;

pub(super) type Volume = Book<PathBuf>;

impl Shelf {
    pub(super) fn draw_books(
        &self,
        cat: &Catalog,
        c: &mut Canvas<'_>,
        pending: &[sinopia_core::BookId],
    ) {
        let (w, h) = (c.w, c.h);
        let margin = if w < 500 { 12 } else { 24 };
        let right = w - margin;
        let width = right - margin;
        let name = cat
            .active_collection()
            .map(|i| cat.collections()[i].name())
            .unwrap_or("Library");
        let tools = if w >= 520 { 248 } else { 124 };
        #[cfg(feature = "networking")]
        let tools = if w >= 760 {
            c.button(
                Rect(right - 430, 14, 94, 30),
                "Catalog",
                false,
                Hit::Catalog,
            );
            c.button(Rect(right - 324, 14, 74, 30), "Sync", false, Hit::Sync);
            442
        } else {
            tools
        };
        c.text(
            Rect(margin, 10, width - tools, 38),
            name,
            28,
            Face::Serif,
            c.ink,
            false,
        );
        if w >= 520 {
            c.button(
                Rect(right - 238, 14, 110, 30),
                "Statistics",
                false,
                Hit::Statistics,
            );
        }
        c.rect(Rect(right - 114, 14, 76, 30), 8, c.fill);
        for (i, grid) in [true, false].into_iter().enumerate() {
            let r = Rect(right - 112 + 36 * i as i32, 16, 36, 26);
            c.hit(r, Hit::Grid(grid));
            let selected = self.list != grid;
            if selected {
                c.rect(r, 6, c.paper);
            }
            let ink = if selected { c.accent } else { c.muted };
            for j in 0..if grid { 2 } else { 3 } {
                let (x, y) = (r.0 + 10, r.1 + 6 + j * if grid { 8 } else { 6 });
                c.rect(
                    Rect(x, y, if grid { 7 } else { 3 }, if grid { 7 } else { 3 }),
                    1,
                    ink,
                );
                c.rect(
                    Rect(
                        x + if grid { 9 } else { 5 },
                        y,
                        if grid { 7 } else { 11 },
                        if grid { 7 } else { 3 },
                    ),
                    1,
                    ink,
                );
            }
        }
        c.more(Rect(right - 30, 12, 32, 32), Hit::Options);
        let compact = w < 512;
        let normal = !cat.favourites_only
            && !cat.finished_only
            && !cat.continue_only
            && cat.active_collection().is_none();
        let tabs = [
            ("All", Hit::All, normal, 40),
            (
                if compact {
                    "Resume"
                } else {
                    "Continue Reading"
                },
                Hit::Continue,
                cat.continue_only,
                138,
            ),
            (
                if compact { "Favs" } else { "Favourites" },
                Hit::Favourites,
                cat.favourites_only,
                92,
            ),
            (
                if compact { "Done" } else { "Finished" },
                Hit::Finished,
                cat.finished_only,
                80,
            ),
            (
                "Collections",
                Hit::Collections,
                cat.active_collection().is_some(),
                100,
            ),
        ];
        c.rect(Rect(margin, 85, width, 1), 0, c.line);
        let mut x = margin;
        for (label, action, selected, n) in tabs {
            let tw = if compact {
                width
                    * match action {
                        Hit::All => 12,
                        Hit::Continue => 23,
                        Hit::Favourites => 16,
                        Hit::Finished => 17,
                        _ => 32,
                    }
                    / 100
            } else {
                n
            };
            let r = Rect(x, 49, tw, 36);
            c.hit(r, action);
            let color = if selected { c.accent } else { c.muted };
            c.text(
                r,
                label,
                if w < 405 { 12 } else { 14 },
                if selected { Face::Strong } else { Face::Body },
                color,
                true,
            );
            if selected {
                c.rect(Rect(x, 83, tw, 3), 1, c.accent);
            }
            x += tw;
        }
        let search = Rect(margin, 98, width - 114, 32);
        c.hit(search, Hit::Search);
        if cat.search.focused() {
            c.rect(Rect(margin - 2, 96, search.2 + 4, 36), 9, c.accent);
        }
        c.rect(
            search,
            7,
            if cat.search.focused() {
                c.paper
            } else {
                c.fill
            },
        );
        c.rect(Rect(margin + 10, 106, 13, 13), 7, c.muted);
        c.rect(
            Rect(margin + 12, 108, 9, 9),
            5,
            if cat.search.focused() {
                c.paper
            } else {
                c.fill
            },
        );
        for i in 0..5 {
            c.rect(Rect(margin + 20 + i, 116 + i, 2, 2), 1, c.muted);
        }
        let active = cat.search.focused() || !cat.search.query().is_empty();
        let field = cat.search.field();
        let hint = if compact {
            "Search"
        } else {
            "Search title, author or filename"
        };
        let value = if cat.search.focused() {
            field.strip_prefix("Search   ").unwrap_or(&field)
        } else if active {
            cat.search.query()
        } else {
            hint
        };
        c.label(
            Rect(margin + 34, 98, search.2 - 62, 32),
            value,
            14,
            if active { c.ink } else { c.muted },
        );
        if active {
            let r = Rect(margin + search.2 - 28, 98, 28, 32);
            c.text(r, "×", 19, Face::Strong, c.muted, true);
            c.hit(r, Hit::Clear);
        }
        c.button(
            Rect(right - 104, 98, 104, 32),
            match cat.order {
                Order::Continue => "Recent  ↓",
                Order::Title => "Title  ↓",
                Order::Author => "Author  ↓",
            },
            false,
            Hit::Sort,
        );

        let side = super::inspector_width(w as usize, h as usize) as i32;
        let (cols, rows) = (self.columns as i32, self.rows as i32);
        let (cw, ch) = ((width - side) / cols, (h - 192) / rows);
        for (index, book) in cat.page().enumerate() {
            let (col, row) = (index as i32 % cols, index as i32 / cols);
            let r = Rect(margin + col * cw, 144 + row * ch, cw, ch);
            let focused = cat.navigation().focus_in_page() == Some(index);
            c.hit(r, Hit::Open(index));
            let preview = self.cache.get(&book.locations[0]);
            let selected = mix(c.paper, c.accent, 0.10);
            let bg = if focused { selected } else { c.paper };
            if focused {
                c.rect(
                    Rect(r.0 + 1, r.1 + 1, cw - 2, ch - 2),
                    10,
                    mix(c.paper, c.accent, 0.59),
                );
                c.rect(Rect(r.0 + 2, r.1 + 2, cw - 4, ch - 4), 9, bg);
            } else if self.list && index > 0 {
                c.rect(Rect(r.0, r.1, cw, 1), 0, c.line);
            }
            let (x, y, space, cover) = if self.list {
                let height = (ch - 14).min(88);
                let left = height * 2 / 3 + 24;
                (
                    r.0 + left,
                    r.1 + ch / 2 - 31,
                    cw - left - 12,
                    Rect(r.0 + 10, r.1 + (ch - height) / 2, height * 2 / 3, height),
                )
            } else {
                let height = (ch - 86).min((cw - 32) * 3 / 2).min(280);
                let cy = r.1 + ((ch - 70 - height) / 2).max(4);
                (
                    r.0 + 11,
                    cy + height + 6,
                    cw - 22,
                    Rect(r.0 + (cw - height * 2 / 3) / 2, cy, height * 2 / 3, height),
                )
            };
            jacket(c, cover, book, preview.and_then(|p| p.cover.as_ref()), bg);
            let detail = if book.author.is_empty() {
                format_name(book)
            } else {
                &book.author
            };
            c.text(
                Rect(x, y, space - 22, 21),
                display_title(book),
                14,
                Face::Strong,
                c.ink,
                false,
            );
            let info = Rect(x + space - 23, y - 2, 26, 26);
            if side > 0 {
                c.hit(info, Hit::Inspect(index));
                c.rect(Rect(info.0 + 4, info.1 + 4, 18, 18), 9, c.accent);
                c.text(info, "i", 13, Face::Strong, c.paper, true);
            } else {
                c.more(info, Hit::Info(index));
            }
            if book.id.is_some_and(|id| pending.contains(&id)) {
                c.label(Rect(x, y + 21, space, 17), "Sync pending", 12, c.accent);
            } else {
                c.label(Rect(x, y + 21, space, 17), detail, 12, c.muted);
            }
            let (status, percent) = progress(cat, book, preview);
            let badge = if cat.is_favourite(book) {
                "Fav · "
            } else {
                ""
            };
            let label = format!("{badge}{status}");
            if let Some(percent) = percent {
                let tag = if badge.is_empty() { 46 } else { 72 };
                let len = (space - tag).max(1);
                c.rect(Rect(x, y + 49, len, 4), 2, c.line);
                c.rect(Rect(x, y + 49, len * percent as i32 / 100, 4), 2, c.accent);
                c.text(
                    Rect(x + len + 1, y + 40, tag, 21),
                    &label,
                    12,
                    Face::Strong,
                    c.accent,
                    true,
                );
            } else {
                c.label(
                    Rect(x, y + 40, space, 21),
                    &label,
                    12,
                    if cat.is_favourite(book) {
                        c.accent
                    } else {
                        c.muted
                    },
                );
            }
        }
        if side > 0 {
            self.inspector(cat, c, side);
        }
        if cat.len() == 0 {
            let (message, button, hit) = if cat.searching() {
                ("Searching library…", "", Hit::All)
            } else if cat.scanning {
                ("Scanning library…", "", Hit::All)
            } else if active {
                ("No matching books", "Clear search", Hit::Clear)
            } else if cat.continue_only {
                (Filter::Continue.empty(), "All books", Hit::All)
            } else if cat.active_collection().is_some() {
                ("No books here yet", "All books", Hit::All)
            } else if !normal {
                ("No books in this selection", "All books", Hit::All)
            } else {
                ("No EPUB or TXT books", "Library options", Hit::Options)
            };
            c.text(
                Rect(margin, h / 2 + 10, width, 34),
                message,
                21,
                Face::Serif,
                c.ink,
                true,
            );
            if cat.active_collection().is_some() && !active && !cat.scanning {
                c.text(
                    Rect(margin, h / 2 - 22, width, 24),
                    "Use Book details to add a book",
                    13,
                    Face::Body,
                    c.muted,
                    true,
                );
            }
            if !button.is_empty() {
                c.button(Rect(w / 2 - 70, h / 2 + 58, 140, 32), button, false, hit);
            }
        }
        c.rect(Rect(margin, h - 44, width, 1), 0, c.line);
        let nav = cat.navigation();
        let count = cat.len();
        let info = if pending.is_empty() {
            format!("{count} book{}", if count == 1 { "" } else { "s" })
        } else {
            format!("{} pending · E", pending.len())
        };
        let message = cat.message.as_deref().unwrap_or(if cat.searching() {
            "Searching…"
        } else if cat.scanning {
            "Scanning…"
        } else {
            &info
        });
        c.label(Rect(margin, h - 42, width - 190, 40), message, 13, c.muted);
        if side == 0 && cat.selected().is_some() {
            c.button(
                Rect(right - 187, h - 36, 68, 28),
                "Details",
                false,
                Hit::Details,
            );
        }
        let p = nav.page_number();
        let pages = nav.page_count();
        for (r, input, enabled, label) in [
            (
                Rect(right - 112, h - 36, 26, 28),
                Input::Previous,
                p > 1,
                "‹",
            ),
            (
                Rect(right - 26, h - 36, 26, 28),
                Input::Next,
                p < pages,
                "›",
            ),
        ] {
            if enabled {
                c.hit(r, Hit::Page(input));
            }
            c.text(
                r,
                label,
                22,
                Face::Strong,
                if enabled { c.accent } else { c.line },
                true,
            );
        }
        c.text(
            Rect(right - 90, h - 36, 68, 28),
            &format!("{p} / {pages}"),
            12,
            Face::Body,
            c.muted,
            true,
        );
    }
}

pub(in crate::library) fn display_title(book: &Volume) -> &str {
    if format_name(book) == "Plain text"
        && let Some((stem, ext)) = book.title.rsplit_once('.')
        && !stem.is_empty()
        && ext.eq_ignore_ascii_case("txt")
    {
        return stem;
    }
    &book.title
}

pub(super) fn format_name(book: &Volume) -> &'static str {
    if book.locations[0]
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("txt"))
    {
        "Plain text"
    } else {
        "EPUB"
    }
}

pub(super) fn progress(
    cat: &Catalog,
    book: &Volume,
    preview: Option<&Preview>,
) -> (String, Option<u8>) {
    match book.availability {
        Availability::Missing => ("Missing".into(), None),
        Availability::Unreadable(_) => ("Cannot open".into(), None),
        _ if cat.is_finished(book) => ("100%".into(), Some(100)),
        _ if let Some(n) = preview.and_then(|p| p.reading.percent) => (format!("{n}%"), Some(n)),
        _ if preview.is_some_and(|p| !p.reading.no_save) => ("Progress unavailable".into(), None),
        _ if cat.is_recent(book) => ("Recently opened".into(), None),
        _ if preview.is_none() => ("".into(), None),
        _ => ("Not started".into(), None),
    }
}

pub(super) fn jacket(
    c: &mut Canvas<'_>,
    area: Rect,
    book: &Volume,
    art: Option<&Thumbnail>,
    bg: u32,
) {
    let Rect(mut x, mut y, mut w, mut h) = area;
    if let Some(image) = art {
        let ratio = image.width as f32 / image.height as f32;
        let width = w.min((h as f32 * ratio).round() as i32).max(1);
        let height = h.min((w as f32 / ratio).round() as i32).max(1);
        x += (w - width) / 2;
        y += (h - height) / 2;
        w = width;
        h = height;
    }
    for (n, shade) in [(3, 0.04), (2, 0.06), (1, 0.12)] {
        c.rect(
            Rect(x - n, y + 2 - n, w + 2 * n, h + 2 * n),
            n + 2,
            mix(bg, 0, shade),
        );
    }
    let r = Rect(x, y, w, h);
    if let Some(image) = art {
        c.image(r, image.width, image.height, &image.pixels);
        return;
    }
    printed_jacket(
        c,
        r,
        &book.title,
        display_title(book),
        if book.author.is_empty() {
            format_name(book)
        } else {
            &book.author
        },
    );
}

pub(crate) fn printed_jacket(
    c: &mut Canvas<'_>,
    r: Rect,
    seed_title: &str,
    title: &str,
    author: &str,
) {
    let Rect(x, y, w, h) = r;
    // Printed cloth, foil rules and a small geometric press mark for a book
    // without artwork. The jacket is stable when the shelf order changes.
    let seed = seed_title
        .bytes()
        .fold(7usize, |n, b| n.wrapping_mul(31).wrapping_add(b as usize));
    let colors = [
        0x753c41, 0x24565a, 0x304a6a, 0x67405b, 0x3c5946, 0x905132, 0x454569,
    ];
    let cloth = colors[seed % colors.len()];
    let foil = 0xf4dcaf;
    c.rect(r, 2, cloth);
    c.rect(Rect(x + 3, y, 2, h), 0, mix(cloth, 0, 0.25));
    c.rect(Rect(x + 5, y, 1, h), 0, mix(cloth, foil, 0.21));
    for cy in [y + h / 10, y + h - h / 10] {
        c.rect(Rect(x + w / 7, cy, w * 5 / 7, 1), 0, mix(cloth, foil, 0.76));
    }
    if w < 60 {
        c.text(
            Rect(x + 5, y, w - 5, h),
            &title.chars().take(1).collect::<String>(),
            w / 2,
            Face::Serif,
            foil,
            true,
        );
        return;
    }
    let size = (w / 7).clamp(12, 25);
    let mut lines = vec![String::new()];
    for word in title.split_whitespace().take(30) {
        if lines.last().unwrap().chars().count() + word.chars().count() > 10
            && !lines.last().unwrap().is_empty()
            && lines.len() < 3
        {
            lines.push(String::new());
        }
        let line = lines.last_mut().unwrap();
        if !line.is_empty() {
            line.push(' ');
        }
        line.extend(word.chars().take(40));
    }
    for (i, line) in lines.iter().enumerate() {
        c.text(
            Rect(
                x + 9,
                y + h / 3 + (i as i32 - lines.len() as i32 / 2) * (size + 2),
                w - 14,
                size + 2,
            ),
            line,
            size,
            Face::Serif,
            0xfff4de,
            true,
        );
    }
    let mark = (w / 9).max(6);
    for n in 0..3 {
        let d = mark - n * 2;
        c.rect(
            Rect(x + (w - d) / 2 + 2, y + h * 3 / 5 + n, d, d),
            d / 2,
            if n == 1 { cloth } else { foil },
        );
    }
    c.text(
        Rect(x + 10, y + h * 3 / 4, w - 16, h / 10),
        author,
        (w / 12).clamp(9, 15),
        Face::Body,
        foil,
        true,
    );
}
