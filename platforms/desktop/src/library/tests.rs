use super::*;
use crate::DEFAULT_FONT;
use catalog::Order;
use sinopia_core::{EpubLimits, PixelFormat, TextStyle, controls::Command::*};
use sinopia_storage::FileProgressStore;
use std::{
    env, fs,
    sync::atomic::{AtomicUsize, Ordering},
};

struct LibraryDir(PathBuf);

impl LibraryDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = env::temp_dir().join(format!(
            "sinopia-browser-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("books")).unwrap();
        Self(path)
    }

    fn books(&self) -> PathBuf {
        self.0.join("books")
    }

    fn browser(&self) -> Browser<'static, impl FnMut(&Path, &Frame) -> Result<Opened<'static>>> {
        let progress = self.0.join("progress");
        Browser {
            catalog: Catalog::new(self.books(), Recent::load(Some(self.0.join("state")))),
            reader: None,
            open: move |path: &Path, frame: &Frame| {
                reader::Options {
                    font: DEFAULT_FONT,
                    style: TextStyle::new(24),
                    limits: EpubLimits::default(),
                }
                .open(path, frame, Some(FileProgressStore::new(&progress)), || {
                    None
                })
            },
        }
    }
}

impl Drop for LibraryDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

const EPUB: &[u8] = include_bytes!("../../tests/fixtures/the-tide-clock.epub");
const TEXT: &[u8] = include_bytes!("../../tests/fixtures/the-tide-clock.txt");

fn draw(view: &dyn WindowView, frame: &mut Frame) -> Vec<u8> {
    view.draw(frame);
    assert!(frame.pixels().iter().any(|&p| p != 255));
    frame.pixels().to_vec()
}

#[test]
fn continue_reading_survives_restart_and_rename_in_both_orientations() {
    for (width, height) in [(480, 800), (800, 480)] {
        let mut frame = Frame::with_format(width, height, PixelFormat::Mono1, 48_000).unwrap();
        let temp = LibraryDir::new();
        let path = temp.books();
        fs::write(path.join("a.txt"), TEXT).unwrap();
        fs::write(path.join("b.epub"), EPUB).unwrap();
        let mut app = temp.browser();
        while app.advance() {}
        assert_eq!(app.catalog.selected().unwrap().title, "a.txt");
        let list = draw(&app, &mut frame);
        app.command(Select, &frame);
        assert_eq!(app.command(Right, &frame), Change::Turned);
        let text = draw(&app, &mut frame);
        assert_ne!(text, list);
        app.command(Back, &frame);
        assert_eq!(app.catalog.selected().unwrap().title, "a.txt");
        app.command(Down, &frame);
        assert_eq!(app.catalog.selected().unwrap().title, "The Tide Clock");
        app.command(Select, &frame);
        assert_eq!(app.command(Menu, &frame), Change::Opened);
        assert_eq!(app.command(Back, &frame), Change::Closed);
        assert!(app.reader.is_some());
        let first = draw(&app, &mut frame);
        assert_eq!(app.command(Right, &frame), Change::Turned);
        let passage = draw(&app, &mut frame);
        assert_ne!(first, passage);
        app.command(Back, &frame);
        assert!(app.reader.is_none());
        assert_eq!(app.catalog.selected().unwrap().title, "The Tide Clock");
        assert_eq!(app.catalog.focus, 0);
        assert_eq!(app.command(Back, &frame), Change::Exit);
        drop(app);

        fs::rename(path.join("b.epub"), path.join("changed.epub")).unwrap();
        let mut app = temp.browser();
        while app.advance() {}
        assert_eq!(
            app.catalog.selected().unwrap().locations,
            [path.join("changed.epub")]
        );
        app.command(Select, &frame);
        assert_eq!(draw(&app, &mut frame), passage);
        app.command(Back, &frame);
        app.command(Down, &frame);
        app.command(Select, &frame);
        assert_eq!(draw(&app, &mut frame), text);
        app.lifecycle(Cause::Close);
        drop(app);

        // Choose a name that sorts after the EPUB to check the text hint.
        fs::rename(path.join("a.txt"), path.join("z.txt")).unwrap();
        let mut app = temp.browser();
        while app.advance() {}
        assert_eq!(app.catalog.selected().unwrap().title, "z.txt");
        app.command(Select, &frame);
        assert_eq!(draw(&app, &mut frame), text);
    }
}

