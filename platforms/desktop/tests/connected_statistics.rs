//! The reader stops at EOF before Connect reviews a save. Use real filesystem
//! adapters on both sides of the review and an in-memory BookOrbit response.
use sinopia_core::{
    BookId, Display, Frame, Input, PixelFormat, ProgressStore, Publication, ReadingPosition,
    TextReader, TextStyle, View,
    controls::{Cause, Change, Command},
};
use sinopia_device::overview::OverviewScan;
use sinopia_esp32::{
    checksum,
    sdcard::Session,
    waveshare::{Button, render_screen},
};
use sinopia_fonts::SERIF;
use sinopia_kindle::{PW5, PW6, Profile, filesystem::Library};
use sinopia_kosync::{
    Client, Decision, Error, Local, Outcome, Request, Response, RestoreError, Sender, Service,
    TransportError, Undo, verified_passages, whole_book_fraction,
};
use sinopia_reader::Limits;
use sinopia_storage::FileProgressStore;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    convert::Infallible,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::Instant,
};

const EPUB: &[u8] = include_bytes!("fixtures/the-tide-clock.epub");
const DIGEST: &str = "cb7cb42d05988b4a87504f2163a6af36";
const POINTER: &str = "/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].25";
const PASSAGE: &str = "need the other key.”";
const TARGET: ReadingPosition = at(1, 439);

const fn at(chapter: u32, byte_offset: u64) -> ReadingPosition {
    ReadingPosition {
        chapter: Some(chapter),
        byte_offset,
    }
}

struct BookOrbit;

impl Sender for BookOrbit {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        assert_eq!(request.method, "GET");
        let route = format!("/api/v1/koreader/syncs/progress/{DIGEST}");
        assert!(request.url.ends_with(&route));
        Ok(Response {
            status: 200,
            headers: vec![],
            body: format!(
                r#"{{"document":"{DIGEST}","progress":"{POINTER}","percentage":0.56,"timestamp":86400}}"#
            )
            .into_bytes(),
        })
    }
}

type Files = BTreeMap<PathBuf, Vec<u8>>;

// Include shelf metadata, primary and backup statistics, and any temporary files.
fn snapshot(dir: &Path) -> Files {
    let mut files = Files::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(snapshot(&path));
        } else {
            files.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    files
}

fn review(state: &Path, book: BookId, mut store: FileProgressStore, fat: bool) -> Undo {
    // Simulated client capture for this fixture only. Run the normal map
    // checks against the EPUB's fingerprint, BookId and normalized excerpt.
    let capture = format!(
        "sinopia-kosync\t1\tclient-verified\t9ad7e5a436520384\t{DIGEST}\n\
         chapter\tbyte\txpointer\texcerpt\n1\t439\t{POINTER}\t{PASSAGE}\n"
    );
    let map = verified_passages(capture.as_bytes(), EPUB).unwrap();
    let position = store.load(book).unwrap().unwrap();
    let local = Local {
        document: map.document.clone(),
        position,
        whole_book_fraction: whole_book_fraction(&Publication::open(EPUB).unwrap(), position)
            .unwrap(),
        modified: 10,
    };
    let client = || {
        Client::loopback(
            BookOrbit,
            1,
            Service::BookOrbit,
            "-",
            "-",
            "fixture",
            "test",
        )
        .unwrap()
    };
    let mut current = client();
    let mut old = client();
    let mut expected = snapshot(state);
    let stale = old.pull(&local, &map).unwrap();
    let preview = current.pull(&local, &map).unwrap();
    assert_eq!(preview.incoming().unwrap().position, TARGET);
    assert_eq!(
        preview.decide(&local, Decision::KeepLocal).unwrap(),
        Outcome::Unchanged
    );
    assert_eq!(snapshot(state), expected);

    let undo = current
        .pull(&local, &map)
        .unwrap()
        .apply_remote(&local, book, EPUB, &mut store)
        .unwrap()
        .unwrap();
    let path = state.join(format!("{book}.position"));
    let previous = expected.insert(path.clone(), b"2:1:439".to_vec()).unwrap();
    if fat {
        expected.insert(path.with_extension("bak"), previous);
    }
    assert_eq!(snapshot(state), expected);
    // Same BookId and file fingerprint, but the reviewed save has changed.
    assert!(matches!(
        stale.apply_remote(&local, book, EPUB, &mut store),
        Err(RestoreError::Review(Error::Changed))
    ));
    assert_eq!(snapshot(state), expected);
    undo
}

