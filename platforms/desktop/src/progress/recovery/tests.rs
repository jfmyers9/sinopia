use super::*;
use sinopia_core::{TextReader, TextStyle, controls::Command::*};
use std::fs;

#[derive(Default)]
struct Events(Vec<Cause>);
impl EventSink for Events {
    fn receive(&mut self, event: ReadingEvent) {
        self.0.push(event.cause);
    }
}

type Reader = ReadingView<'static, LocalProgress, Events>;

struct Fixture {
    root: tempfile::TempDir,
    frame: Frame,
}
impl Fixture {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
            frame: Frame::new(480, 800, 384000).unwrap(),
        }
    }
    fn path(&self) -> PathBuf {
        self.root.path().join("progress")
    }
    fn notes(&self) -> PathBuf {
        self.root.path().join("pending")
    }
    fn open(&self) -> Reader {
        self.open_at(false)
    }
    fn open_at(&self, explicit: bool) -> Reader {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/the-tide-clock.epub"
        );
        let book = Publication::open(FileReader::from(fs::File::open(path).unwrap())).unwrap();
        let mut store = LocalProgress::from_dirs(self.path(), None);
        store.journal = Some(self.notes());
        let saved = resume_epub(&book, &mut store);
        let chapter = saved.and_then(|at| at.chapter).unwrap_or_default() as usize;
        let reader = TextReader::from_publication(
            book.into(),
            chapter,
            DEFAULT_FONT,
            &self.frame,
            TextStyle::new(25),
        )
        .unwrap();
        let mut view = ReadingView::new(
            ReaderScreen::new(reader, DEFAULT_FONT, 25),
            Some(store),
            explicit,
            saved,
            Events::default(),
        )
        .unwrap();
        view.lifecycle(Cause::Open);
        view
    }
    fn interrupt(&self) -> Reader {
        let mut view = self.open();
        assert_eq!(view.command(Right, &self.frame), Change::Turned);
        assert_eq!(
            view.screen.anchor(),
            ReadingPosition {
                chapter: Some(1),
                byte_offset: 0
            }
        );
        fs::rename(self.path(), self.root.path().join("offline")).unwrap();
        fs::write(self.path(), b"unavailable").unwrap();
        assert_eq!(view.command(Right, &self.frame), Change::Turned);
        assert_eq!(
            view.screen.anchor(),
            ReadingPosition {
                chapter: Some(1),
                byte_offset: 774
            }
        );
        assert_eq!(view.reader_tools().notice, Some(FAILED));
        assert_eq!(crate::window::title("desktop", &self.frame, &view), FAILED);
        #[cfg(feature = "networking")]
        assert!(view.sync_anchor().is_none());
        view
    }
    fn reconnect(&self) {
        fs::remove_file(self.path()).unwrap();
        fs::rename(self.root.path().join("offline"), self.path()).unwrap();
    }
}

#[test]
fn closing_retries_without_a_second_turn_or_jump() {
    let f = Fixture::new();
    let mut view = f.interrupt();
    let target = view.screen.anchor();
    f.reconnect();
    view.lifecycle(Cause::Close);
    assert_eq!(
        view.events.0,
        [Cause::Open, Cause::Turn, Cause::Turn, Cause::Close]
    );
    assert!(!view.reader_tools().unsaved);
    assert_eq!(f.open().screen.anchor(), target);
    assert!(journal::read(&f.notes(), view.screen.reader().book_id()).is_none());
}

#[test]
fn automatic_retries_stop_and_manual_retry_saves_the_latest_turn() {
    let f = Fixture::new();
    let mut view = f.interrupt();
    for _ in 0..2 {
        let deadline = view.recovery.retry_at.unwrap();
        view.now = Box::new(move || deadline);
        assert!(view.advance());
    }
    assert!(!view.pending_work());
    assert_eq!(view.command(Right, &f.frame), Change::Turned);
    let target = view.screen.anchor();
    f.reconnect();
    assert_eq!(view.shortcut(Shortcut::Rescan, &f.frame), Change::Redraw);
    assert_eq!(view.reader_tools().notice, Some("Position saved"));
    assert_eq!(f.open().screen.anchor(), target);
    assert_eq!(
        view.events.0,
        [Cause::Open, Cause::Turn, Cause::Turn, Cause::Turn]
    );
}

#[test]
fn crash_replays_a_matching_note_once_and_ignores_a_stale_one() {
    for competing in [false, true] {
        let f = Fixture::new();
        let view = f.interrupt();
        let id = view.screen.reader().book_id();
        let mut target = view.screen.anchor();
        drop(view);
        f.reconnect();
        if competing {
            target.byte_offset = 1;
            FileProgressStore::new(f.path()).save(id, target).unwrap();
        }
        assert_eq!(f.open().screen.anchor(), target);
        assert_eq!(
            FileProgressStore::new(f.path()).load_checked(id).unwrap(),
            Some(target)
        );
        assert!(journal::read(&f.notes(), id).is_none());
    }
}

