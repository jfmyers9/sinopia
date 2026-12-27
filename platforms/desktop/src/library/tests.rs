use super::*;
use crate::{progress::statistics::Statistics, typography::Typography};
use catalog::{Order, PAGE};
use sinopia_core::{EpubLimits, PixelFormat, controls::Command::*};
use sinopia_storage::FileProgressStore;
use std::{
    env, fs,
    sync::atomic::{AtomicUsize, Ordering},
};

mod all_books;
mod gestures;
mod navigation;

pub(super) struct LibraryDir(PathBuf, Typography);

impl LibraryDir {
    pub(super) fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = env::temp_dir().join(format!(
            "sinopia-browser-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("books")).unwrap();
        let types = Typography::load(
            &Frame::new(480, 800, 384000).unwrap(),
            24,
            Default::default(),
            Some(path.join("settings")),
        )
        .unwrap();
        Self(path, types)
    }

    pub(super) fn books(&self) -> PathBuf {
        self.0.join("books")
    }

    pub(super) fn browser<'a>(
        &'a self,
    ) -> Browser<'a, impl FnMut(&Path, &Frame, u16, Option<BookId>) -> Result<Opened<'a>>> {
        let progress = self.0.join("progress");
        let mut browser = Browser::with_state(
            self.books(),
            Some(self.0.join("state")),
            Statistics::new(Some(self.0.join("statistics"))),
            move |path: &Path, frame: &Frame, scale: u16, expected| {
                reader::Options {
                    typography: &self.1,
                    limits: EpubLimits::default(),
                }
                .open_edition(
                    (path, expected),
                    frame,
                    scale,
                    Some(FileProgressStore::new(&progress)),
                    || None,
                    Statistics::new(Some(self.0.join("statistics"))),
                )
            },
        );
        browser.shelf.cache.progress = Some(self.0.join("progress"));
        browser.catalog.set_progress_dir(self.0.join("progress"));
        browser.set_settings(Some(self.0.join("settings")));
        #[cfg(feature = "networking")]
        browser.set_progress_dir(self.0.join("progress"));
        browser.set_folder_picker(|| crate::launcher::Picked::Cancelled);
        browser
    }
}

impl Drop for LibraryDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

pub(super) const EPUB: &[u8] = include_bytes!("../../tests/fixtures/the-tide-clock.epub");
pub(super) const TEXT: &[u8] = include_bytes!("../../tests/fixtures/the-tide-clock.txt");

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
        assert_eq!(app.catalog.navigation().selected(), Some(0));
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
    assert_eq!(app.catalog.navigation().page_count(), 2);
    app.command(Right, &frame);
    assert_eq!(app.catalog.navigation().selected(), Some(PAGE));
    let selected = app.catalog.selected().unwrap().locations.clone();
    while app.advance() {}
    assert_eq!(
        app.catalog.navigation().page_count(),
        18usize.div_ceil(PAGE)
    );
    assert_eq!(app.catalog.selected().unwrap().locations, selected);
    app.shortcut(Shortcut::Order, &frame);
    assert!(app.catalog.order == Order::Title);
    for _ in 0..app.catalog.navigation().page_count() {
        app.command(Left, &frame);
    }
    assert_eq!(app.catalog.selected().unwrap().title, "entry-00.txt");
    app.command(Right, &frame);
    app.command(Down, &frame);
    assert_eq!(
        app.catalog.selected().unwrap().title,
        format!("entry-{:02}.txt", PAGE + 1)
    );
    app.command(Select, &frame);
    app.command(Back, &frame);
    assert_eq!(app.catalog.navigation().selected(), Some(PAGE + 1));
    app.shortcut(Shortcut::Order, &frame);
    assert!(app.catalog.order == Order::Author);
    assert_eq!(
        app.catalog.selected().unwrap().title,
        format!("entry-{:02}.txt", PAGE + 1)
    );
    for _ in 0..app.catalog.navigation().page_count() {
        app.command(Left, &frame);
    }
    assert_eq!(app.catalog.selected().unwrap().author, "Sinopia");
    app.shortcut(Shortcut::Order, &frame);
    assert!(app.catalog.order == Order::Continue);
    assert_eq!(app.catalog.selected().unwrap().author, "Sinopia");
    for _ in 0..app.catalog.navigation().page_count() {
        app.command(Left, &frame);
    }
    assert_eq!(
        app.catalog.selected().unwrap().title,
        format!("entry-{:02}.txt", PAGE + 1)
    );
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
    assert_eq!(app.command(Select, &frame), Change::None);
    while app.advance() {}
    assert!(app.catalog.selected().is_none());
    fs::write(path.join("a.epub"), EPUB).unwrap();
    fs::write(path.join("b.epub"), EPUB).unwrap();
    assert_eq!(app.command(Select, &frame), Change::Redraw);
    assert!(app.catalog.scanning);
    while app.advance() {}
    assert_eq!(app.catalog.selected().unwrap().locations.len(), 2);
    fs::remove_file(path.join("a.epub")).unwrap();
    app.command(Select, &frame);
    assert!(app.reader.is_some());
    app.command(Back, &frame);
    assert_eq!(app.catalog.navigation().selected(), Some(0));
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
    assert_eq!(app.catalog.selected().unwrap().title, format!("{PAGE}.txt"));
    app.shortcut(Shortcut::Rescan, &frame);
    app.advance();
    fs::rename(temp.books(), temp.0.join("removed")).unwrap();
    while app.advance() {}
    assert_eq!(app.catalog.navigation().selected(), Some(0));
    assert_eq!(app.catalog.selected().unwrap().title, format!("{PAGE}.txt"));
}

