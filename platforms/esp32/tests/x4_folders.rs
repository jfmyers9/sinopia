//! X4 mounted startup, folder transitions and save isolation on virtual cards.
#![cfg(feature = "sdcard")]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use card::{Card, EPUB, another_epub};
use sinopia_core::{Display, Frame, Input};
use sinopia_esp32::{
    checksum,
    waveshare::Button::{self, HoldMiddle, Middle, Page, Tools},
    x4::{App, Event, SHELF_LABELS},
};
use sinopia_reader::Limits;
use sinopia_storage::library::marks;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

const NEXT: Button = Page(Input::Next);
const PREV: Button = Page(Input::Previous);

#[derive(Default)]
struct Panel(u32);

impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.0 = checksum(frame);
        Ok(())
    }
}

impl Panel {
    fn boot<'a>(&mut self, root: &'a Path) -> App<'a> {
        let mut app = App::open(root, Limits::embedded().frame(480, 800).unwrap()).unwrap();
        app.start(self).unwrap();
        app
    }

    fn press(&mut self, app: &mut App<'_>, keys: &[Button]) {
        for &button in keys {
            app.step(self, Event::Button(button), &SHELF_LABELS)
                .unwrap();
        }
    }
}

fn selected(app: &App<'_>) -> PathBuf {
    app.session().shelf().unwrap().selected().unwrap().locations[0].clone()
}

fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(snapshot(&path));
            files.insert(path, Vec::new());
        } else {
            files.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    files
}

#[test]
fn root_book_survives_empty_books_reflow_marks_and_restart_without_sidecars() {
    for empty_books in [false, true] {
        let card = Card::new();
        let root = &card.0;
        let book = root.join("Tide.EpUb");
        let state = root.join("Sinopia");
        fs::write(&book, EPUB).unwrap();
        fs::write(root.join("settings.json"), b"unrelated").unwrap();
        fs::write(root.join(".hidden.epub"), EPUB).unwrap();
        for dir in [".crosspoint", "CrossPoint", "Other"] {
            fs::create_dir(root.join(dir)).unwrap();
            fs::write(root.join(dir).join("unrelated.epub"), EPUB).unwrap();
        }
        if empty_books {
            fs::create_dir(root.join("Books")).unwrap();
            fs::write(root.join("Books/README.txt"), b"no visible books").unwrap();
            fs::write(root.join("Books/._hidden.epub"), EPUB).unwrap();
        }
        let before = snapshot(root);
        let mut panel = Panel::default();
        let mut app = panel.boot(root);
        assert_eq!(selected(&app), book);
        panel.press(&mut app, &[NEXT, HoldMiddle]);
        assert_eq!(selected(&app), book);
        assert_eq!(app.session().displayed(), None);
        assert!(!state.exists());

        panel.press(&mut app, &[Middle, NEXT, Middle, NEXT, Middle]);
        let id = app.session().reader().book_id();
        let anchor = app.session().displayed().unwrap();
        assert_eq!(anchor.chapter, Some(1));
        let crc = panel.0;
        panel.press(&mut app, &[HoldMiddle, Tools, Middle]);
        assert!(marks::load(&state, id).unwrap().favourite);
        drop(app);

        let app = panel.boot(root);
        assert_eq!(app.session().path(), Some(book.as_path()));
        assert_eq!(app.session().displayed(), Some(anchor));
        assert_eq!(app.session().screen().size(), 25);
        assert_eq!(app.session().tools().totals().turns, 1);
        assert_eq!(panel.0, crc);
        drop(app);
        for name in [
            "last.id".into(),
            "last.txt".into(),
            format!("{id}.position"),
            format!("sizes/{id}.txt"),
            format!("typography/{id}.txt"),
            format!("statistics/{id}.txt"),
            format!("library/{id}.txt"),
        ] {
            assert!(state.join(name).is_file());
        }
        let mut after = snapshot(root);
        after.retain(|p, _| !p.starts_with(&state));
        assert_eq!(before, after);
    }
}

