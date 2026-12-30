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
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant, SystemTime},
};

mod aa;
mod import;

const TEXT: &str = include_str!("../../../tests/fixtures/the-tide-clock.txt");

struct Fixture {
    root: PathBuf,
    seconds: Rc<Cell<u64>>,
    date: Rc<Cell<Option<OffsetDateTime>>>,
}

type Reader = ReadingView<'static, MemoryProgressStore, Statistics>;

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = env::temp_dir().join(format!(
            "sinopia-desktop-stats-{}-{stamp}-{seq}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        Self {
            root,
            seconds: Rc::new(Cell::new(0)),
            date: Rc::new(Cell::new(Some(OffsetDateTime::UNIX_EPOCH))),
        }
    }

    fn sink(&self) -> Statistics {
        let date = self.date.clone();
        let seconds = self.seconds.clone();
        Statistics {
            directory: Some(self.root.clone()),
            calendar: Box::new(move || date.get().map(|d| d + Duration::from_secs(seconds.get()))),
            opened: None,
        }
    }

    fn clock(&self) -> Box<dyn Fn() -> Instant> {
        let start = Instant::now();
        let seconds = self.seconds.clone();
        Box::new(move || start + Duration::from_secs(seconds.get()))
    }

    fn open(&self, text: &'static str, frame: &Frame) -> Reader {
        let reader = TextReader::new(text, DEFAULT_FONT, frame, TextStyle::new(24)).unwrap();
        let mut view = ReadingView::new(
            ReaderScreen::new(reader, DEFAULT_FONT, 24),
            Some(MemoryProgressStore::default()),
            false,
            None,
            self.sink(),
        )
        .unwrap();
        view.now = self.clock();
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
fn menu_only_opening_leaves_no_session_and_releases_the_writer() {
    let f = Fixture::new();
    let frame = sinopia_reader::Limits::embedded().frame(480, 800).unwrap();
    let mut view = f.open(TEXT, &frame);
    let book = view.screen.reader().book_id();
    assert_eq!(view.command(Command::Menu, &frame), Change::Opened);
    f.seconds.set(600);
    view.lifecycle(Cause::Hidden);
    assert_eq!(view.command(Command::Back, &frame), Change::Closed);
    f.seconds.set(900);
    view.lifecycle(Cause::Close);
    assert_eq!(f.totals(book).sessions, 0);
    assert_eq!(
        view.events
            .opened
            .as_ref()
            .unwrap()
            .history
            .records()
            .count(),
        0
    );

    // Close must release the lock even while the old view still exists.
    // A real turn within the first clock tick does count.
    let mut next = f.open(TEXT, &frame);
    assert_eq!(next.command(Command::Right, &frame), Change::Turned);
    next.lifecycle(Cause::Close);
    let (history, skipped) = FileStore::new(&f.root).load(book).unwrap();
    assert_eq!(skipped, 0);
    let record = history.records().next().unwrap();
    assert_eq!((record.id(), record.turns(), record.active_ms()), (1, 1, 0));
    assert!(record.closed());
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
    concurrent.toggle_statistics();
    assert!(
        concurrent
            .statistics_title()
            .unwrap()
            .contains("Not saved to disk")
    );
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

#[test]
fn summary_is_modal_pauses_reading_and_restores_both_mono1_orientations() {
    for (width, height) in [(480, 800), (800, 480)] {
        let f = Fixture::new();
        let mut frame = Frame::with_format(width, height, PixelFormat::Mono1, 48000).unwrap();
        let mut view = f.open(TEXT, &frame);
        let book = view.screen.reader().book_id();
        view.draw(&mut frame);
        let page = frame.pixels().to_vec();
        let anchor = view.screen.anchor();
        f.seconds.set(12);
        assert_eq!(view.toggle_statistics(), Change::Opened);
        let title = view.summary.as_ref().unwrap().title();
        for value in [
            "Sessions   1",
            "Page turns   0",
            "Active time   12s",
            "Today   12s",
            "Undated   0s",
        ] {
            assert!(title.contains(value), "{title}");
        }
        assert!(!title.contains("Not saved"));
        view.draw(&mut frame);
        assert_ne!(frame.pixels(), page);
        assert_eq!(frame.pixels().len(), 48000);
        for command in [
            Command::Right,
            Command::Turn(sinopia_core::Input::Previous),
            Command::Menu,
        ] {
            assert_eq!(view.command(command, &frame), Change::None);
        }
        view.lifecycle(Cause::Hidden);
        view.lifecycle(Cause::Shown);
        f.seconds.set(72);
        assert_eq!(view.command(Command::Select, &frame), Change::Closed);
        view.draw(&mut frame);
        assert_eq!(frame.pixels(), page);
        assert_eq!(view.screen.anchor(), anchor);
        assert_eq!(view.store.as_ref().unwrap().load(book).unwrap(), None);
        f.seconds.set(77);
        view.command(Command::Menu, &frame);
        assert_eq!(view.toggle_statistics(), Change::None);
        view.command(Command::Back, &frame);
        assert_eq!(view.toggle_statistics(), Change::Opened);
        view.lifecycle(Cause::Hidden);
        assert_eq!(view.command(Command::Back, &frame), Change::Closed);
        f.seconds.set(99);
        view.lifecycle(Cause::Close);
        assert_eq!(f.totals(book).active_ms, 17_000);
        assert_eq!(f.totals(book).turns, 0);
    }
}

#[test]
fn dashboard_mouse_and_keyboard_share_session_state_at_both_scales() {
    use crate::window::{handle_key, window_click};
    use winit::keyboard::{Key, NamedKey};
    for scale in [1u16, 2] {
        let f = Fixture::new();
        let initial = Frame::new(640, 860, 640 * 860).unwrap();
        let mut view = f.open(TEXT, &initial);
        let frame = Frame::new(
            760 * scale,
            664 * scale,
            760 * 664 * usize::from(scale).pow(2),
        )
        .unwrap();
        let window = (usize::from(1040 * scale), usize::from(700 * scale));
        assert!(view.resize(&frame, 100 * scale));
        let anchor = view.screen.anchor();
        assert_eq!(
            handle_key(&mut view, &Key::Character("s".into()), &frame),
            Change::Opened
        );
        let book = view.statistics_title().unwrap();
        assert_eq!(
            window_click(&mut view, &frame, window, 935 * scale, 142 * scale),
            Change::Redraw
        );
        assert_ne!(view.statistics_title().unwrap(), book);
        assert_eq!(
            handle_key(&mut view, &Key::Named(NamedKey::ArrowUp), &frame),
            Change::Redraw
        );
        assert_eq!(view.statistics_title().unwrap(), book);
        assert_eq!(
            window_click(&mut view, &frame, window, 960 * scale, 40 * scale),
            Change::Closed
        );
        assert_eq!(view.screen.anchor(), anchor);
        assert_eq!(
            window_click(&mut view, &frame, window, 960 * scale, 40 * scale),
            Change::None
        );
        assert_eq!(view.screen.anchor(), anchor);
        view.lifecycle(Cause::Close);
    }
}

#[test]
fn desktop_statistics_key_opens_and_dismisses_only_the_active_book_summary() {
    use crate::window::handle_key;
    use winit::keyboard::{Key, NamedKey};
    let f = Fixture::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    let mut view = f.open(TEXT, &frame);
    let key = Key::Character("s".into());
    assert_eq!(handle_key(&mut view, &key, &frame), Change::Opened);
    assert!(
        view.statistics_title()
            .unwrap()
            .contains("Reading statistics")
    );
    assert_eq!(
        handle_key(&mut view, &Key::Character("S".into()), &frame),
        Change::Closed
    );
    assert!(view.statistics_title().is_none());
    handle_key(&mut view, &key, &frame);
    assert_eq!(
        handle_key(&mut view, &Key::Named(NamedKey::Escape), &frame),
        Change::Closed
    );
    assert_eq!(
        handle_key(&mut sinopia_core::Card::default(), &key, &frame),
        Change::None
    );
    view.lifecycle(Cause::Close);
}

#[test]
fn epub_restart_after_interrupted_suspend_keeps_only_the_last_checkpoint() {
    use sinopia_core::Publication;
    use sinopia_storage::FileReader;
    let f = Fixture::new();
    let frame = Frame::with_format(800, 480, PixelFormat::Mono1, 48000).unwrap();
    let open = || {
        let source = File::open("tests/fixtures/the-tide-clock.epub").unwrap();
        let publication = Publication::open(FileReader::from(source)).unwrap();
        let reader = TextReader::from_publication(
            publication.into(),
            0,
            DEFAULT_FONT,
            &frame,
            TextStyle::new(24),
        )
        .unwrap();
        let mut sink = Statistics::local();
        sink.directory = Some(f.root.clone());
        sink.calendar = Box::new(|| None);
        let mut view = ReadingView::new(
            ReaderScreen::new(reader, DEFAULT_FONT, 24),
            Some(MemoryProgressStore::default()),
            false,
            None,
            sink,
        )
        .unwrap();
        let origin = Instant::now();
        let seconds = f.seconds.clone();
        view.now = Box::new(move || origin + Duration::from_secs(seconds.get()));
        view.lifecycle(Cause::Open);
        view
    };
    let mut first = open();
    let book = first.screen.reader().book_id();
    f.seconds.set(12);
    assert_eq!(first.command(Command::Right, &frame), Change::Turned);
    f.seconds.set(20);
    first.lifecycle(Cause::Suspend);
    drop(first); // no Close or Resume
    f.seconds.set(0);
    let mut second = open();
    assert_eq!(f.totals(book).sessions, 1);
    f.seconds.set(4);
    second.toggle_statistics();
    let title = second.statistics_title().unwrap();
    for value in [
        "Sessions   2",
        "Page turns   1",
        "Today   Unavailable",
        "Undated   24s",
    ] {
        assert!(title.contains(value), "{title}");
    }
    f.seconds.set(600);
    second.lifecycle(Cause::Close);
    assert_eq!(
        f.totals(book),
        Totals {
            sessions: 2,
            turns: 1,
            active_ms: 24000,
            today_ms: Some(0),
            undated_ms: 24000
        }
    );
}

#[test]
fn dictionary_lookup_hides_reading_and_consumes_page_keys() {
    use crate::window::Shortcut;
    let f = Fixture::new();
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
    let mut view = f.open("Sea salt", &frame);
    let path = f.root.join("words.ifo");
    fs::write(&path,"StarDict's dict ifo file\nversion=3.0.0\nbookname=Test\nwordcount=1\nidxfilesize=12\nsametypesequence=m\n").unwrap();
    fs::write(path.with_extension("idx"), b"sea\0\0\0\0\0\0\0\0\x05").unwrap();
    fs::write(path.with_extension("dict"), "Ocean").unwrap();
    view.dictionary = Some(crate::progress::open_dictionary(&path).unwrap());
    let book = view.screen.reader().book_id();
    let anchor = view.screen.anchor();
    view.draw(&mut frame);
    let pixels = frame.pixels().to_owned();
    f.seconds.set(5);
    assert_eq!(view.shortcut(Shortcut::Dictionary, &frame), Change::Opened);
    assert_eq!(view.command(Command::Select, &frame), Change::Redraw);
    view.draw(&mut frame);
    assert_ne!(frame.pixels(), pixels);
    assert_eq!(view.shortcut(Shortcut::Statistics, &frame), Change::None);
    let summary = frame.pixels().to_owned();
    assert_eq!(view.command(Command::Right, &frame), Change::Redraw);
    view.draw(&mut frame);
    assert_ne!(frame.pixels(), summary);
    assert_eq!(view.command(Command::Right, &frame), Change::None);
    assert_eq!(view.screen.anchor(), anchor);
    view.lifecycle(Cause::Hidden);
    f.seconds.set(45);
    assert_eq!(view.command(Command::Back, &frame), Change::Closed);
    f.seconds.set(55);
    view.lifecycle(Cause::Shown);
    view.draw(&mut frame);
    assert_eq!(frame.pixels(), pixels);
    assert_eq!(view.screen.anchor(), anchor);
    f.seconds.set(57);
    view.lifecycle(Cause::Close);
    assert_eq!(f.totals(book).active_ms, 7000);
    assert_eq!(f.totals(book).turns, 0);
    assert_eq!(view.store.unwrap().load(book).unwrap(), None);
}

#[test]
fn seven_day_summary_survives_restart_and_splits_local_new_year() {
    let f = Fixture::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    // The calendar starts unset. Local midnight occurs at t=10, well before UTC midnight.
    let midnight =
        OffsetDateTime::UNIX_EPOCH.replace_offset(time::UtcOffset::from_hms(5, 30, 0).unwrap());
    f.date.set(None);
    let mut view = f.open(TEXT, &frame);
    f.seconds.set(3);
    f.date.set(Some(midnight - Duration::from_secs(10)));
    view.command(Command::Right, &frame);
    f.seconds.set(15);
    view.lifecycle(Cause::Suspend);
    drop(view);

    f.date.set(Some(midnight + Duration::from_secs(3600)));
    f.seconds.set(0);
    let mut reopened = f.open(TEXT, &frame);
    f.seconds.set(4);
    for _ in 0..2 {
        assert_eq!(reopened.toggle_statistics(), Change::Opened);
        let title = reopened.statistics_title().unwrap();
        for value in [
            "Sessions   2",
            "Active time   19s",
            "Undated   3s",
            "Last 7 days   16s",
            "Today   9s",
            "1970-01-01   9s",
            "1969-12-31   7s",
            "1969-12-26   0s",
        ] {
            assert!(title.contains(value), "{title}");
        }
        assert!(!title.contains("1969-12-25"));
        f.seconds.set(f.seconds.get() + 60);
        assert_eq!(reopened.command(Command::Back, &frame), Change::Closed);
    }
    f.date.set(None);
    reopened.toggle_statistics();
    let title = reopened.statistics_title().unwrap();
    assert!(title.contains("Today   Unavailable"));
    assert!(title.contains("Active time   19s"));
    assert!(!title.contains("Last 7 days"));
    reopened.lifecycle(Cause::Close);
}

#[test]
fn days_left_idle_only_credit_the_first_five_minutes_across_midnight() {
    let f = Fixture::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    f.date
        .set(Some(OffsetDateTime::UNIX_EPOCH - Duration::from_secs(60)));
    let mut view = f.open(TEXT, &frame);
    f.seconds.set(2 * 86400);
    view.toggle_statistics();
    let title = view.statistics_title().unwrap();
    for value in [
        "1969-12-31   1m 00s",
        "1970-01-01   4m 00s",
        "1970-01-02   0s",
        "Last 7 days   5m 00s",
    ] {
        assert!(title.contains(value), "{title}");
    }
}

#[test]
fn history_fold_allocates_nothing_for_ten_thousand_sessions() {
    use sinopia_statistics::Accumulator;

    let frame = Frame::new(480, 800, 384000).unwrap();
    let reader = TextReader::new(TEXT, DEFAULT_FONT, &frame, TextStyle::new(24)).unwrap();
    let book = reader.book_id();
    let mut history = History::new(book);
    for id in 1..=10_000 {
        let open = Event {
            book,
            position: reader.position(),
            elapsed_ms: 0,
            day: Some((id % 10) as Day),
            cause: Action::Open,
        };
        let mut session = Session::start(id, open, IDLE_MS).unwrap();
        session.apply(Event {
            elapsed_ms: 5,
            day: None,
            cause: Action::Clock,
            ..open
        });
        session.apply(Event {
            elapsed_ms: 8,
            day: None,
            cause: Action::Close,
            ..open
        });
        history.insert(session.record());
    }

    // Only the fold and its numeric outputs. Input records, I/O and UI
    // formatting are outside the measured region.
    let measured = allocation_counter::measure(|| {
        let aggregate = history.aggregate(Some(9));
        assert_eq!(aggregate.totals().active_ms, 80_000);
        assert_eq!(aggregate.totals().undated_ms, 30_000);
        assert_eq!(
            aggregate.last_seven_days().unwrap().map(|d| d.active_ms),
            [5000; 7]
        );
    });
    println!(
        "Accumulator {} bytes, fold {} heap allocations",
        size_of::<Accumulator>(),
        measured.count_total
    );
    assert_eq!(measured.count_total, 0);
}

#[test]
fn forward_and_backward_clock_corrections_relabel_only_subsequent_intervals() {
    let f = Fixture::new();
    let frame = Frame::new(480, 800, 384000).unwrap();
    // A wall-clock jump crosses midnight during the first 10 monotonic seconds.
    f.date
        .set(Some(OffsetDateTime::UNIX_EPOCH - Duration::from_secs(5)));
    let mut view = f.open(TEXT, &frame);
    f.seconds.set(10);
    f.date.set(Some(
        OffsetDateTime::UNIX_EPOCH + Duration::from_secs(86400),
    ));
    view.command(Command::Right, &frame);
    f.seconds.set(30);
    f.date.set(Some(OffsetDateTime::UNIX_EPOCH));
    view.command(Command::Left, &frame);
    f.seconds.set(35);
    view.toggle_statistics();
    let title = view.statistics_title().unwrap();
    for label in [
        "Active time   35s",
        "Last 7 days   15s",
        "1970-01-01   5s",
        "1969-12-31   10s",
    ] {
        assert!(title.contains(label), "{title}");
    }
    view.lifecycle(Cause::Close);
    let (history, _) = FileStore::new(&f.root)
        .load(view.screen.reader().book_id())
        .unwrap();
    assert_eq!(
        history
            .last_seven_days(Some(1))
            .unwrap()
            .map(|d| d.active_ms),
        [20_000, 5000, 10_000, 0, 0, 0, 0]
    );
}

#[test]
fn portable_reader_effects_and_desktop_commands_produce_identical_checkpoints() {
    use Command::*;
    let f = Fixture::new();
    let frame = sinopia_reader::Limits::embedded().frame(480, 800).unwrap();
    let mut desktop = f.open(TEXT, &frame);
    let reader = TextReader::new(TEXT, DEFAULT_FONT, &frame, TextStyle::new(24)).unwrap();
    let book = reader.book_id();
    let mut screen = ReaderScreen::new(reader, DEFAULT_FONT, 24);
    let mut policy = sinopia_reader::Session::default();
    let event = |cause, position| {
        Event::from_reading_event(
            ReadingEvent {
                book,
                position,
                cause,
                elapsed: Duration::from_secs(f.seconds.get()),
            },
            Some(0),
        )
    };
    let mut counter = Session::start(1, event(Cause::Open, screen.anchor()), IDLE_MS).unwrap();
    let mut saved = None;
    for (seconds, command) in [(1, Left), (5, Right), (10, Menu), (20, Right), (40, Select)] {
        f.seconds.set(seconds);
        let (change, effects) = policy.dispatch(&mut screen, command, &frame).unwrap();
        assert_eq!(desktop.command(command, &frame), change);
        for cause in effects.events.into_iter().flatten() {
            counter.apply(event(cause, screen.anchor()));
        }
        if effects.save_position {
            saved = Some(screen.anchor());
        }
        assert_eq!(desktop.store.as_ref().unwrap().load(book).unwrap(), saved);
        assert_eq!(desktop.screen.anchor(), screen.anchor());
        assert_eq!(
            desktop.events.opened.as_ref().unwrap().session.record(),
            counter.record()
        );
    }
    f.seconds.set(45);
    desktop.lifecycle(Cause::Close);
    counter.apply(event(Cause::Close, screen.anchor()));
    let (history, _) = FileStore::new(&f.root).load(book).unwrap();
    assert_eq!(history.records().next(), Some(counter.record()));
    assert_eq!(counter.record().active_ms(), 15_000);
    assert_eq!(counter.record().turns(), 1);
}

#[test]
fn session_page_freezes_this_opening_and_the_book_average_until_dismissal() {
    use crate::window::{Shortcut, handle_key};
    use Command::{Down, Menu, Right, Select, Up};
    use winit::keyboard::{Key, NamedKey};

    for (width, height) in [(480, 800), (800, 480)] {
        let f = Fixture::new();
        let mut frame = sinopia_reader::Limits::embedded()
            .frame(width, height)
            .unwrap();
        let mut first = f.open(TEXT, &frame);
        f.seconds.set(10);
        assert_eq!(first.command(Right, &frame), Change::Turned);
        f.seconds.set(30);
        first.lifecycle(Cause::Close);
        drop(first);

        let mut view = f.open(TEXT, &frame);
        let book = view.screen.reader().book_id();
        f.seconds.set(35);
        assert_eq!(view.command(Right, &frame), Change::Turned);
        let anchor = view.screen.anchor();
        f.seconds.set(40);
        assert_eq!(view.command(Menu, &frame), Change::Opened);
        f.seconds.set(90);
        view.command(Right, &frame);
        assert_eq!(view.command(Select, &frame), Change::Reflow);
        view.lifecycle(Cause::Hidden);
        f.seconds.set(200);
        view.lifecycle(Cause::Shown);
        // Ten visible seconds, then only five minutes of the idle hour.
        f.seconds.set(3800);
        view.draw(&mut frame);
        let passage = frame.pixels().to_vec();
        assert_eq!(view.shortcut(Shortcut::Statistics, &frame), Change::Opened);
        let title = view.statistics_title().unwrap();
        assert!(title.starts_with("Reading statistics  •  Sessions   2  •  Page turns   2"));
        assert!(title.contains("Active time   5m 40s"));
        assert!(title.contains("Last 7 days   5m 40s"));
        assert!(title.contains("↓ This session"));
        view.draw(&mut frame);
        let book_page = frame.pixels().to_vec();
        let checkpoint = f.root.join(book.to_string()).join("2.session");
        let saved = fs::read(&checkpoint).unwrap();
        let snapshot = view
            .events
            .opened
            .as_ref()
            .unwrap()
            .session
            .record()
            .clone();

        f.seconds.set(4000);
        assert_eq!(view.command(Up, &frame), Change::None);
        assert_eq!(
            handle_key(&mut view, &Key::Named(NamedKey::ArrowDown), &frame),
            Change::Redraw
        );
        let session = view.statistics_title().unwrap();
        for label in [
            "This session",
            "Active time   5m 10s",
            "Page turns   1",
            "Book average per session   2m 50s",
            "↑ Book",
        ] {
            assert!(session.contains(label), "{session}");
        }
        view.draw(&mut frame);
        assert!(frame.pixels() != book_page);
        assert_eq!(view.command(Down, &frame), Change::None);
        assert_eq!(view.command(Right, &frame), Change::None);
        view.lifecycle(Cause::Hidden);
        f.seconds.set(5000);
        view.lifecycle(Cause::Shown);
        assert_eq!(view.command(Up, &frame), Change::Redraw);
        assert_eq!(view.statistics_title().unwrap(), title);
        view.draw(&mut frame);
        assert!(frame.pixels() == book_page);
        assert_eq!(view.command(Down, &frame), Change::Redraw);
        assert_eq!(view.statistics_title().unwrap(), session);
        assert_eq!(
            view.events.opened.as_ref().unwrap().session.record(),
            &snapshot
        );
        assert_eq!(fs::read(&checkpoint).unwrap(), saved);
        assert_eq!(view.command(Select, &frame), Change::Closed);
        assert_eq!(view.screen.anchor(), anchor);
        assert_eq!(
            view.store.as_ref().unwrap().load(book).unwrap(),
            Some(anchor)
        );
        view.draw(&mut frame);
        assert!(frame.pixels() == passage);

        f.seconds.set(5004);
        for exit in [Key::Named(NamedKey::Escape), Key::Character("s".into())] {
            assert_eq!(view.toggle_statistics(), Change::Opened);
            assert!(view.statistics_title().unwrap().contains("Sessions   2"));
            assert_eq!(view.command(Down, &frame), Change::Redraw);
            assert!(
                view.statistics_title()
                    .unwrap()
                    .contains("Active time   5m 14s")
            );
            assert_eq!(handle_key(&mut view, &exit, &frame), Change::Closed);
        }
        view.lifecycle(Cause::Close);
        let totals = f.totals(book);
        assert_eq!(
            (totals.sessions, totals.turns, totals.active_ms),
            (2, 2, 344_000)
        );
    }
}
