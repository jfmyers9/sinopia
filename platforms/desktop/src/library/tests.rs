use super::*;
use crate::{progress::statistics::Statistics, typography::Typography};
use catalog::{Order, PAGE};
use sinopia_core::{EpubLimits, PixelFormat, controls::Command::*};
use sinopia_storage::FileProgressStore;
use std::{
    env, fs,
    sync::atomic::{AtomicUsize, Ordering},
};

struct LibraryDir(PathBuf, Typography);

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
        let types = Typography::load(
            &Frame::new(480, 800, 384000).unwrap(),
            24,
            Default::default(),
            Some(path.join("settings")),
        )
        .unwrap();
        Self(path, types)
    }

    fn books(&self) -> PathBuf {
        self.0.join("books")
    }

    fn browser<'a>(&'a self) -> Browser<'a, impl FnMut(&Path, &Frame) -> Result<Opened<'a>>> {
        let progress = self.0.join("progress");
        Browser {
            catalog: Catalog::new(self.books(), Some(self.0.join("state"))),
            reader: None,
            open: move |path: &Path, frame: &Frame| {
                reader::Options {
                    typography: &self.1,
                    limits: EpubLimits::default(),
                }
                .open(
                    path,
                    frame,
                    Some(FileProgressStore::new(&progress)),
                    || None,
                    Statistics::new(Some(self.0.join("statistics"))),
                )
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
        assert!(!app.catalog.filtered);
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
        assert_eq!(press(&mut app, "V", &frame), Change::None);
        assert_eq!(page, draw(&app, &mut frame));
        app.command(Back, &frame);
        assert!(app.catalog.filtered);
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
