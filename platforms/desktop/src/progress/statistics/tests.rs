use super::*;
use crate::{DEFAULT_FONT, progress::ReadingView, window::WindowView};
use sinopia_core::{
    Frame, PixelFormat, ProgressStore, TextReader, TextStyle,
    controls::{Change, Command, ReaderScreen},
};
use sinopia_statistics::Totals;
use sinopia_storage::MemoryProgressStore;
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant, SystemTime},
};

const TEXT: &str = include_str!("../../../tests/fixtures/the-tide-clock.txt");

struct Fixture {
    root: PathBuf,
    seconds: Rc<Cell<u64>>,
    date: Rc<Cell<Option<OffsetDateTime>>>,
}

type Reader = ReadingView<'static, MemoryProgressStore, Statistics>;

impl Fixture {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = env::temp_dir().join(format!(
            "sinopia-desktop-stats-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        Self {
            root,
            seconds: Rc::new(Cell::new(0)),
            date: Rc::new(Cell::new(Some(OffsetDateTime::UNIX_EPOCH))),
        }
    }

    fn open(&self, text: &'static str, frame: &Frame) -> Reader {
        let date = self.date.clone();
        let seconds = self.seconds.clone();
        let sink = Statistics {
            directory: Some(self.root.clone()),
            calendar: Box::new(move || date.get().map(|d| d + Duration::from_secs(seconds.get()))),
            opened: None,
        };
        let reader = TextReader::new(text, DEFAULT_FONT, frame, TextStyle::new(24)).unwrap();
        let mut view = ReadingView::new(
            ReaderScreen::new(reader, DEFAULT_FONT, 24),
            Some(MemoryProgressStore::default()),
            false,
            None,
            sink,
        )
        .unwrap();
        let start = Instant::now();
        let seconds = self.seconds.clone();
        view.now = Box::new(move || start + Duration::from_secs(seconds.get()));
        view.lifecycle(Cause::Open);
        view
    }