fn activity(state: &Path, sessions: u64) -> u64 {
    let mut scan = OverviewScan::open(state).unwrap();
    while !scan.advance(2).unwrap() {}
    assert_eq!(scan.skipped(), 0);
    assert_eq!(scan.overview().books, u64::from(sessions != 0));
    let totals = &scan.overview().totals;
    // Each of the two real openings contains exactly one acknowledged turn.
    assert_eq!((totals.sessions, totals.turns), (sessions, sessions));
    assert_eq!(totals.active_ms, totals.undated_ms);
    totals.active_ms
}

#[derive(Clone, Copy)]
enum Host {
    Sd(u16, u16),
    Kindle(Profile),
}

struct Panel<'a> {
    state: &'a Path,
    shelf: bool,
    frames: Vec<(Instant, u32)>,
    hidden: Option<Files>,
    prior: u64,
    before_ms: u64,
}

impl Display for Panel<'_> {
    type Error = Infallible;

    fn present(&mut self, frame: &Frame) -> Result<(), Self::Error> {
        if std::mem::take(&mut self.shelf) {
            return Ok(());
        }
        match self.frames.len() {
            // The second frame is the actual turn, still awaiting acknowledgement.
            1 => assert_eq!(activity(self.state, self.prior), self.before_ms),
            // The statistics panel follows the already acknowledged Tools menu.
            3 => self.hidden = Some(snapshot(self.state)),
            _ => {}
        }
        self.frames.push((Instant::now(), checksum(frame)));
        Ok(())
    }
}

type Events = Vec<(Cause, ReadingPosition)>;

fn read(
    root: &Path,
    host: Host,
    id: BookId,
    start: ReadingPosition,
    end: ReadingPosition,
) -> Events {
    let state = root.join("Sinopia");
    let prior = u64::from(start == TARGET);
    let before = activity(&state, prior);
    let mut panel = Panel {
        state: &state,
        shelf: matches!(host, Host::Kindle(_)),
        frames: Vec::new(),
        hidden: None,
        prior,
        before_ms: before,
    };
    let events = match host {
        Host::Sd(w, h) => {
            let mut frame = Limits::embedded().frame(w, h).unwrap();
            let mut session = Session::open(Some(root), &frame, |_| {}).unwrap();
            assert_eq!(session.path().unwrap(), root.join("Books/tide.epub"));
            assert_eq!(session.reader().book_id(), id);
            assert_eq!(session.screen().anchor(), start);
            render_screen(session.screen(), &mut frame).unwrap();
            panel.present(&frame).unwrap();
            session.presented();
            assert_eq!(session.tools().totals().turns, prior);
            for (button, change) in [
                (Button::Page(Input::Next), Change::Turned),
                (Button::Tools, Change::Opened),
                (Button::Middle, Change::Redraw),
            ] {
                assert_eq!(
                    session.press(&mut frame, &mut panel, button).unwrap(),
                    change
                );
            }
            assert_eq!(session.screen().anchor(), end);
            Events::new()
        }
        Host::Kindle(profile) => {
            use Command::{Right, Select, Up};
            let mut library = Library::open(&root.join("Books"), &state).unwrap();
            let events = Rc::new(RefCell::new(Events::new()));
            let log = events.clone();
            library.on_event(move |book, position, cause| {
                assert_eq!(book, id);
                log.borrow_mut().push((cause, position));
            });
            let limits = Limits {
                format: PixelFormat::Gray8,
                frame_bytes: usize::from(profile.width) * usize::from(profile.height),
                ..Limits::embedded()
            };
            assert_eq!(
                library
                    .run(
                        profile,
                        SERIF,
                        &limits,
                        &mut panel,
                        [Select, Right, Up, Select]
                    )
                    .unwrap(),
                Some(end)
            );
            drop(library);
            let events = Rc::try_unwrap(events).unwrap().into_inner();
            assert_eq!(
                events,
                [
                    (Cause::Open, start),
                    (Cause::Turn, end),
                    (Cause::Hidden, end),
                    (Cause::Close, end),
                ]
            );
            events
        }
    };
    // EOF in Tools stops the adapter. No hidden time can change the checkpoint.
    assert_eq!(snapshot(&state), panel.hidden.unwrap());
    let after = activity(&state, prior + 1);
    // Tools uses its own Instant. The real Open falls between the first two
    // presentations, Hidden between the last two. No sleeps or fixed tolerance.
    let [(opened, page), (turned, _), (menu, _), (stats, _)] = panel.frames[..] else {
        panic!("expected the page, next page, Tools and statistics");
    };
    let visible_ms = (menu - turned).as_millis()..=(stats - opened).as_millis();
    let credited = u128::from(after.checked_sub(before).unwrap());
    assert!(
        visible_ms.contains(&credited),
        "{credited} ms outside {visible_ms:?}"
    );
    if start == TARGET {
        check_passage(host, page);
    }
    events
}