#[test]
fn same_name_in_another_folder_never_steals_the_saved_id() {
    let card = Card::new();
    let root = &card.0;
    let a = root.join("Books/same.epub");
    let b = root.join("Books/Author/same.epub");
    fs::create_dir_all(b.parent().unwrap()).unwrap();
    fs::write(&b, EPUB).unwrap();
    another_epub(&b, &a);
    let mut panel = Panel::default();
    let mut app = panel.boot(root);
    assert_eq!(selected(&app), a);
    panel.press(&mut app, &[NEXT]);
    assert_eq!(selected(&app), b);
    panel.press(&mut app, &[PREV]);
    assert_eq!(selected(&app), a);
    panel.press(&mut app, &[NEXT, Middle, NEXT]);
    let saved = app.session().displayed();
    let crc = panel.0;
    drop(app);

    let mut app = panel.boot(root);
    assert_eq!(app.session().path(), Some(b.as_path()));
    assert_eq!(app.session().displayed(), saved);
    assert_eq!(panel.0, crc);
    panel.press(&mut app, &[HoldMiddle]);
    assert_eq!(selected(&app), b);
    drop(app);

    let moved = root.join("eBooks/Collection/renamed.EPUB");
    fs::create_dir_all(moved.parent().unwrap()).unwrap();
    fs::rename(b, &moved).unwrap();
    let app = panel.boot(root);
    assert_eq!(app.session().path(), Some(moved.as_path()));
    assert_eq!(app.session().displayed(), saved);
    assert_eq!(panel.0, crc);
}

#[test]
fn missing_or_broken_books_leave_state_untouched() {
    let card = Card::new();
    let root = &card.0;
    let book = root.join("Books/EPUB/saved.epub");
    fs::create_dir_all(book.parent().unwrap()).unwrap();
    fs::write(&book, EPUB).unwrap();
    let mut panel = Panel::default();
    let mut app = panel.boot(root);
    panel.press(&mut app, &[Middle, NEXT]);
    drop(app);
    let state = root.join("Sinopia");
    fs::rename(&book, state.join("ignored.epub")).unwrap();
    for folder in [
        "Books/.hidden",
        "Books/Sinopia",
        "Books/CrossPoint",
        "Books/EPUB/deeper",
    ] {
        fs::create_dir_all(root.join(folder)).unwrap();
        fs::write(root.join(folder).join("saved.epub"), EPUB).unwrap();
    }
    let before = snapshot(&state);
    for broken in [false, true] {
        if broken {
            fs::write(&book, b"damaged").unwrap();
        }
        let mut app = panel.boot(root);
        assert_eq!(
            app.session().shelf().unwrap().books().len(),
            usize::from(broken)
        );
        panel.press(&mut app, &[Middle, HoldMiddle, NEXT]);
        assert!(app.session().library_open());
        assert_eq!(app.session().displayed(), None);
        drop(app);
        assert_eq!(snapshot(&state), before);
    }
    let absent = root.join("missing");
    let app = panel.boot(&absent);
    assert!(app.session().library_open());
    assert!(!absent.exists());
}

#[cfg(unix)]
#[test]
fn virtual_card_links_cannot_redirect_discovery_or_saves() {
    use std::os::unix::fs::symlink;
    let card = Card::new();
    let elsewhere = Card::new();
    fs::write(elsewhere.0.join("outside.epub"), EPUB).unwrap();
    symlink(&elsewhere.0, card.0.join("Books")).unwrap();
    let app = Panel::default().boot(&card.0);
    assert!(app.session().shelf().unwrap().books().is_empty());
    drop(app);
    fs::write(card.0.join("book.epub"), EPUB).unwrap();
    symlink(&elsewhere.0, card.0.join("Sinopia")).unwrap();
    let before = snapshot(&elsewhere.0);
    assert!(App::open(&card.0, Limits::embedded().frame(480, 800).unwrap()).is_err());
    assert_eq!(snapshot(&elsewhere.0), before);
}