#[test]
fn library_reader_shares_typography_and_closes_each_statistics_session() {
    let temp = LibraryDir::new();
    fs::write(temp.books().join("book.epub"), EPUB).unwrap();
    let mut frame = Frame::with_format(800, 480, PixelFormat::Mono1, 48000).unwrap();
    let mut browser = temp.browser();
    while browser.advance() {}
    browser.command(Select, &frame);
    browser.command(Menu, &frame);
    browser.command(Right, &frame);
    assert_eq!(browser.command(Select, &frame), Change::Reflow);
    assert_eq!(temp.1.layout().1.font_size, 25);
    assert_eq!(browser.command(Right, &frame), Change::Turned);
    let page = draw(&browser, &mut frame);
    browser.command(Back, &frame);
    browser.command(Select, &frame);
    assert_eq!(page, draw(&browser, &mut frame));
    assert_eq!(
        browser.shortcut(Shortcut::Statistics, &frame),
        Change::Opened
    );
    let title = browser.statistics_title().unwrap();
    assert!(
        title.contains("Sessions   2") && title.contains("Page turns   1"),
        "{title}"
    );
    assert_eq!(browser.command(Back, &frame), Change::Closed);
    assert_eq!(page, draw(&browser, &mut frame));
    browser.command(Back, &frame);
    assert!(browser.library_title().is_some());
}

fn press(view: &mut dyn WindowView, key: &str, frame: &Frame) -> Change {
    crate::window::handle_key(view, &winit::keyboard::Key::Character(key.into()), frame)
}

#[test]
fn favourites_survive_rename_rescan_restart_and_filtering() {
    for (w, h) in [(480, 800), (800, 480)] {
        let temp = LibraryDir::new();
        let root = temp.books();
        let mut frame = Frame::with_format(w, h, PixelFormat::Mono1, 48000).unwrap();
        fs::write(root.join("a.txt"), TEXT).unwrap();
        fs::write(root.join("b.txt"), "Unmarked").unwrap();
        fs::write(root.join("book.epub"), EPUB).unwrap();
        let mut app = temp.browser();
        while app.advance() {}
        app.command(Down, &frame);
        app.command(Down, &frame);
        let id = app.catalog.selected().unwrap().id.unwrap();
        let unmarked = draw(&app, &mut frame);
        assert_eq!(press(&mut app, "f", &frame), Change::Redraw);
        assert_ne!(unmarked, draw(&app, &mut frame));
        assert_eq!(app.catalog.navigation().selected(), Some(2));
        press(&mut app, "V", &frame);
        draw(&app, &mut frame);
        assert_eq!(app.catalog.page().count(), 1);
        assert_eq!(app.catalog.selected().unwrap().id, Some(id));
        fs::rename(root.join("book.epub"), root.join("moved.epub")).unwrap();
        press(&mut app, "r", &frame);
        while app.advance() {}
        assert_eq!(
            app.catalog.selected().unwrap().locations,
            [root.join("moved.epub")]
        );
        press(&mut app, "v", &frame);
        assert_eq!(app.catalog.navigation().selected(), Some(2));
        app.command(Up, &frame);
        press(&mut app, "v", &frame);
        press(&mut app, "v", &frame);
        assert_eq!(app.catalog.selected().unwrap().title, "b.txt");
        app.command(Up, &frame);
        press(&mut app, "F", &frame);
        assert!(!temp.0.join("state/library-recent-v1").exists());
        assert!(!temp.0.join("progress").exists());
        assert!(!temp.0.join("statistics").exists());
        drop(app);

        fs::rename(root.join("a.txt"), root.join("c.txt")).unwrap();
        fs::rename(root.join("moved.epub"), root.join("again.epub")).unwrap();
        let mut app = temp.browser();
        while app.advance() {}
        assert!(!app.catalog.favourites_only);
        press(&mut app, "v", &frame);
        assert_eq!(
            app.catalog
                .page()
                .map(|b| b.title.as_str())
                .collect::<Vec<_>>(),
            ["c.txt", "The Tide Clock"]
        );
        app.command(Down, &frame);
        app.command(Select, &frame);
        let page = draw(&app, &mut frame);
        assert_eq!(press(&mut app, "F", &frame), Change::None);
        assert_eq!(press(&mut app, "V", &frame), Change::Redraw);
        assert!(app.reader_tools().selection);
        assert_eq!(app.command(Back, &frame), Change::Redraw);
        assert!(!app.reader_tools().selection);
        assert_eq!(page, draw(&app, &mut frame));
        app.command(Back, &frame);
        assert!(app.catalog.favourites_only);
        assert_eq!(app.catalog.navigation().selected(), Some(0));
        assert_eq!(app.catalog.selected().unwrap().id, Some(id));
        app.shortcut(Shortcut::Order, &frame);
        assert_eq!(app.catalog.navigation().selected(), Some(1));
        app.shortcut(Shortcut::Order, &frame);
        assert_eq!(app.catalog.navigation().selected(), Some(0));
        press(&mut app, "f", &frame);
        assert_eq!(app.catalog.selected().unwrap().title, "c.txt");
        press(&mut app, "f", &frame);
        assert!(app.catalog.selected().is_none());
        assert_eq!(app.catalog.navigation().page_count(), 1);
        let empty = draw(&app, &mut frame);
        press(&mut app, "v", &frame);
        assert_eq!(app.catalog.selected().unwrap().title, "c.txt");
        assert_ne!(draw(&app, &mut frame), empty);
        drop(app);

        let mut app = temp.browser();
        while app.advance() {}
        press(&mut app, "v", &frame);
        assert!(app.catalog.selected().is_none());
    }
}

