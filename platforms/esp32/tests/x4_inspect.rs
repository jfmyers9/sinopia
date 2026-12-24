//! Read-only X4 card discovery before and after normal mounted startup.
#![cfg(feature = "sdcard")]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use card::{Card, EPUB, another_epub, rewrite_epub};
use sinopia_core::{Display, Frame, Input};
use sinopia_esp32::{
    checksum,
    sdcard::inspect_books,
    waveshare::Button,
    x4::{App, Event, SHELF_LABELS},
};
use sinopia_reader::Limits;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut entries = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            entries.extend(snapshot(&path));
            entries.insert(path, Vec::new());
        } else {
            let bytes = fs::read(&path).unwrap();
            entries.insert(path, bytes);
        }
    }
    entries
}

#[test]
fn missing_and_mixed_books_never_fall_back_to_root_or_repair_files() {
    let card = Card::new();
    let root = &card.0;
    let books = root.join("Books");
    fs::write(root.join("root.epub"), EPUB).unwrap();
    assert_eq!(
        inspect_books(root).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert!(!books.exists());
    fs::create_dir(&books).unwrap();
    assert_eq!(inspect_books(root).unwrap(), 0);
    fs::write(books.join(".hidden.epub"), EPUB).unwrap();
    fs::write(books.join("unrelated.txt"), EPUB).unwrap();
    fs::create_dir(books.join("nested.epub")).unwrap();
    fs::write(books.join("nested.epub/book.epub"), EPUB).unwrap();
    fs::write(books.join("empty.epub"), []).unwrap();
    fs::write(books.join("torn.epub"), &EPUB[..EPUB.len() / 2]).unwrap();
    // Valid ZIP and OPF, broken body. Metadata alone must not qualify it.
    rewrite_epub(
        &root.join("root.epub"),
        &books.join("broken.epub"),
        "<body>",
        "<body></bad>",
    );
    assert_eq!(inspect_books(root).unwrap(), 0);
    fs::write(books.join("a.EpUb"), EPUB).unwrap();
    fs::write(books.join("copy.epub"), EPUB).unwrap();
    fs::create_dir(root.join("Sinopia")).unwrap();
    fs::write(root.join("Sinopia/last.bak"), b"unrelated").unwrap();
    fs::write(root.join("Sinopia/last.new"), b"partial").unwrap();
    let before = snapshot(root);
    assert_eq!(inspect_books(root).unwrap(), 2);
    assert_eq!(snapshot(root), before);
}

#[cfg(unix)]
#[test]
fn redirects_are_not_followed() {
    use std::os::unix::fs::symlink;
    let card = Card::new();
    let elsewhere = Card::new();
    let copy = elsewhere.0.join("copy.epub");
    fs::write(&copy, EPUB).unwrap();
    let books = card.0.join("Books");
    symlink(&elsewhere.0, &books).unwrap();
    assert!(inspect_books(&card.0).is_err());
    fs::remove_file(&books).unwrap();
    fs::create_dir(&books).unwrap();
    symlink(&copy, books.join("linked.epub")).unwrap();
    assert_eq!(inspect_books(&card.0).unwrap(), 0);
}

#[test]
fn raw_entries_and_candidate_limits_include_unusable_files() {
    for (limit, suffix) in [(256, "txt"), (32, "epub")] {
        let card = Card::new();
        let books = card.0.join("Books");
        fs::create_dir(&books).unwrap();
        for i in 0..limit {
            fs::write(books.join(format!("{i}.{suffix}")), b"bad").unwrap();
        }
        assert_eq!(inspect_books(&card.0).unwrap(), 0);
        fs::write(books.join(format!("extra.{suffix}")), b"bad").unwrap();
        assert_eq!(
            inspect_books(&card.0).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(!card.0.join("Sinopia").exists());
    }
}

#[test]
fn many_small_archive_reads_exhaust_the_shared_budget_without_a_partial_count() {
    let card = Card::new();
    let books = card.0.join("Books");
    fs::create_dir(&books).unwrap();
    let book = books.join("large.epub");
    fs::write(&book, EPUB).unwrap();
    let status = Command::new("python3")
        .args([
            "-c",
            r#"
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], "a") as out:
    for i in range(1800):
        out.writestr(f"unused/{i}", b"")
"#,
        ])
        .arg(&book)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(inspect_books(&card.0).unwrap(), 1);
    for i in 0..5 {
        fs::copy(&book, books.join(format!("copy{i}.epub"))).unwrap();
    }
    assert_eq!(
        inspect_books(&card.0).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(!card.0.join("Sinopia").exists());
}

#[derive(Default)]
struct Panel(u32);

impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.0 = checksum(frame);
        Ok(())
    }
}

fn boot<'a>(root: &'a Path, panel: &mut Panel) -> App<'a> {
    let before = snapshot(root);
    assert_eq!(inspect_books(root).unwrap(), 2);
    assert_eq!(snapshot(root), before);
    let mut app = App::open(root, Limits::embedded().frame(480, 800).unwrap()).unwrap();
    app.start(panel).unwrap();
    app
}

#[test]
fn inspection_leaves_fresh_shelf_and_saved_passage_intact() {
    let card = Card::new();
    let books = card.0.join("Books");
    fs::create_dir(&books).unwrap();
    let first = books.join("a.epub");
    fs::write(&first, EPUB).unwrap();
    another_epub(&first, &books.join("b.epub"));
    let crosspoint = card.0.join(".crosspoint");
    fs::create_dir(&crosspoint).unwrap();
    fs::write(crosspoint.join("settings.json"), b"{}").unwrap();
    let original = snapshot(&crosspoint);
    let mut panel = Panel::default();
    let mut app = boot(&card.0, &mut panel);
    let second = app.session().shelf().unwrap().books()[1].id.unwrap();
    assert_eq!(app.session().displayed(), None);
    assert!(!card.0.join("Sinopia").exists());
    let next = Button::Page(Input::Next);
    for button in [
        next,
        Button::Middle,
        next,
        Button::Middle,
        next,
        Button::Middle,
    ] {
        app.step(&mut panel, Event::Button(button), &SHELF_LABELS)
            .unwrap();
    }
    assert_eq!(app.session().reader().book_id(), second);
    let anchor = app.session().displayed().unwrap();
    assert_eq!(anchor.chapter, Some(1));
    let pixels = panel.0;
    drop(app);
    let app = boot(&card.0, &mut panel);
    assert_eq!(app.session().reader().book_id(), second);
    assert_eq!(app.session().displayed(), Some(anchor));
    assert_eq!(app.session().screen().size(), 25);
    assert_eq!(app.session().tools().totals().turns, 1);
    assert_eq!(panel.0, pixels);
    drop(app);
    assert_eq!(snapshot(&crosspoint), original);
}