fn check_passage(host: Host, actual: u32) {
    let (mut frame, size) = match host {
        Host::Sd(w, h) => (Limits::embedded().frame(w, h).unwrap(), 24),
        Host::Kindle(p) => (
            Frame::new(
                p.width,
                p.height,
                usize::from(p.width) * usize::from(p.height),
            )
            .unwrap(),
            p.font_size,
        ),
    };
    // Render the known interior byte without using the state directory.
    let mut reader = TextReader::from_publication(
        Publication::open(EPUB).unwrap().into(),
        1,
        SERIF,
        &frame,
        TextStyle::new(size),
    )
    .unwrap();
    assert!(reader.try_restore_position(TARGET).unwrap());
    let offset = TARGET.byte_offset as usize - reader.page_range().start;
    assert!(reader.page_text()[offset..].starts_with(PASSAGE));
    reader.render(&mut frame);
    assert_eq!(actual, checksum(&frame));
}

// The Kindle observer exposes the actual acknowledged event stream. Replay
// it with ten minutes in Tools per opening, and reopen one day after startup.
#[cfg(feature = "window")]
fn check_clock(book: BookId, traces: [Events; 2]) {
    use sinopia_core::controls::ReadingEvent;
    use sinopia_statistics::{Event, History, Session};
    use std::time::Duration;

    let mut history = History::new(book);
    for (trace, origin, visible) in [(&traces[0], 0, 5), (&traces[1], 86_400, 7)] {
        let mut events = trace.iter().zip([0, 2, visible, visible + 600]).map(
            |(&(cause, position), seconds)| {
                Event::from_reading_event(
                    ReadingEvent {
                        book,
                        position,
                        cause,
                        elapsed: Duration::from_secs(origin + seconds),
                    },
                    None,
                )
            },
        );
        let mut session =
            Session::start(history.next_id().unwrap(), events.next().unwrap(), 300_000).unwrap();
        for event in events {
            session.apply(event);
            assert!(history.insert(session.record()));
        }
        assert!(!history.insert(session.record()));
    }
    let totals = history.totals(None);
    assert_eq!(
        (totals.sessions, totals.turns, totals.active_ms),
        (2, 2, 12_000)
    );
}

fn exercise(host: Host, first: ReadingPosition, next: ReadingPosition) -> [Events; 2] {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("Books")).unwrap();
    fs::write(root.join("Books/tide.epub"), EPUB).unwrap();
    let state = root.join("Sinopia");
    fs::create_dir(&state).unwrap();
    let book = Publication::open(EPUB).unwrap().book_id();
    let fat = matches!(host, Host::Sd(..));
    let store = || {
        if fat {
            FileProgressStore::on_fat(&state)
        } else {
            FileProgressStore::new(&state)
        }
    };
    let initial = read(root, host, book, at(0, 0), first);
    assert_eq!(store().load(book).unwrap(), Some(first));
    let undo = review(&state, book, store(), fat);
    assert_eq!(store().load(book).unwrap(), Some(TARGET));
    let resumed = read(root, host, book, TARGET, next);
    assert_eq!(store().load(book).unwrap(), Some(next));
    let after = snapshot(&state);
    assert!(matches!(
        undo.undo(TARGET, EPUB, &mut store()),
        Err(RestoreError::Review(Error::Changed))
    ));
    assert_eq!(snapshot(&state), after);
    [initial, resumed]
}