#[test]
fn favourites_filter_never_leaks_unmarked_preview_rows_and_clamps_focus() {
    let temp = LibraryDir::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    for i in 0..21 {
        fs::write(
            temp.books().join(format!("{i:02}.txt")),
            format!("Text {i}"),
        )
        .unwrap();
    }
    let mut app = temp.browser();
    while app.advance() {}
    for _ in 0..PAGE + 1 {
        press(&mut app, "f", &frame);
        app.command(Down, &frame);
        app.command(Down, &frame);
    }
    drop(app);

    let mut app = temp.browser();
    press(&mut app, "v", &frame);
    while app.advance() {
        for book in app.catalog.page() {
            assert!(app.catalog.is_favourite(book));
            assert!(
                book.title
                    .trim_end_matches(".txt")
                    .parse::<usize>()
                    .unwrap()
                    .is_multiple_of(2)
            );
        }
    }
    assert_eq!(app.catalog.navigation().page_count(), 2);
    app.command(Right, &frame);
    assert_eq!(app.catalog.navigation().selected(), Some(PAGE));
    press(&mut app, "F", &frame);
    assert_eq!(app.catalog.navigation().selected(), Some(PAGE - 1));
    assert_eq!(app.catalog.navigation().page_count(), 1);
    assert_eq!(app.catalog.page().count(), PAGE);
    press(&mut app, "r", &frame);
    while app.advance() {}
    assert_eq!(app.catalog.navigation().selected(), Some(PAGE - 1));
}

#[test]
fn favourites_retry_preserves_previous_file_and_focused_row() {
    let temp = LibraryDir::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    fs::write(temp.books().join("book.epub"), EPUB).unwrap();
    fs::write(temp.books().join("a.txt"), TEXT).unwrap();
    let mut app = temp.browser();
    while app.advance() {}
    press(&mut app, "f", &frame);
    app.command(Down, &frame);
    let state = temp.0.join("state");
    let file = state.join("library-favourites-v1");
    let previous = fs::read(&file).unwrap();
    // Block creation of the temporary file even under a privileged test runner.
    let blocked = file.with_extension(format!("{}.tmp", std::process::id()));
    fs::create_dir(&blocked).unwrap();
    press(&mut app, "f", &frame);
    assert!(app.catalog.message.as_ref().unwrap().contains("retry"));
    assert_eq!(app.catalog.navigation().selected(), Some(1));
    assert!(!app.catalog.is_favourite(app.catalog.selected().unwrap()));
    assert_eq!(fs::read(&file).unwrap(), previous);
    fs::remove_dir(blocked).unwrap();
    press(&mut app, "f", &frame);
    assert!(app.catalog.message.is_none());
    assert!(app.catalog.is_favourite(app.catalog.selected().unwrap()));
    drop(app);
    let mut app = temp.browser();
    while app.advance() {}
    press(&mut app, "v", &frame);
    assert_eq!(app.catalog.page().count(), 2);
}

#[test]
fn favourites_keep_the_live_text_row_on_an_in_place_rename() {
    let temp = LibraryDir::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    let root = temp.books();
    fs::write(root.join("a.txt"), TEXT).unwrap();
    fs::write(root.join("b.txt"), "other").unwrap();
    let mut app = temp.browser();
    while app.advance() {}
    press(&mut app, "f", &frame);
    app.command(Down, &frame);
    press(&mut app, "f", &frame);
    press(&mut app, "v", &frame);
    app.command(Select, &frame);
    app.command(Back, &frame);
    fs::rename(root.join("b.txt"), root.join("new.txt")).unwrap();
    press(&mut app, "r", &frame);
    while app.advance() {}
    assert_eq!(app.catalog.selected().unwrap().title, "new.txt");
    assert_eq!(app.catalog.page().count(), 2);
}

