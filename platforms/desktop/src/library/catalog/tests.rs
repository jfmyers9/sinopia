use super::*;
use sinopia_core::{ProgressStore, ReadingPosition};
use sinopia_storage::FileProgressStore;
use std::{
    fs,
    time::{Duration, Instant},
};
use winit::keyboard::Key;

const EPUB: &[u8] = include_bytes!("../../../tests/fixtures/the-tide-clock.epub");

fn finish(shelf: &mut Catalog) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while shelf.advance() || shelf.pending_work() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
}

fn catalog(dir: &Path) -> Catalog {
    let mut shelf = Catalog::new(dir.join("books"), Some(dir.join("state")));
    shelf.set_progress_dir(dir.join("progress"));
    finish(&mut shelf);
    shelf
}

#[test]
fn unfinished_book_beyond_64_recents_survives_restart_rename_and_filtering() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let books = dir.join("books");
    fs::create_dir(&books).unwrap();
    let oldest = BookId::for_text("Story 0");
    let save = ReadingPosition {
        chapter: None,
        byte_offset: 3,
    };
    let mut store = FileProgressStore::new(dir.join("progress"));
    store.save(oldest, save).unwrap();
    let mut recent = Recent::load(Some(dir.join("state")));
    for i in 0..65 {
        let text = format!("Story {i}");
        let path = books.join(format!("story-{i:02}.txt"));
        fs::write(&path, &text).unwrap();
        recent.opened(BookId::for_text(&text), Some(&path)).unwrap();
    }
    fs::rename(books.join("story-00.txt"), books.join("a.txt")).unwrap();
    fs::write(books.join("aaa.txt"), "Unopened").unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("state/library-recent-v1"))
            .unwrap()
            .lines()
            .count(),
        64
    );
    let mut shelf = catalog(dir);
    shelf.toggle_continue();
    assert_eq!(shelf.len(), 65);
    shelf.set_page_size(65);
    assert_eq!(shelf.selected().unwrap().title, "story-64.txt");
    assert!(shelf.focus_row(64));
    assert_eq!(shelf.selected().unwrap().title, "a.txt");
    assert!(!shelf.is_recent(shelf.selected().unwrap()));
    shelf.search.focus();
    shelf.search.edit(&Key::Character("a.txt".into()));
    shelf.refilter();
    finish(&mut shelf);
    assert_eq!(shelf.len(), 1);
    let frame = Frame::new(480, 800, 384_000).unwrap();
    shelf.toggle_mark(Mark::Finished, &frame);
    assert_eq!(shelf.len(), 0);
    let mut shelf = catalog(dir);
    shelf.toggle_continue();
    finish(&mut shelf);
    assert_eq!(shelf.len(), 64);
    assert_eq!(store.load_checked(oldest).unwrap(), Some(save));
}

#[test]
fn older_saves_without_history_are_recovered_only_by_key_and_lookups_cancel() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let books = dir.join("books");
    fs::create_dir(&books).unwrap();
    fs::write(books.join("book.epub"), EPUB).unwrap();
    fs::write(books.join("novel.txt"), "Renamed story").unwrap();
    for i in 0..70 {
        fs::write(books.join(format!("{i}.txt")), "Unopened").unwrap();
    }
    let mut store = FileProgressStore::new(dir.join("progress"));
    let epub = sinopia_core::Publication::open(EPUB).unwrap().book_id();
    let text = BookId::for_text("Renamed story");
    let save = ReadingPosition {
        chapter: Some(1),
        byte_offset: 0,
    };
    store.save(epub, save).unwrap();
    store
        .save(
            text,
            ReadingPosition {
                chapter: None,
                byte_offset: 3,
            },
        )
        .unwrap();
    let mut shelf = catalog(dir);
    shelf.toggle_continue();
    assert!(shelf.advance());
    assert!(!shelf.pending_work());
    assert!(shelf.advance());
    assert!(shelf.pending_work());
    shelf.clear_filters();
    assert!(!shelf.pending_work());
    assert_eq!(shelf.len(), 72);
    shelf.toggle_continue();
    finish(&mut shelf);
    assert_eq!(shelf.len(), 2);
    assert_eq!(shelf.selected().unwrap().title, "novel.txt");
    assert!(shelf.step(Input::Next));
    assert_eq!(shelf.selected().unwrap().id, Some(epub));
    assert!(!shelf.is_recent(shelf.selected().unwrap()));
    assert!(!dir.join("state").exists());
    assert_eq!(store.load_checked(epub).unwrap(), Some(save));
    fs::write(books.join("novel.txt"), "Replacement").unwrap();
    shelf.rescan();
    finish(&mut shelf);
    assert_eq!(shelf.len(), 1);
    assert_eq!(shelf.selected().unwrap().id, Some(epub));
}

#[test]
fn epub_copies_show_the_folder_that_differs_even_when_names_match() {
    let mut book = Book {
        id: Some(BookId::for_text("One local edition")),
        title: "A title long enough to fill many rows ".repeat(12),
        author: String::new(),
        locations: vec![
            PathBuf::from("/lib/first/shared/story.epub"),
            PathBuf::from("/lib/second/shared/story.epub"),
            PathBuf::from("/lib/notes.txt"),
        ],
        availability: Availability::Available,
    };
    let copies: Vec<_> = epub_copies(&book).collect();
    assert_eq!(copies.len(), 2);
    assert!(copies[0].1.starts_with("1/2 · first/shared/story.epub"));
    assert!(copies[1].1.starts_with("2/2 · second/shared/story.epub"));
    assert!(copies.iter().all(|(_, title)| title.chars().count() <= 128));
    book.locations.remove(0);
    assert_eq!(epub_copies(&book).next().unwrap().1, book.title);
}
