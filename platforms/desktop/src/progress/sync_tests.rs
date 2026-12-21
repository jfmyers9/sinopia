//! Exercise the closed-reader handoff with a simulated in-memory client
//! capture. No passage map, account or network connection is loaded.
use crate::{
    DEFAULT_FONT,
    progress::{ReadingView, resume_epub, statistics::Statistics},
    window::WindowView,
};
use sinopia_core::{
    BookId, Frame, Input, ProgressStore, Publication, ReadingPosition, TextReader, TextStyle, View,
    controls::{Cause, Change, Command, ReaderScreen},
};
use sinopia_kosync::{
    Client, Document, Error, Evidence, Local, Passage, Passages, Request, Response, RestoreError,
    Sender, Service, TransportError, Undo, whole_book_fraction,
};
use sinopia_statistics::{FileStore, History};
use sinopia_storage::{FileProgressStore, FileReader, record};
use std::{
    cell::Cell,
    fs,
    io::Cursor,
    path::Path,
    time::{Duration, Instant},
};

const EPUB: &[u8] = include_bytes!("../../tests/fixtures/the-tide-clock.epub");
const SIZE: u16 = 32;
const TARGET: ReadingPosition = ReadingPosition {
    chapter: Some(1),
    byte_offset: 439,
};
const PASSAGE: &str = "need the other key.”";
const POINTER: &str = "/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].25";

struct Desktop {
    state: tempfile::TempDir,
    book: BookId,
    seconds: Cell<u64>,
}

impl Desktop {
    fn progress(&self) -> FileProgressStore {
        FileProgressStore::new(self.state.path().join("progress"))
    }

    fn saved(&self) -> ReadingPosition {
        let position = self.progress().load(self.book).unwrap().unwrap();
        let path = self
            .state
            .path()
            .join("progress")
            .join(format!("{}.position", self.book));
        assert_eq!(fs::read_to_string(path).unwrap(), record::encode(position));
        position
    }

    fn check_transfer(&self, position: ReadingPosition, first: &[u8]) {
        assert_eq!(self.saved(), position);
        assert_eq!(self.checkpoint(1), first);
        assert_eq!(self.history().records().count(), 1);
    }

    fn history(&self) -> History {
        let (history, skipped) = FileStore::new(self.state.path().join("statistics"))
            .load(self.book)
            .unwrap();
        assert_eq!(skipped, 0);
        history
    }

    fn checkpoint(&self, id: u64) -> Vec<u8> {
        fs::read(
            self.state
                .path()
                .join("statistics")
                .join(self.book.to_string())
                .join(format!("{id}.session")),
        )
        .unwrap()
    }

    fn open(&self, path: &Path, frame: &Frame) -> ReadingView<'_, FileProgressStore, Statistics> {
        self.seconds.set(0);
        let mut store = self.progress();
        let epub = Publication::open(FileReader::from(fs::File::open(path).unwrap())).unwrap();
        assert_eq!(epub.book_id(), self.book);
        let resume = resume_epub(&epub, &mut store);
        let reader = TextReader::from_publication(
            epub.into(),
            resume.and_then(|p| p.chapter).unwrap_or(0) as usize,
            DEFAULT_FONT,
            frame,
            TextStyle::new(SIZE),
        )
        .unwrap();
        let screen = ReaderScreen::new(reader, DEFAULT_FONT, SIZE);
        let stats = Statistics::new(Some(self.state.path().join("statistics")));
        let mut view = ReadingView::new(screen, Some(store), false, resume, stats).unwrap();
        let origin = Instant::now();
        view.now = Box::new(move || origin + Duration::from_secs(self.seconds.get()));
        view.lifecycle(Cause::Open);
        view
    }
}

// Return the same snapshot at preview and confirmation, without HTTP.
struct Capture {
    body: Vec<u8>,
    gets: usize,
}

impl Sender for &mut Capture {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        assert_eq!(request.method, "GET");
        self.gets += 1;
        Ok(Response {
            status: 200,
            headers: vec![],
            body: self.body.clone(),
        })
    }
}

fn transfer(host: &Desktop, service: Service, before: ReadingPosition, first: &[u8]) -> Undo {
    // Both the review and its confirmation run while the reader is closed.
    let publication = Publication::open(EPUB).unwrap();
    let local = Local {
        document: Document::fingerprint(Cursor::new(EPUB)).unwrap(),
        position: before,
        whole_book_fraction: whole_book_fraction(&publication, before).unwrap(),
        modified: 100,
    };
    let map = Passages {
        document: local.document.clone(),
        entries: vec![Passage {
            position: TARGET,
            pointer: POINTER.into(),
            text: PASSAGE.into(),
            evidence: Evidence::ClientVerified, // Simulated only inside this test.
        }],
    };
    let mut capture = Capture {
        body: format!(
            r#"{{"document":"{}","progress":"{POINTER}","percentage":0.56,"timestamp":110}}"#,
            local.document.digest()
        )
        .into_bytes(),
        gets: 0,
    };
    let mut accept = || {
        // Inert placeholders satisfy the client constructor. Capture
        // discards all headers and never opens a socket.
        let mut client =
            Client::loopback(&mut capture, 1, service, "-", "-", "fixture", "test").unwrap();
        let preview = client.pull(&local, &map).unwrap();
        host.check_transfer(before, first);
        let undo = preview
            .apply_remote(&local, host.book, EPUB, &mut host.progress())
            .unwrap()
            .unwrap();
        host.check_transfer(TARGET, first);
        undo
    };
    accept().undo(TARGET, EPUB, &mut host.progress()).unwrap();
    host.check_transfer(before, first);
    let undo = accept();
    assert_eq!(capture.gets, 4);
    undo
}