#[test]
fn paged_navigation_needs_no_heap_for_virtual_or_desktop_rows() {
    use sinopia_storage::library::PagedSelection;
    use std::{hint::black_box, num::NonZeroUsize};

    let page_size = NonZeroUsize::new(PAGE).unwrap();
    assert_eq!(size_of::<PagedSelection>(), 3 * size_of::<usize>());
    let virtual_list = allocation_counter::measure(|| {
        let len = black_box(usize::MAX);
        let mut nav = PagedSelection::new(len, page_size);
        nav.restore(len, len - 2);
        assert!(nav.turn_page(Input::Next));
        assert_eq!(nav.selected(), Some(len - 1));
        assert_eq!(nav.visible().end, len);
        assert!(nav.step(Input::Previous));
        assert!(nav.turn_page(Input::Previous));
        nav.resize(0);
        assert!(nav.visible().is_empty());
        nav.restore(len, len / 2);
        assert!(nav.visible().len() <= PAGE);
        black_box(nav);
    });
    assert_eq!(virtual_list.count_total, 0);

    // Exclude the filesystem, desktop ordering index and rendering. Exercise
    // the actual input path and read only the borrowed rows on each page.
    let temp = LibraryDir::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    let len = 2 * PAGE + 1;
    for i in 0..len {
        fs::write(temp.books().join(format!("{i:02}.txt")), []).unwrap();
    }
    let mut app = temp.browser();
    while app.advance() {}
    let desktop = allocation_counter::measure(|| {
        for (command, expected) in [
            (Down, 1),
            (Right, PAGE + 1),
            (Turn(Input::Next), len - 1),
            (Right, len - 1),
            (Turn(Input::Previous), PAGE),
            (Up, PAGE - 1),
            (Left, 0),
        ] {
            app.command(command, &frame);
            let nav = app.catalog.navigation();
            assert_eq!(nav.selected(), Some(expected));
            assert_eq!(app.catalog.page().count(), nav.visible().len());
            assert_eq!(
                app.catalog.page().nth(nav.focus_in_page().unwrap()),
                app.catalog.selected()
            );
        }
    });
    assert_eq!(desktop.count_total, 0);
}

#[test]
fn rescan_and_empty_favourites_restore_the_selected_book_on_its_new_page() {
    let temp = LibraryDir::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    for i in 0..2 * PAGE {
        fs::write(temp.books().join(format!("book-{i:02}.txt")), []).unwrap();
    }
    let mut app = temp.browser();
    assert!(app.advance());
    app.command(Right, &frame);
    app.shortcut(Shortcut::Rescan, &frame);
    assert_eq!(app.catalog.navigation().visible(), 0..0);
    assert!(app.catalog.selected().is_none());
    while app.advance() {}

    app.command(Right, &frame);
    app.command(Up, &frame);
    let selected = app.catalog.selected().unwrap().locations.clone();
    press(&mut app, "v", &frame);
    assert_eq!(app.catalog.navigation().focus_in_page(), None);
    assert!(app.catalog.page().next().is_none());
    app.command(Right, &frame);
    fs::write(temp.books().join("a.txt"), []).unwrap();
    press(&mut app, "r", &frame);
    while app.advance() {
        assert!(app.catalog.navigation().selected().is_none());
        assert_eq!(app.catalog.page().count(), 0);
    }
    press(&mut app, "v", &frame);
    assert_eq!(app.catalog.selected().unwrap().locations, selected);
    assert_eq!(app.catalog.navigation().visible(), PAGE..2 * PAGE);
    assert_eq!(app.catalog.navigation().focus_in_page(), Some(0));
}

fn named(view: &mut dyn WindowView, key: NamedKey, frame: &Frame) -> Change {
    crate::window::handle_key(view, &Key::Named(key), frame)
}