#[test]
fn previous_folder_returns_to_last_window_and_respects_scan_limits() {
    let card = Card::new();
    let root = &card.0;
    let books = root.join("Books");
    fs::create_dir(&books).unwrap();
    for i in 0..6 {
        fs::write(books.join(format!("{i}.epub")), b"damaged").unwrap();
    }
    let book = root.join("root.epub");
    fs::write(&book, EPUB).unwrap();
    let mut panel = Panel::default();
    let mut app = panel.boot(root);
    panel.press(&mut app, &[NEXT; 6]);
    assert_eq!(selected(&app), book);
    panel.press(&mut app, &[PREV]);
    assert_eq!(app.session().shelf().unwrap().page_number(), 2);
    panel.press(&mut app, &[NEXT]);
    assert_eq!(selected(&app), book);
    drop(app);

    // Root and Books already use two of the 64 directory slots.
    for i in 0..62 {
        fs::create_dir(books.join(i.to_string())).unwrap();
    }
    assert!(panel.boot(root).session().shelf().is_some());
    fs::create_dir(books.join("extra")).unwrap();
    let mut app = panel.boot(root);
    assert!(app.session().library_open());
    assert!(app.session().shelf().is_none());
    panel.press(&mut app, &[Middle, HoldMiddle]);
    assert_eq!(app.session().displayed(), None);
    assert!(!root.join("Sinopia").exists());
}

#[test]
fn conflicting_state_file_still_allows_offline_reading() {
    let card = Card::new();
    let book = card.0.join("clock.epub");
    fs::write(&book, EPUB).unwrap();
    fs::write(card.0.join("Sinopia"), b"unrelated file").unwrap();
    let original = snapshot(&card.0);
    let mut panel = Panel::default();
    let mut app = panel.boot(&card.0);
    panel.press(&mut app, &[Middle, NEXT]);
    assert_eq!(app.session().path(), Some(book.as_path()));
    assert_eq!(app.session().displayed().unwrap().chapter, Some(1));
    drop(app);
    assert_eq!(snapshot(&card.0), original);
}