#[test]
fn navigation_during_scan_sort_and_return_preserves_selected_book() {
    let temp = LibraryDir::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    for i in 0..17 {
        fs::write(
            temp.books().join(format!("entry-{i:02}.txt")),
            format!("Book {i}"),
        )
        .unwrap();
    }
    fs::write(temp.books().join("last.epub"), EPUB).unwrap();
    let mut app = temp.browser();
    assert!(app.advance());
    assert!(app.catalog.scanning);
    assert_eq!(app.catalog.pages(), 2);
    app.command(Right, &frame);
    assert_eq!(app.catalog.focus, PAGE);
    let selected = app.catalog.selected().unwrap().locations.clone();
    while app.advance() {}
    assert_eq!(app.catalog.pages(), 3);
    assert_eq!(app.catalog.selected().unwrap().locations, selected);
    app.shortcut(Shortcut::Order, &frame);
    assert!(app.catalog.order == Order::Title);
    for _ in 0..3 {
        app.command(Left, &frame);
    }
    assert_eq!(app.catalog.selected().unwrap().title, "entry-00.txt");
    app.command(Right, &frame);
    app.command(Down, &frame);
    assert_eq!(app.catalog.selected().unwrap().title, "entry-07.txt");
    app.command(Select, &frame);
    app.command(Back, &frame);
    assert_eq!(app.catalog.focus, PAGE + 1);
    app.shortcut(Shortcut::Order, &frame);
    assert!(app.catalog.order == Order::Author);
    assert_eq!(app.catalog.selected().unwrap().title, "entry-07.txt");
    for _ in 0..3 {
        app.command(Left, &frame);
    }
    assert_eq!(app.catalog.selected().unwrap().author, "Sinopia");
    app.shortcut(Shortcut::Order, &frame);
    assert!(app.catalog.order == Order::Continue);
    assert_eq!(app.catalog.selected().unwrap().author, "Sinopia");
    for _ in 0..3 {
        app.command(Left, &frame);
    }
    assert_eq!(app.catalog.selected().unwrap().title, "entry-07.txt");
}

#[test]
fn unreadable_books_interrupted_rescan_and_failed_recent_write_are_recoverable() {
    let temp = LibraryDir::new();
    let path = temp.books();
    let frame = Frame::new(480, 800, 384000).unwrap();
    fs::write(temp.0.join("state"), "not a directory").unwrap();
    fs::write(path.join("bad.epub"), "broken").unwrap();
    fs::write(path.join("bad.txt"), [0xff]).unwrap();
    fs::write(path.join("good.epub"), EPUB).unwrap();
    for i in 0..10 {
        fs::write(path.join(format!("{i}.bin")), []).unwrap();
    }
    let mut app = temp.browser();
    while app.advance() {}
    app.command(Select, &frame);
    assert!(app.reader.is_none());
    assert!(app.catalog.message.is_some());
    app.command(Down, &frame);
    app.command(Down, &frame);
    assert_eq!(app.catalog.selected().unwrap().title, "bad.epub");
    app.command(Select, &frame);
    assert!(app.reader.is_none());
    app.command(Up, &frame);
    app.shortcut(Shortcut::Rescan, &frame);
    assert!(app.advance());
    let moved = temp.0.join("gone");
    fs::rename(&path, &moved).unwrap();
    while app.advance() {}
    assert!(app.catalog.message.is_some());
    assert_eq!(app.catalog.selected().unwrap().title, "The Tide Clock");
    app.command(Select, &frame);
    assert!(app.reader.is_none());
    fs::rename(moved, &path).unwrap();
    app.shortcut(Shortcut::Rescan, &frame);
    while app.advance() {}
    app.command(Select, &frame);
    assert!(app.reader.is_some());
    assert_eq!(app.command(Right, &frame), Change::Turned);
    app.command(Back, &frame);
    assert!(app.catalog.message.is_some());
    assert_eq!(app.catalog.selected().unwrap().title, "The Tide Clock");
}

#[test]
fn retry_an_empty_folder_and_open_another_copy_if_the_first_disappears() {
    let temp = LibraryDir::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    let path = temp.books();
    let mut app = temp.browser();
    while app.advance() {}
    assert!(app.catalog.selected().is_none());
    fs::write(path.join("a.epub"), EPUB).unwrap();
    fs::write(path.join("b.epub"), EPUB).unwrap();
    app.command(Select, &frame);
    while app.advance() {}
    assert_eq!(app.catalog.selected().unwrap().locations.len(), 2);
    fs::remove_file(path.join("a.epub")).unwrap();
    app.command(Select, &frame);
    assert!(app.reader.is_some());
    app.command(Back, &frame);
    assert_eq!(app.catalog.focus, 0);
}

#[test]
fn interrupted_rescan_retains_text_order_after_restart() {
    let temp = LibraryDir::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    for i in 0..10 {
        fs::write(temp.books().join(format!("{i}.txt")), format!("Book {i}")).unwrap();
    }
    let mut app = temp.browser();
    while app.advance() {}
    app.command(Right, &frame);
    app.command(Select, &frame);
    app.command(Back, &frame);
    drop(app);
    let mut app = temp.browser();
    while app.advance() {}
    assert_eq!(app.catalog.selected().unwrap().title, "6.txt");
    app.shortcut(Shortcut::Rescan, &frame);
    app.advance();
    fs::rename(temp.books(), temp.0.join("removed")).unwrap();
    while app.advance() {}
    assert_eq!(app.catalog.focus, 0);
    assert_eq!(app.catalog.selected().unwrap().title, "6.txt");
}