#[test]
fn focused_search_edits_unicode_and_consumes_library_shortcuts() {
    let temp = LibraryDir::new();
    fs::write(temp.books().join("a.txt"), "other").unwrap();
    fs::write(temp.books().join("東京 tide.txt"), TEXT).unwrap();
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
    let mut app = temp.browser();
    while app.advance() {}
    let initial = draw(&app, &mut frame);
    let title = app.library_title().unwrap();
    assert!(title.starts_with("↑ ↓ select") && title.ends_with("  •  a.txt"));
    assert_eq!(press(&mut app, "/", &frame), Change::Redraw);
    assert!(app.search_focused());
    assert!(draw(&app, &mut frame) != initial);
    for key in ["f", "V", "x", "C", "r", "s", "d", "t", "a", "/"] {
        press(&mut app, key, &frame);
    }
    assert_eq!(app.catalog.search.query(), "fVxCrsdta/");
    assert!(!app.catalog.scanning);
    assert!(app.catalog.order == Order::Continue);
    assert!(!app.catalog.favourites_only && !app.catalog.finished_only);
    assert!(!temp.0.join("state").exists());
    assert!(app.catalog.selected().is_none());
    let empty = draw(&app, &mut frame);
    named(&mut app, NamedKey::Clear, &frame);
    assert!(app.search_focused());
    assert!(draw(&app, &mut frame) != empty);

    press(&mut app, "東🙂京", &frame);
    named(&mut app, NamedKey::ArrowLeft, &frame);
    named(&mut app, NamedKey::Backspace, &frame);
    named(&mut app, NamedKey::ArrowRight, &frame);
    named(&mut app, NamedKey::Space, &frame);
    press(&mut app, "TIDE", &frame);
    named(&mut app, NamedKey::Home, &frame);
    named(&mut app, NamedKey::Delete, &frame);
    press(&mut app, "東", &frame);
    named(&mut app, NamedKey::End, &frame);
    assert_eq!(app.catalog.search.query(), "東京 TIDE");
    assert!(app.library_title().unwrap().contains("東京 TIDE"));
    assert_eq!(app.catalog.page().count(), 1);
    named(&mut app, NamedKey::Enter, &frame);
    assert!(!app.search_focused() && app.reader.is_none());
    assert_eq!(app.catalog.selected().unwrap().title, "東京 tide.txt");
    named(&mut app, NamedKey::Tab, &frame);
    assert!(app.catalog.order == Order::Title);
    named(&mut app, NamedKey::Enter, &frame);
    assert!(app.reader.is_some());
    assert_eq!(press(&mut app, "/", &frame), Change::Opened);
    assert!(app.search_focused());
    press(&mut app, "tide", &frame);
    while app.advance() {}
    assert_eq!(app.catalog.search.query(), "東京 TIDE");
    assert_eq!(named(&mut app, NamedKey::Escape, &frame), Change::Closed);
    assert!(!app.search_focused());
    for key in ["x", "c"] {
        assert_eq!(press(&mut app, key, &frame), Change::None);
    }
    named(&mut app, NamedKey::Escape, &frame);
    assert_eq!(app.catalog.search.query(), "東京 TIDE");
    assert_eq!(named(&mut app, NamedKey::Escape, &frame), Change::Redraw);
    assert_eq!(app.catalog.page().count(), 2);
    assert_eq!(app.catalog.selected().unwrap().title, "東京 tide.txt");
    press(&mut app, "/", &frame);
    press(&mut app, &"🙂".repeat(100), &frame);
    assert_eq!(app.catalog.search.query().len(), 256);
    assert!(app.catalog.search.field().ends_with('|'));
    assert_eq!(named(&mut app, NamedKey::Escape, &frame), Change::Redraw);
    assert!(!app.search_focused());
    assert!(app.catalog.search.query().is_empty());
    assert_eq!(named(&mut app, NamedKey::Escape, &frame), Change::Exit);
}

#[test]
fn finished_copies_share_marks_without_rewriting_legacy_favourites_or_progress() {
    let temp = LibraryDir::new();
    let root = temp.books();
    let state = temp.0.join("state");
    fs::create_dir(&state).unwrap();
    fs::write(root.join("a.epub"), EPUB).unwrap();
    fs::write(root.join("archive.epub"), EPUB).unwrap();
    fs::write(root.join("b.txt"), TEXT).unwrap();
    let id = sinopia_core::Publication::open(EPUB).unwrap().book_id();
    let legacy = format!("{id}\n");
    let favourites = state.join("library-favourites-v1");
    fs::write(&favourites, &legacy).unwrap();
    let mut frame = Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap();
    let mut app = temp.browser();
    while app.advance() {}
    press(&mut app, "/", &frame);
    press(&mut app, "cloCK SINOPIA archive", &frame);
    named(&mut app, NamedKey::Enter, &frame);
    assert_eq!(app.catalog.page().count(), 1);
    assert_eq!(app.catalog.selected().unwrap().locations.len(), 2);
    press(&mut app, "v", &frame);
    let before = draw(&app, &mut frame);
    press(&mut app, "x", &frame);
    assert!(draw(&app, &mut frame) != before);
    press(&mut app, "c", &frame);
    assert_eq!(app.catalog.selected().unwrap().id, Some(id));
    assert_eq!(fs::read_to_string(&favourites).unwrap(), legacy);
    assert!(!state.join("library-recent-v1").exists());
    for dir in ["progress", "statistics", "settings"] {
        assert!(!temp.0.join(dir).exists());
    }
    fs::remove_file(root.join("a.epub")).unwrap();
    fs::rename(root.join("archive.epub"), root.join("renamed.epub")).unwrap();
    press(&mut app, "r", &frame);
    while app.advance() {}
    assert!(app.catalog.selected().is_none());
    named(&mut app, NamedKey::Escape, &frame);
    assert_eq!(
        app.catalog.selected().unwrap().locations,
        [root.join("renamed.epub")]
    );
    drop(app);

    let mut app = temp.browser();
    while app.advance() {}
    press(&mut app, "C", &frame);
    assert_eq!(app.catalog.selected().unwrap().id, Some(id));
    assert!(app.catalog.is_favourite(app.catalog.selected().unwrap()));
    press(&mut app, "v", &frame);
    press(&mut app, "X", &frame);
    assert!(app.catalog.selected().is_none());
    draw(&app, &mut frame);
    press(&mut app, "c", &frame);
    assert!(app.catalog.is_favourite(app.catalog.selected().unwrap()));
    assert_eq!(fs::read_to_string(&favourites).unwrap(), legacy);
    drop(app);
    let mut app = temp.browser();
    while app.advance() {}
    press(&mut app, "c", &frame);
    assert!(app.catalog.selected().is_none());
}