#[test]
fn daily_library_pages_twelve_plus_one_across_the_download_boundary() {
    use sinopia_core::touch::Gesture::{Hold, Tap};
    use sinopia_esp32::sdcard::ShelfLabels;
    use sinopia_storage::library::EpubFiles;
    const DAILY: ShelfLabels = ShelfLabels {
        daily: true,
        ..SHELF_LABELS
    };
    let card = Card::new();
    let books = card.0.join("Books");
    let state = card.0.join("Sinopia");
    let download = state.join("Books/clock.epub");
    fs::create_dir_all(download.parent().unwrap()).unwrap();
    fs::create_dir(&books).unwrap();
    fs::write(&download, EPUB).unwrap();
    for i in 0..12 {
        card::rewrite_epub(
            &download,
            &books.join(format!("book{i}.epub")),
            "The Tide Clock",
            &format!("Volume {i}"),
        );
    }
    let mut paths = EpubFiles::open(&books)
        .unwrap()
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    paths.push(download);
    let expect = |app: &App<'_>, page: usize, focus: usize| {
        let shelf = app.session().shelf().unwrap();
        let expected = paths.chunks(5).nth(page - 1).unwrap();
        assert_eq!((shelf.page_number(), shelf.focus()), (page, focus));
        assert_eq!(shelf.has_next_page(), page < 3);
        assert_eq!(shelf.books().len(), expected.len());
        for (row, path) in shelf.books().iter().zip(expected) {
            assert_eq!(row.locations, core::slice::from_ref(path));
        }
    };
    let mut panel = Panel::default();
    let mut app = panel.boot(&card.0);
    expect(&app, 1, 0);
    for (x, page, focus) in [
        (400, 2, 0),
        (400, 3, 0),
        (400, 3, 0),
        (80, 2, 4),
        (80, 1, 4),
    ] {
        app.step(&mut panel, Event::Touch(Tap(x, 764)), &DAILY)
            .unwrap();
        expect(&app, page, focus);
        // A fixed button in the top right now shows the Cover list icon.
        assert_eq!(app.frame().gray_at(411, 17), 0);
        assert_eq!(app.frame().gray_at(411, 34), 0);
    }
    // Go forward by key, then select the downloaded row by touch.
    for index in 5..=10 {
        app.step(&mut panel, Event::Button(NEXT), &DAILY).unwrap();
        expect(&app, index / 5 + 1, index % 5);
    }
    app.step(&mut panel, Event::Touch(Hold(220, 380)), &DAILY)
        .unwrap();
    assert!(app.session().shelf_actions_open());
    expect(&app, 3, 2);
    app.step(&mut panel, Event::Touch(Tap(240, 300)), &DAILY)
        .unwrap();
    assert!(!app.session().shelf_actions_open());
    let downloaded = app
        .session()
        .shelf()
        .unwrap()
        .selected()
        .unwrap()
        .id
        .unwrap();
    assert!(marks::load(&state, downloaded).unwrap().favourite);
    app.step(&mut panel, Event::Touch(Tap(220, 380)), &DAILY)
        .unwrap();

    for index in [12, 11] {
        if index == 11 {
            panel.press(&mut app, &[PREV, Tools, Middle]);
            expect(&app, 3, 1);
            let local = app
                .session()
                .shelf()
                .unwrap()
                .selected()
                .unwrap()
                .id
                .unwrap();
            assert_ne!(local, downloaded);
            assert!(marks::load(&state, local).unwrap().favourite);
            panel.press(&mut app, &[Middle]);
        }
        assert_eq!(app.session().path(), Some(paths[index].as_path()));
        panel.press(&mut app, &[NEXT]);
        let position = app.session().displayed().unwrap();
        assert_eq!(position.chapter, Some(1));
        let crc = panel.0;
        drop(app);
        app = panel.boot(&card.0);
        assert_eq!(app.session().path(), Some(paths[index].as_path()));
        assert_eq!(app.session().displayed(), Some(position));
        assert_eq!(panel.0, crc);
        panel.press(&mut app, &[HoldMiddle]);
        expect(&app, 3, index % 5);
    }
    panel.press(&mut app, &[PREV, PREV]);
    expect(&app, 2, 4);
    panel.press(&mut app, &[HoldMiddle]);
    assert_eq!(app.session().path(), Some(paths[11].as_path()));
}

#[test]
fn cross_folder_copies_keep_independent_focus_and_share_marks_and_progress() {
    let card = Card::new();
    let first = card.0.join("Books/first.epub");
    let second = card.0.join("Sinopia/Books/second.epub");
    for path in [&first, &second] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, EPUB).unwrap();
    }
    let mut panel = Panel::default();
    let mut app = panel.boot(&card.0);
    let rows = app.session().shelf().unwrap().books();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, rows[1].id);
    panel.press(&mut app, &[Tools]);
    let unmarked = panel.0;
    panel.press(&mut app, &[Middle, NEXT, Tools]);
    assert_ne!(panel.0, unmarked, "other copy should now offer Unfavourite");
    panel.press(&mut app, &[HoldMiddle, Middle, NEXT]);
    assert_eq!(app.session().path(), Some(second.as_path()));
    let saved = app.session().displayed();
    drop(app);
    let mut app = panel.boot(&card.0);
    panel.press(&mut app, &[HoldMiddle]);
    assert_eq!(app.session().shelf().unwrap().focus(), 1);
    assert_eq!(selected(&app), second);
    panel.press(&mut app, &[PREV, Middle]);
    assert_eq!(app.session().path(), Some(first.as_path()));
    assert_eq!(app.session().displayed(), saved);
}
