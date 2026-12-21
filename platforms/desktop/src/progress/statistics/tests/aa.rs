//! Exercise the full Aa controls without loading desktop preferences.
use super::*;
use crate::progress::resume_epub;
use sinopia_core::{
    Input, Publication, ReadingPosition,
    controls::{TypeCatalog, TypeSettings},
};
use sinopia_device::typography::SANS;
use sinopia_storage::{FileProgressStore, FileReader};

const FACES: [(&str, &[u8]); 2] = [
    ("Liberation Serif", DEFAULT_FONT),
    ("Liberation Sans", SANS),
];

#[derive(Default)]
struct Catalog {
    applied: Cell<Option<(BookId, TypeSettings)>>,
}

impl TypeCatalog for Catalog {
    fn font_count(&self) -> usize {
        FACES.len()
    }

    fn font_name(&self, index: usize) -> &str {
        FACES[index].0
    }

    fn font_bytes(&self, index: usize) -> Option<&[u8]> {
        Some(FACES[index].1)
    }

    fn applied(&self, _: TypeSettings) {
        panic!("Apply must identify the book")
    }

    fn applied_to(&self, book: BookId, settings: TypeSettings) {
        assert!(
            self.applied.replace(Some((book, settings))).is_none(),
            "extra settings write"
        );
    }
}

struct Progress {
    file: FileProgressStore,
    writes: Vec<(BookId, ReadingPosition)>,
}

impl ProgressStore for Progress {
    type Error = io::Error;

    fn load(&self, book: BookId) -> io::Result<Option<ReadingPosition>> {
        self.file.load(book)
    }

    fn save(&mut self, book: BookId, position: ReadingPosition) -> io::Result<()> {
        self.writes.push((book, position));
        self.file.save(book, position)
    }
}

struct Trace {
    log: Vec<ReadingEvent>,
    sink: Statistics,
}

impl EventSink for Trace {
    fn receive(&mut self, event: ReadingEvent) {
        self.log.push(event);
        self.sink.receive(event);
    }
}

fn open<'a>(
    f: &Fixture,
    frame: &Frame,
    catalog: &'a Catalog,
    settings: TypeSettings,
) -> ReadingView<'a, Progress, Trace> {
    let mut store = Progress {
        file: FileProgressStore::new(f.root.join("progress")),
        writes: Vec::new(),
    };
    let source = File::open(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/the-tide-clock.epub"
    ))
    .unwrap();
    let epub = Publication::open(FileReader::from(source)).unwrap();
    let saved = resume_epub(&epub, &mut store);
    let reader = TextReader::from_publication(
        epub.into(),
        saved.and_then(|p| p.chapter).unwrap_or(0) as usize,
        catalog.font_bytes(settings.font).unwrap(),
        frame,
        settings.style,
    )
    .unwrap();
    let screen = ReaderScreen::with_typography(reader, catalog, settings);
    let trace = Trace {
        log: vec![],
        sink: f.sink(),
    };
    let mut view = ReadingView::new(screen, Some(store), false, saved, trace).unwrap();
    view.now = f.clock();
    view.lifecycle(Cause::Open);
    view
}