#[test]
fn finished_text_hints_follow_renames_and_filter_each_preview_batch() {
    let temp = LibraryDir::new();
    let root = temp.books();
    let frame = Frame::new(480, 800, 384_000).unwrap();
    for n in 0..23 {
        fs::write(root.join(format!("volume-{n:02}.txt")), format!("Book {n}")).unwrap();
    }
    let mut app = temp.browser();
    while app.advance() {}
    for _ in 0..7 {
        press(&mut app, "x", &frame);
        app.command(Down, &frame);
    }
    drop(app);
    fs::rename(root.join("volume-00.txt"), root.join("volume-99.txt")).unwrap();
    let mut app = temp.browser();
    press(&mut app, "c", &frame);
    press(&mut app, "/", &frame);
    press(&mut app, "volume", &frame);
    while app.advance() {
        for book in app.catalog.page() {
            assert!(app.catalog.is_finished(book));
            assert!(book.title.starts_with("volume"));
        }
    }
    named(&mut app, NamedKey::Enter, &frame);
    assert_eq!(app.catalog.navigation().page_count(), 2);
    app.command(Right, &frame);
    app.command(Down, &frame);
    assert_eq!(app.catalog.selected().unwrap().title, "volume-99.txt");
    app.command(Select, &frame);
    app.command(Back, &frame);
    fs::rename(root.join("volume-99.txt"), root.join("volume-88.txt")).unwrap();
    press(&mut app, "r", &frame);
    while app.advance() {}
    assert_eq!(app.catalog.selected().unwrap().title, "volume-88.txt");
    app.command(Right, &frame);
    assert_eq!(app.catalog.page().count(), 2);
    press(&mut app, "x", &frame);
    assert_eq!(app.catalog.page().count(), 1);
}

#[test]
fn finished_write_failure_is_independent_and_retry_preserves_selection() {
    let temp = LibraryDir::new();
    fs::write(temp.books().join("a.txt"), TEXT).unwrap();
    fs::write(temp.books().join("b.epub"), EPUB).unwrap();
    let frame = Frame::new(480, 800, 384_000).unwrap();
    let mut app = temp.browser();
    while app.advance() {}
    press(&mut app, "x", &frame);
    let file = temp.0.join("state/library-finished-v1");
    let original = fs::read(&file).unwrap();
    app.command(Down, &frame);
    let blocked = file.with_extension(format!("{}.tmp", std::process::id()));
    fs::create_dir(&blocked).unwrap();
    press(&mut app, "x", &frame);
    assert!(app.catalog.message.as_ref().unwrap().contains("retry"));
    assert_eq!(app.catalog.navigation().selected(), Some(1));
    assert!(!app.catalog.is_finished(app.catalog.selected().unwrap()));
    press(&mut app, "f", &frame);
    assert_eq!(fs::read(&file).unwrap(), original);
    fs::remove_dir(blocked).unwrap();
    press(&mut app, "x", &frame);
    assert!(app.catalog.is_finished(app.catalog.selected().unwrap()));
    press(&mut app, "c", &frame);
    assert_eq!(app.catalog.page().count(), 2);
    press(&mut app, "v", &frame);
    assert_eq!(app.catalog.page().count(), 1);
    press(&mut app, "f", &frame);
    assert!(app.catalog.selected().is_none());
    press(&mut app, "v", &frame);
    assert_eq!(app.catalog.page().count(), 2);
}

#[test]
fn empty_search_stays_filtered_through_scan_and_new_results() {
    let temp = LibraryDir::new();
    let frame = Frame::new(480, 800, 384_000).unwrap();
    for n in 0..20 {
        fs::write(temp.books().join(format!("entry-{n}.txt")), TEXT).unwrap();
    }
    let mut app = temp.browser();
    press(&mut app, "/", &frame);
    press(&mut app, "miss", &frame);
    while app.advance() {
        assert!(app.catalog.selected().is_none());
    }
    named(&mut app, NamedKey::Enter, &frame);
    assert_eq!(named(&mut app, NamedKey::Enter, &frame), Change::None);
    assert!(app.reader.is_none() && !app.catalog.scanning);
    fs::write(temp.books().join("missing.txt"), TEXT).unwrap();
    press(&mut app, "r", &frame);
    while app.advance() {}
    assert_eq!(app.catalog.selected().unwrap().title, "missing.txt");
    press(&mut app, "/", &frame);
    assert_eq!(app.catalog.search.query(), "miss");
    press(&mut app, "ing", &frame);
    named(&mut app, NamedKey::Tab, &frame);
    assert!(!app.search_focused());
    assert!(app.catalog.order == Order::Continue);
    assert_eq!(app.catalog.page().count(), 1);
    named(&mut app, NamedKey::Escape, &frame);
    assert_eq!(app.catalog.navigation().page_count(), 5);
    assert_eq!(app.catalog.selected().unwrap().title, "missing.txt");
}