    fn totals(&self, id: BookId) -> Totals {
        let (history, skipped) = FileStore::new(&self.root).load(id).unwrap();
        assert_eq!(skipped, 0);
        history.totals(Some(0))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn reader_commands_checkpoint_one_session_across_menu_reflow_occlusion_and_sleep() {
    let f = Fixture::new();
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
    let mut view = f.open(TEXT, &frame);
    let book = view.screen.reader().book_id();
    assert_eq!(view.command(Command::Left, &frame), Change::None);
    f.seconds.set(10);
    assert_eq!(view.command(Command::Right, &frame), Change::Turned);
    let anchor = view.screen.anchor();
    assert_eq!(f.totals(book).turns, 1);
    f.seconds.set(15);
    view.command(Command::Menu, &frame);
    view.draw(&mut frame);
    f.seconds.set(80);
    view.lifecycle(Cause::Hidden);
    view.command(Command::Right, &frame);
    assert_eq!(view.command(Command::Select, &frame), Change::Reflow);
    assert_eq!(view.screen.anchor(), anchor);
    f.seconds.set(100);
    view.lifecycle(Cause::Shown);
    f.seconds.set(104);
    view.lifecycle(Cause::Suspend);
    assert_eq!(f.totals(book).active_ms, 19_000);
    f.seconds.set(3704);
    view.lifecycle(Cause::Resume);
    view.draw(&mut frame);
    f.seconds.set(3710);
    view.lifecycle(Cause::Close);
    view.lifecycle(Cause::Close);
    let expected = Totals {
        sessions: 1,
        turns: 1,
        active_ms: 25_000,
        today_ms: Some(25_000),
        undated_ms: 0,
    };
    assert_eq!(f.totals(book), expected);
    assert_eq!(
        view.store.as_ref().unwrap().load(book).unwrap(),
        Some(anchor)
    );

    // Return to the library, switch books, then restart with a new clock origin.
    let mut other = f.open("A different book", &frame);
    f.seconds.set(3712);
    other.lifecycle(Cause::Close);
    assert_eq!(f.totals(other.screen.reader().book_id()).active_ms, 2000);
    f.seconds.set(0);
    let mut reopened = f.open(TEXT, &frame);
    assert_eq!(f.totals(book), expected);
    f.seconds.set(600);
    reopened.lifecycle(Cause::Close);
    assert_eq!(
        f.totals(book),
        Totals {
            sessions: 2,
            active_ms: 25_000 + IDLE_MS,
            today_ms: Some(25_000 + IDLE_MS),
            ..expected
        }
    );
}

#[test]
fn replay_and_stale_checkpoint_after_restart_cannot_add_a_session() {
    let f = Fixture::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    let mut view = f.open(TEXT, &frame);
    let book = view.screen.reader().book_id();
    let mut position = view.screen.anchor();
    position.byte_offset += 1;
    let trace = [
        (0, Cause::Open),
        (3, Cause::Jump),
        (5, Cause::Suspend),
        (10, Cause::Resume),
        (12, Cause::Close),
    ];
    let mut stale = None;
    for _ in 0..2 {
        for (t, cause) in trace {
            view.events.receive(ReadingEvent {
                book,
                position,
                elapsed: Duration::from_secs(t),
                cause,
            });
            if cause == Cause::Suspend && stale.is_none() {
                stale = Some(
                    view.events
                        .opened
                        .as_ref()
                        .unwrap()
                        .session
                        .record()
                        .clone(),
                );
            }
        }
    }
    drop(view);
    let store = FileStore::new(&f.root);
    assert!(!store.save(&stale.unwrap()).unwrap());
    assert_eq!(
        f.totals(book),
        Totals {
            sessions: 1,
            turns: 0,
            active_ms: 7000,
            today_ms: Some(7000),
            undated_ms: 0
        }
    );
}

#[test]
fn missing_clock_and_midnight_are_independent_of_elapsed_reading_time() {
    let f = Fixture::new();
    f.date.set(None);
    let frame = Frame::new(480, 800, 384000).unwrap();
    let mut view = f.open(TEXT, &frame);
    f.seconds.set(5);
    f.date
        .set(Some(OffsetDateTime::UNIX_EPOCH - Duration::from_secs(10)));
    view.command(Command::Right, &frame);
    f.seconds.set(17);
    view.lifecycle(Cause::Close);
    assert_eq!(
        f.totals(view.screen.reader().book_id()),
        Totals {
            sessions: 1,
            turns: 1,
            active_ms: 17_000,
            today_ms: Some(7000),
            undated_ms: 5000,
        }
    );
}

#[test]
fn failed_checkpoint_and_busy_writer_leave_page_turns_and_progress_usable() {
    let f = Fixture::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    let mut view = f.open(TEXT, &frame);
    let book = view.screen.reader().book_id();
    let mut concurrent = f.open(TEXT, &frame);
    assert!(concurrent.events.opened.as_ref().unwrap().writer.is_none());
    assert_eq!(concurrent.command(Command::Right, &frame), Change::Turned);
    concurrent.lifecycle(Cause::Close);
    let blocked = f.root.join(book.to_string()).join("1.session");
    fs::create_dir(&blocked).unwrap();
    f.seconds.set(10);
    assert_eq!(view.command(Command::Right, &frame), Change::Turned);
    assert!(view.events.opened.as_ref().unwrap().failed);
    assert_eq!(
        view.store.as_ref().unwrap().load(book).unwrap(),
        Some(view.screen.anchor())
    );
    fs::remove_dir(blocked).unwrap();
    f.seconds.set(20);
    assert_eq!(view.command(Command::Left, &frame), Change::Turned);
    view.lifecycle(Cause::Close);
    assert_eq!(
        f.totals(book),
        Totals {
            sessions: 1,
            turns: 2,
            active_ms: 20_000,
            today_ms: Some(20_000),
            undated_ms: 0
        }
    );
}