#[test]
fn later_save_blocks_retry_and_leaving_requires_a_choice() {
    let f = Fixture::new();
    let mut view = f.interrupt();
    let id = view.screen.reader().book_id();
    f.reconnect();
    let other = ReadingPosition {
        chapter: Some(1),
        byte_offset: 1,
    };
    FileProgressStore::new(f.path()).save(id, other).unwrap();
    assert_eq!(view.command(Back, &f.frame), Change::Opened);
    assert!(view.menu_open());
    assert!(!view.session.visible());
    assert_eq!(view.command(Select, &f.frame), Change::Redraw);
    assert_eq!(view.command(Back, &f.frame), Change::Closed);
    assert!(view.session.visible());
    assert_eq!(view.reader_tools().notice, Some(CHANGED));
    assert!(!view.prepare_leave(Departure::Quit));
    view.command(Down, &f.frame);
    view.command(Down, &f.frame);
    assert_eq!(view.command(Select, &f.frame), Change::Closed);
    assert!(matches!(view.take_departure(), Some(Departure::Quit)));
    assert!(view.prepare_leave(Departure::Quit));
    view.lifecycle(Cause::Close);
    assert_eq!(f.open().screen.anchor(), other);
    assert_eq!(
        view.events.0.iter().filter(|e| **e == Cause::Turn).count(),
        2
    );
    assert!(journal::read(&f.notes(), id).is_none());
}

#[test]
fn retry_before_switching_books_preserves_the_requested_path() {
    let f = Fixture::new();
    let mut view = f.interrupt();
    let path = PathBuf::from("another.epub");
    assert!(!view.prepare_leave(Departure::Open(path.clone())));
    assert!(!view.prepare_leave(Departure::Quit));
    f.reconnect();
    assert_eq!(view.command(Select, &f.frame), Change::Closed);
    assert!(matches!(view.take_departure(),Some(Departure::Open(p)) if p==path));
    assert!(view.take_departure().is_none());
    assert_eq!(f.open().screen.anchor(), view.screen.anchor());
}

#[test]
fn a_damaged_record_is_visible_and_never_silently_replaced() {
    let f = Fixture::new();
    let id = f.open().screen.reader().book_id();
    fs::create_dir_all(f.path()).unwrap();
    let file = f.path().join(format!("{id}.position"));
    fs::write(&file, b"partial").unwrap();
    let mut view = f.open();
    assert_eq!(view.reader_tools().notice, Some(UNREADABLE));
    assert_eq!(view.command(Right, &f.frame), Change::Turned);
    assert_eq!(view.reader_tools().notice, Some(INVALID));
    view.lifecycle(Cause::Close);
    assert_eq!(fs::read(file).unwrap(), b"partial");
}

#[test]
fn deliberate_restart_at_previous_anchor_retires_a_pending_turn() {
    let f = Fixture::new();
    let view = f.interrupt();
    let id = view.screen.reader().book_id();
    drop(view);
    f.reconnect();
    let restarted = f.open_at(true);
    assert_eq!(restarted.screen.anchor().byte_offset, 0);
    assert_eq!(f.open().screen.anchor(), restarted.screen.anchor());
    assert!(journal::read(&f.notes(), id).is_none());
}

#[test]
fn a_failed_finder_replacement_keeps_the_original_reader_recoverable() {
    let f = Fixture::new();
    let view = f.interrupt();
    let target = view.screen.anchor();
    let mut app =
        crate::launcher::Launcher::single_book(Box::new(view), None, None, None, |_, _, _, _| {
            Err("bad file".into())
        });
    assert_eq!(
        app.open_path("missing.epub".into(), &f.frame),
        Change::Opened
    );
    assert!(app.menu_open());
    app.command(Down, &f.frame);
    app.command(Down, &f.frame);
    app.command(Select, &f.frame);
    let Some(Departure::Open(path)) = app.take_departure() else {
        panic!("pending open missing")
    };
    assert_eq!(app.open_path(path, &f.frame), Change::None);
    app.cancel_leave();
    assert!(app.reader_tools().unsaved);
    f.reconnect();
    assert_eq!(app.shortcut(Shortcut::Rescan, &f.frame), Change::Redraw);
    assert_eq!(f.open().screen.anchor(), target);
}

#[test]
fn invalid_chapter_cannot_be_overwritten_from_a_fallback_page() {
    let f = Fixture::new();
    let id = f.open().screen.reader().book_id();
    let bad = ReadingPosition {
        chapter: Some(9999),
        byte_offset: 0,
    };
    let mut store = FileProgressStore::new(f.path());
    store.save(id, bad).unwrap();
    let mut view = f.open();
    assert_eq!(view.reader_tools().notice, Some(UNREADABLE));
    view.command(Right, &f.frame);
    assert!(view.reader_tools().unsaved);
    assert_eq!(store.load_checked(id).unwrap(), Some(bad));
}

#[cfg(target_os = "macos")]
#[test]
fn accessibility_retry_after_reconnection_preserves_anchor() {
    let f = Fixture::new();
    let mut view = f.interrupt();
    let anchor = view.screen.anchor();
    assert!(!view.prepare_leave(Departure::Quit));
    let page = view.accessible_page(&f.frame);
    assert_eq!(page.context, "recovery");
    assert_eq!(page.items[page.selected], "Retry save");
    assert_eq!(
        page.action(&mut view, &f.frame, "ax-open", &page.selected.to_string()),
        Change::Redraw
    );
    let failed = view.accessible_page(&f.frame);
    assert!(failed.heading.contains("failed"));
    let leave = page
        .items
        .iter()
        .position(|s| s == "Leave without saving")
        .unwrap()
        .to_string();
    assert_eq!(
        page.action(&mut view, &f.frame, "ax-open", &leave),
        Change::None
    );
    f.reconnect();
    assert_eq!(
        failed.action(&mut view, &f.frame, "ax-open", &failed.selected.to_string()),
        Change::Closed
    );
    assert!(matches!(view.take_departure(), Some(Departure::Quit)));
    assert_eq!(f.open().screen.anchor(), anchor);
}