#[test]
fn finished_filter_and_search_do_not_change_a_saved_passage_or_count_turns() {
    let temp = LibraryDir::new();
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
    fs::write(temp.books().join("book.epub"), EPUB).unwrap();
    let mut app = temp.browser();
    while app.advance() {}
    app.command(Select, &frame);
    app.command(Menu, &frame);
    app.command(Right, &frame);
    assert_eq!(app.command(Select, &frame), Change::Reflow);
    assert_eq!(app.command(Right, &frame), Change::Turned);
    let passage = draw(&app, &mut frame);
    app.command(Back, &frame);
    let recent = temp.0.join("state/library-recent-v1");
    let settings = temp.0.join("settings/typography-v1");
    let before = (fs::read(&recent).unwrap(), fs::read(&settings).unwrap());
    press(&mut app, "x", &frame);
    drop(app);
    let mut app = temp.browser();
    while app.advance() {}
    press(&mut app, "c", &frame);
    press(&mut app, "/", &frame);
    press(&mut app, "tide book.epub", &frame);
    named(&mut app, NamedKey::Enter, &frame);
    assert_eq!(
        (fs::read(recent).unwrap(), fs::read(settings).unwrap()),
        before
    );
    let filtered = draw(&app, &mut frame);
    assert_eq!(press(&mut app, "s", &frame), Change::Opened);
    while app.advance() {}
    let saved = app.statistics_title().unwrap();
    assert!(
        saved.contains("All books")
            && saved.contains("Sessions   1")
            && saved.contains("Page turns   1"),
        "{saved}"
    );
    assert_eq!(press(&mut app, "S", &frame), Change::Closed);
    assert_eq!(draw(&app, &mut frame), filtered);
    app.command(Select, &frame);
    assert!(draw(&app, &mut frame) == passage);
    assert_eq!(press(&mut app, "s", &frame), Change::Opened);
    let title = app.statistics_title().unwrap();
    assert!(
        title.contains("Sessions   2") && title.contains("Page turns   1"),
        "{title}"
    );
    app.lifecycle(Cause::Close);
}

#[test]
fn fluid_resize_scales_library_and_opens_books_at_active_display_scale() {
    let temp = LibraryDir::new();
    fs::write(temp.books().join("book.epub"), EPUB).unwrap();
    let mut app = temp.browser();
    while app.advance() {}

    // Tiny frames that cannot hold five library rows are rejected cleanly.
    let tiny = Frame::new(150, 400, 150 * 400).unwrap();
    assert!(!app.resize(&tiny, 200));
    assert_eq!(app.scale_percent, 100);

    // Resizing to a 2x Retina viewport updates library rendering and scale.
    let mut retina = Frame::new(1280, 1720, 1280 * 1720).unwrap();
    assert!(app.resize(&retina, 200));
    assert_eq!(app.scale_percent, 200);
    app.draw(&mut retina);

    // Opening a book from the Retina library lays it out directly at 200% scale.
    assert_eq!(app.command(Select, &retina), Change::Redraw);
    assert!(app.reader.is_some());
    app.draw(&mut retina);
    let retina_pixels = retina.pixels().to_vec();

    // Dragging to a 1x landscape viewport reflows the open book and preserves library return.
    let mut standard = Frame::new(900, 680, 900 * 680).unwrap();
    assert!(app.resize(&standard, 100));
    assert_eq!(app.scale_percent, 100);
    app.draw(&mut standard);
    assert_ne!(standard.pixels().len(), retina_pixels.len());

    // Returning to the library renders cleanly at the 1x viewport size.
    assert_eq!(app.command(Back, &standard), Change::Redraw);
    assert!(app.reader.is_none());
    app.draw(&mut standard);
}