#[test]
fn reviewed_transfer_preserves_desktop_history_until_the_next_real_turn() {
    for service in [Service::KoSync, Service::BookOrbit] {
        trace(service);
    }
}

fn trace(service: Service) {
    use Cause::{Close, Hidden};
    let publication = Publication::open(EPUB).unwrap();
    let host = Desktop {
        state: tempfile::tempdir().unwrap(),
        book: publication.book_id(),
        seconds: Cell::new(0),
    };
    let source = host.state.path().join("story.epub");
    fs::write(&source, EPUB).unwrap();
    let mut frame = sinopia_reader::Limits::embedded().frame(480, 800).unwrap();

    // Generate an existing canonical save with a real turn. Only the first
    // five minutes after it count, even though the window sits idle for ten.
    {
        let mut reader = host.open(&source, &frame);
        host.seconds.set(8);
        assert_eq!(reader.command(Command::Right, &frame), Change::Turned);
        host.seconds.set(608);
        reader.lifecycle(Close);
    }
    let before = host.saved();
    assert_ne!(before, TARGET);
    let first = host.checkpoint(1);
    let history = host.history();
    let saved = history.records().next().unwrap();
    assert!(saved.closed());
    assert_eq!(saved.position(), before);
    assert_eq!((saved.turns(), saved.active_ms()), (1, 308_000));
    let undo = transfer(&host, service, before, &first);

    // Inspect statistics immediately after the rename. Even two hours
    // spent on this overlay alone must not create a reading session.
    let renamed = source.with_file_name("renamed.epub");
    fs::rename(&source, &renamed).unwrap();
    {
        let mut reader = host.open(&renamed, &frame);
        assert_eq!(reader.screen.anchor(), TARGET);
        host.check_transfer(TARGET, &first);
        assert_eq!(reader.toggle_statistics(), Change::Opened);
        let book = reader.statistics_title().unwrap();
        for label in ["Sessions   1", "Page turns   1", "Active time   5m 08s"] {
            assert!(book.contains(label), "{book}");
        }
        assert_eq!(reader.command(Command::Down, &frame), Change::Redraw);
        let session = reader.statistics_title().unwrap();
        for label in ["This session", "Page turns   0", "Active time   0s"] {
            assert!(session.contains(label), "{session}");
        }
        host.seconds.set(7200);
        reader.lifecycle(Close);
    }
    host.check_transfer(TARGET, &first);

    // Check the rendered page and the next anchor independently of the
    // saved-position path. The reviewed byte lies inside the page.
    let mut expected = TextReader::from_publication(
        publication.into(),
        1,
        DEFAULT_FONT,
        &frame,
        TextStyle::new(SIZE),
    )
    .unwrap();
    assert!(expected.try_restore_position(TARGET).unwrap());
    let offset = TARGET.byte_offset as usize - expected.page_range().start;
    assert!(offset > 0 && expected.page_text()[offset..].starts_with(PASSAGE));
    let mut reference = sinopia_reader::Limits::embedded().frame(480, 800).unwrap();
    expected.render(&mut reference);
    assert!(expected.try_turn(Input::Next).unwrap());
    let next = expected.position();
    assert_ne!(next, TARGET);
    {
        let mut reader = host.open(&renamed, &frame);
        reader.draw(&mut frame);
        assert_eq!(reader.screen.anchor(), TARGET);
        assert!(frame.pixels() == reference.pixels());
        host.check_transfer(TARGET, &first);
        host.seconds.set(3);
        assert_eq!(reader.command(Command::Right, &frame), Change::Turned);
        assert_eq!(host.saved(), next);
        let totals = host.history().totals(None);
        assert_eq!(
            (totals.sessions, totals.turns, totals.active_ms),
            (2, 2, 311_000)
        );
        host.seconds.set(8);
        reader.lifecycle(Hidden);
        host.seconds.set(3608);
        reader.lifecycle(Close);
        assert_eq!(reader.screen.anchor(), next);
    }
    let history = host.history();
    let saved = history.records().last().unwrap();
    assert!(saved.closed());
    assert_eq!(saved.position(), next);
    assert_eq!((saved.turns(), saved.active_ms()), (1, 8_000));
    let totals = history.totals(None);
    assert_eq!(
        (totals.sessions, totals.turns, totals.active_ms),
        (2, 2, 316_000)
    );

    // Even a caller holding the old snapshot cannot undo over a later turn.
    let second = host.checkpoint(2);
    assert!(matches!(
        undo.undo(TARGET, EPUB, &mut host.progress()),
        Err(RestoreError::Review(Error::Changed))
    ));
    assert_eq!(host.saved(), next);
    assert_eq!(host.checkpoint(1), first);
    assert_eq!(host.checkpoint(2), second);
    assert_eq!(host.history().totals(None), totals);
}