#[test]
fn full_aa_preserves_the_epub_anchor_and_accounts_only_for_visible_reading() {
    use Cause::*;
    use Command::{Back, Down, Left, Menu, Right, Select};
    let f = Fixture::new();
    let mut frame = sinopia_reader::Limits::embedded().frame(480, 800).unwrap();
    let catalog = Catalog::default();
    // At 32 px one turn lands within the first chapter, away from byte zero.
    let serif = TypeSettings {
        font: 0,
        style: TextStyle::new(32),
    };
    let sans = TypeSettings {
        font: 1,
        style: TextStyle {
            font_size: 33,
            margin: 41,
            line_gap: 9,
        },
    };
    let mut view = open(&f, &frame, &catalog, serif);
    let book = view.screen.reader().book_id();
    let start = view.screen.anchor();
    f.seconds.set(5);
    assert_eq!(view.command(Right, &frame), Change::Turned);
    let anchor = view.screen.reader().position();
    assert_ne!(anchor, start);
    assert_eq!(view.screen.anchor(), anchor);
    assert_eq!(view.store.as_ref().unwrap().writes, [(book, anchor)]);
    assert_eq!(f.totals(book).active_ms, 5_000);
    view.draw(&mut frame);
    let original = frame.pixels().to_vec();

    f.seconds.set(10);
    assert_eq!(view.command(Menu, &frame), Change::Opened);
    for key in [Right, Down, Right, Down, Right, Down, Right, Down] {
        assert_eq!(view.command(key, &frame), Change::Redraw);
    }
    assert_eq!(view.screen.menu_draft(), Some((sans, 4)));
    assert_eq!(view.screen.settings(), serif);
    assert_eq!(catalog.applied.get(), None);
    f.seconds.set(75);
    assert_eq!(view.command(Select, &frame), Change::Reflow);
    assert_eq!(catalog.applied.get(), Some((book, sans)));
    assert_eq!(view.screen.settings(), sans);
    assert_eq!(view.screen.anchor(), anchor);
    // A page start substituted for the original passage would drift on restart.
    assert_ne!(view.screen.reader().position(), anchor);
    assert!(
        view.screen
            .reader()
            .page_range()
            .contains(&(anchor.byte_offset as usize))
    );
    view.draw(&mut frame);
    let applied = frame.pixels().to_vec();
    assert!(original != applied);
    assert_eq!(f.totals(book).active_ms, 10_000);

    // The visible idle interval earns five minutes. Cancelling Aa while
    // occluded must wait for the window before restarting the clock.
    f.seconds.set(500);
    assert_eq!(view.command(Menu, &frame), Change::Opened);
    for key in [Left, Down, Left, Down, Left, Down, Left, Down, Down] {
        assert_eq!(view.command(key, &frame), Change::Redraw);
    }
    assert_eq!(view.screen.menu_draft(), Some((serif, 5)));
    f.seconds.set(600);
    view.lifecycle(Hidden);
    f.seconds.set(900);
    assert_eq!(view.command(Select, &frame), Change::Closed);
    assert_eq!(view.screen.settings(), sans);
    assert_eq!(view.screen.anchor(), anchor);
    view.draw(&mut frame);
    assert!(frame.pixels() == applied);
    f.seconds.set(1000);
    view.lifecycle(Shown);
    assert_eq!(f.totals(book).active_ms, 310_000);

    // A real invalid layout leaves the error and draft in the menu.
    f.seconds.set(1007);
    assert_eq!(view.command(Menu, &frame), Change::Opened);
    let path = f.root.join(book.to_string()).join("1.session");
    let checkpoint = fs::read(&path).unwrap();
    for key in [Down, Down] {
        assert_eq!(view.command(key, &frame), Change::Redraw);
    }
    for _ in usize::from(sans.style.margin)..frame.width() / 2 {
        assert_eq!(view.command(Right, &frame), Change::Redraw);
    }
    f.seconds.set(1250);
    assert_eq!(view.command(Select, &frame), Change::Redraw);
    assert!(view.menu_open());
    assert_eq!(view.screen.menu_draft().unwrap().0.style.margin, 240);
    assert_eq!(view.screen.settings(), sans);
    assert_eq!(view.screen.anchor(), anchor);
    assert_eq!(
        view.command(Command::Turn(Input::Next), &frame),
        Change::None
    );
    view.draw(&mut frame);
    assert!(frame.pixels() != applied);
    f.seconds.set(1400);
    assert_eq!(view.command(Back, &frame), Change::Closed);
    view.draw(&mut frame);
    assert!(frame.pixels() == applied);
    assert_eq!(fs::read(path).unwrap(), checkpoint);
    assert_eq!(f.totals(book).active_ms, 317_000);
    f.seconds.set(1403);
    view.lifecycle(Close);
    view.lifecycle(Close);
    assert_eq!(view.store.as_ref().unwrap().writes, [(book, anchor)]);

    let event = |seconds, cause, position| ReadingEvent {
        book,
        position,
        cause,
        elapsed: Duration::from_secs(seconds),
    };
    let expected = [
        event(0, Open, start),
        event(5, Turn, anchor),
        event(10, Hidden, anchor),
        event(75, Reflow, anchor),
        event(75, Shown, anchor),
        event(500, Hidden, anchor),
        event(1000, Shown, anchor),
        event(1007, Hidden, anchor),
        event(1400, Shown, anchor),
        event(1403, Close, anchor),
    ];
    assert_eq!(view.events.log, expected);
    drop(view);

    // Drive the portable counter independently from the expected trace.
    let mut events = expected
        .map(|e| Event::from_reading_event(e, Some(0)))
        .into_iter();
    let mut counter = Session::start(1, events.next().unwrap(), IDLE_MS).unwrap();
    for e in events {
        counter.apply(e);
    }
    let totals = Totals {
        sessions: 1,
        turns: 1,
        active_ms: 320_000,
        today_ms: Some(320_000),
        undated_ms: 0,
    };
    assert_eq!(f.totals(book), totals);

    f.seconds.set(0);
    let restored = catalog.applied.get().unwrap().1;
    let fresh = Catalog::default();
    let mut reopened = open(&f, &frame, &fresh, restored);
    assert_eq!(f.totals(book), totals);
    assert_eq!(reopened.screen.settings(), sans);
    assert_eq!(reopened.screen.anchor(), anchor);
    reopened.draw(&mut frame);
    assert!(frame.pixels() == applied);
    f.seconds.set(4);
    reopened.lifecycle(Close);
    assert_eq!(
        reopened.events.log,
        [event(0, Open, anchor), event(4, Close, anchor)]
    );
    assert!(reopened.store.unwrap().writes.is_empty());
    assert_eq!(fresh.applied.get(), None);
    let (history, skipped) = FileStore::new(&f.root).load(book).unwrap();
    assert_eq!(skipped, 0);
    assert_eq!(history.records().next(), Some(counter.record()));
    assert_eq!(
        history.totals(Some(0)),
        Totals {
            sessions: 2,
            active_ms: 324_000,
            today_ms: Some(324_000),
            ..totals
        }
    );
}