#[test]
fn switch_library_folder_action_and_dropped_paths_update_catalog_and_remembered_dir() {
    use sinopia_core::touch::Gesture::Tap;
    use std::collections::VecDeque;

    let temp = LibraryDir::new();
    let other = temp.0.join("second-shelf");
    fs::create_dir(&other).unwrap();
    fs::write(temp.books().join("first.txt"), TEXT).unwrap();
    let second_epub = other.join("second.epub");
    fs::write(&second_epub, EPUB).unwrap();

    let frame = Frame::new(480, 800, 384_000).unwrap();
    let mut picks = VecDeque::from([
        crate::launcher::Picked::Cancelled,
        crate::launcher::Picked::Unavailable,
        crate::launcher::Picked::Path(other.clone()),
    ]);
    let mut app = temp.browser();
    app.set_folder_picker(move || {
        picks
            .pop_front()
            .unwrap_or(crate::launcher::Picked::Cancelled)
    });
    while app.advance() {}
    assert_eq!(app.catalog.selected().unwrap().title, "first.txt");
    assert!(state::load_library_dir(&temp.0.join("settings")).is_none());

    // Open Library options and choose "Switch library folder…".
    // Actions::library has 10 rows when `networking` is enabled (SwitchFolder is row 8)
    // and 8 rows without it (SwitchFolder is row 6).
    let library_rows = if cfg!(feature = "networking") { 10 } else { 8 };
    let switch_row = if cfg!(feature = "networking") { 8 } else { 6 };
    let unit =
        (frame.width().min(frame.height()) / 20).min(frame.height() / (library_rows * 2 + 5));
    let first = (frame.height() - (2 * library_rows + 4) * unit) / 2 + 3 * unit;
    let switch_y = (first + switch_row * 2 * unit + unit) as u16;
    assert_eq!(app.touch(Tap(240, 780), &frame), Change::Opened);
    assert_eq!(app.touch(Tap(240, switch_y), &frame), Change::Redraw);
    assert!(app.catalog.message.as_ref().unwrap().contains("cancelled"));
    assert!(state::load_library_dir(&temp.0.join("settings")).is_none());

    // Unavailable picker hints drag & drop.
    assert_eq!(app.touch(Tap(240, 780), &frame), Change::Opened);
    assert_eq!(app.touch(Tap(240, switch_y), &frame), Change::Redraw);
    assert!(app.catalog.message.as_ref().unwrap().contains("Drop"));

    // Valid folder switches catalog and saves library-v1.
    assert_eq!(app.touch(Tap(240, 780), &frame), Change::Opened);
    assert_eq!(app.touch(Tap(240, switch_y), &frame), Change::Redraw);
    assert_eq!(
        state::load_library_dir(&temp.0.join("settings")),
        Some(other.clone())
    );
    while app.advance() {}
    assert_eq!(app.catalog.selected().unwrap().title, "The Tide Clock");

    // Dropping a book opens it directly without overwriting library-v1.
    let dropped_txt = temp.books().join("first.txt");
    assert_eq!(app.open_path(dropped_txt, &frame), Change::Redraw);
    assert!(app.reader.is_some());
    assert_eq!(
        state::load_library_dir(&temp.0.join("settings")),
        Some(other)
    );

    // Dropping the original folder closes the reader and switches back.
    assert_eq!(app.open_path(temp.books(), &frame), Change::Redraw);
    assert!(app.reader.is_none());
    assert_eq!(
        state::load_library_dir(&temp.0.join("settings")),
        Some(temp.books())
    );
    while app.advance() {}
    assert_eq!(app.catalog.selected().unwrap().title, "first.txt");
}

#[cfg(unix)]
mod profile_restore;

#[test]
fn large_shelf_search_yields_restarts_and_keeps_user_focus() {
    let temp = LibraryDir::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    for index in 0..5000 {
        fs::write(temp.books().join(format!("story-{index:04}.txt")), b"").unwrap();
    }
    let mut app = temp.browser();
    assert!(app.advance_with_frame(&frame));
    assert!((1..=128).contains(&app.catalog.len()));
    while app.advance_with_frame(&frame) {}
    assert_eq!(app.catalog.len(), 5000);
    app.shortcut(Shortcut::Search, &frame);
    app.paste_text("story", &frame);
    assert!(app.pending_work());
    assert!((1..=512).contains(&app.catalog.len()));
    app.paste_text("-4999", &frame);
    assert_eq!(app.catalog.len(), 0);
    // Reuse the result vector. No duplicate metadata index, decoder or
    // source file is needed while typing, even if files move.
    let last = temp.books().join("story-4999.txt");
    fs::rename(&last, temp.0.join("moved.txt")).unwrap();
    let heap = allocation_counter::measure(|| while app.advance_with_frame(&frame) {});
    assert!(heap.bytes_max < 16 * 1024, "{heap:?}");
    assert_eq!(app.catalog.len(), 1);
    assert_eq!(app.catalog.selected().unwrap().locations[0], last);
    app.search_key(&Key::Named(NamedKey::Clear), &frame);
    assert_eq!(app.catalog.len(), 5000);
    app.paste_text("story", &frame);
    assert!(app.catalog.searching());
    app.command(Select, &frame);
    app.command(Down, &frame);
    while app.advance_with_frame(&frame) {}
    assert_eq!(app.catalog.navigation().selected(), Some(1));
    app.shortcut(Shortcut::Search, &frame);
    app.paste_text("-4", &frame);
    assert!(app.catalog.searching());
    app.command(Back, &frame);
    assert!(!app.catalog.searching());
    assert_eq!(app.catalog.len(), 5000);
    assert_eq!(app.catalog.navigation().selected(), Some(1));
}

#[test]
fn one_row_with_many_copies_yields_and_matches_the_final_filename() {
    let temp = LibraryDir::new();
    let path = temp.books().join("0000.epub");
    fs::write(&path, EPUB).unwrap();
    for i in 1..=520 {
        fs::hard_link(&path, temp.books().join(format!("{i:04}.epub"))).unwrap();
    }
    let mut shelf = temp.browser();
    while shelf.advance() {}
    shelf.catalog.search.focus();
    shelf
        .catalog
        .search
        .edit(&Key::Character("0520.epub".into()));
    shelf.catalog.refilter();
    assert!(shelf.catalog.searching());
    assert_eq!(shelf.catalog.len(), 0);
    while shelf.advance() {}
    assert_eq!(shelf.catalog.len(), 1);
    assert_eq!(shelf.catalog.selected().unwrap().locations.len(), 521);
}