#[test]
fn x4_seekable_review_survives_sleep_and_a_rejected_turn() {
    use sinopia_core::{EpubLimits, location, xpointer};
    use sinopia_esp32::{
        sdcard::ShelfLabels,
        x4::{App, Event},
    };
    use sinopia_kosync::Document;
    use sinopia_storage::ReadSeekReader;

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("clock.epub");
    fs::write(&path, EPUB).unwrap();
    let state = root.path().join("Sinopia");
    fs::create_dir(&state).unwrap();
    let mut store = FileProgressStore::on_fat(&state);
    let limits = EpubLimits {
        collected_chapter_bytes: 0,
        ..EpubLimits::embedded()
    };
    let card = ReadSeekReader::new(fs::File::open(&path).unwrap());
    let book = Publication::with_limits(xpointer::bounded(&card, &|| false), limits).unwrap();
    let id = book.book_id();
    let position = at(1, 0);
    store.save(id, position).unwrap();
    let local = Local {
        document: Document::fingerprint_at(&card, || false).unwrap(),
        position,
        whole_book_fraction: location::fraction(&book, position).unwrap(),
        modified: 10,
    };
    drop(book);
    let mut client = Client::loopback(
        BookOrbit,
        1,
        Service::BookOrbit,
        "-",
        "-",
        "fixture",
        "test",
    )
    .unwrap();
    let review = client
        .pull_epub_at(&local, &card, limits, || false)
        .unwrap();
    assert_eq!(review.incoming().unwrap().position, TARGET);
    let undo = review
        .apply_remote_at(&local, id, &card, limits, || false, &mut store)
        .unwrap()
        .unwrap();

    struct Screen(bool);
    impl Display for Screen {
        type Error = std::io::Error;
        fn present(&mut self, frame: &Frame) -> Result<(), Self::Error> {
            if self.0 {
                return Err(std::io::Error::other("panel busy"));
            }
            check_passage(Host::Sd(480, 800), checksum(frame));
            Ok(())
        }
    }
    let frame = Limits::embedded().frame(480, 800).unwrap();
    let session = Session::open(Some(root.path()), &frame, |_| {}).unwrap();
    let mut app = App::new(session, frame).unwrap();
    let mut panel = Screen(false);
    let labels = &ShelfLabels::BUTTONS;
    app.start(&mut panel).unwrap();
    app.step(&mut panel, Event::Sleep, labels).unwrap();
    panel.0 = true;
    assert!(app.step(&mut panel, Event::Wake, labels).is_err());
    assert!(app.sleeping());
    panel.0 = false;
    app.step(&mut panel, Event::Wake, labels).unwrap();
    panel.0 = true;
    let next = Event::Button(Button::Page(Input::Next));
    assert!(app.step(&mut panel, next, labels).is_err());
    assert_ne!(app.session().screen().anchor(), TARGET);
    assert_eq!(app.session().displayed(), Some(TARGET));
    // Subsequent input must never publish the rejected frame.
    panel.0 = false;
    assert!(app.step(&mut panel, next, labels).is_err());
    assert_eq!(app.session().tools().totals().turns, 0);
    drop(app);
    assert_eq!(store.load(id).unwrap(), Some(TARGET));
    undo.undo_at(TARGET, &card, limits, || false, &mut store)
        .unwrap();
    assert_eq!(store.load(id).unwrap(), Some(position));
}

#[test]
fn sd_review_and_reopen() {
    // After "need the other key", portrait reaches "which the swifts came
    // in each April". Landscape and both Paperwhites reach "The Other Key".
    exercise(Host::Sd(480, 800), at(1, 0), at(1, 628));
    exercise(Host::Sd(800, 480), at(0, 519), at(2, 0));
}

#[test]
fn kindle_review_and_reopen() {
    for profile in [PW5, PW6] {
        let _traces = exercise(Host::Kindle(profile), at(1, 0), at(2, 0));
        #[cfg(feature = "window")]
        check_clock(Publication::open(EPUB).unwrap().book_id(), _traces);
    }
}
