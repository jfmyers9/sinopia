//! Reuse a real board worker across reader and catalog jobs. No live network.
use super::*;
use sinopia_esp32::x4::daily::{Outcome, Transfer};
use std::{path::Path, time::SystemTime};

const BACK: Input = Input::Reader(Event::Button(Button::HoldMiddle));
const CATALOG: Input = Input::Reader(Event::Touch(Gesture::Tap(240, 766)));
const SYNC: [Input; 2] = [
    Input::Reader(Event::Touch(Gesture::Tap(240, 400))),
    Input::Reader(Event::Touch(Gesture::Tap(360, 720))),
];

struct Run<'a> {
    reader: Reader<'a>,
    panel: Panel,
    board: Board,
}

impl<'a> Run<'a> {
    fn open(card: &'a Card, mut board: Board) -> Self {
        let mut panel = Panel(0);
        let mut reader = Reader::open(&card.0, &mut board).unwrap();
        reader.start(&mut panel).unwrap();
        Self {
            reader,
            panel,
            board,
        }
    }

    fn press(&mut self, keys: impl IntoIterator<Item = Input>) {
        for key in keys {
            assert!(
                !self
                    .reader
                    .step(&mut self.panel, key, &mut self.board)
                    .unwrap()
            );
        }
    }

    fn settle(&mut self) {
        catalog::settle(&mut self.reader, &mut self.panel, &mut self.board);
    }

    fn remember(&mut self, server: &str, user: &str) {
        for (i, field) in ["demo", "password", server, user, "fixture-pass"]
            .iter()
            .enumerate()
        {
            enter(
                &mut self.reader,
                &mut self.panel,
                &mut self.board,
                i as u16,
                field,
            );
        }
        self.press([tap(70, 590), tap(364, 708)]);
        self.settle();
    }

    fn idle(&mut self) {
        let worker = &mut self.board.review;
        assert!(worker.ready().is_ok());
        assert!(worker.passages().is_none() && worker.upload().is_none());
        assert!(worker.take_login().is_none() && worker.take_form().is_none());
        assert!(
            worker.poll().is_none()
                && worker.poll_catalog().is_none()
                && worker.poll_scan().is_none()
        );
    }

    fn check_page(&mut self, saved: &Snapshot) {
        self.idle();
        assert!(self.reader.reading() && !self.reader.loading());
        let session = self.reader.app().session();
        let path = session.path().unwrap();
        let shown = session.displayed().unwrap();
        assert_eq!(
            shown,
            ReadingPosition {
                chapter: Some(0),
                byte_offset: 0
            }
        );
        assert_eq!(session.screen().anchor(), shown);
        assert_eq!(session.tools().totals().turns, saved.turns);
        assert_eq!(self.panel.0, saved.page);
        assert_eq!(path, saved.book);
        // No detached offer may survive Resume, Back, cancellation or sleep.
        assert_eq!(
            self.board
                .review
                .confirm(Transfer::Restore, path, session.reader().book_id(), shown),
            Err(Outcome::Changed)
        );
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        for (path, bytes, modified) in &saved.files {
            assert!(
                fs::read(path).unwrap() == *bytes,
                "changed {}",
                path.display()
            );
            assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), *modified);
        }
    }

    fn review(&mut self) {
        let worker = &self.board.review;
        assert_eq!(worker.ready(), Err(Outcome::Busy));
        assert_eq!(worker.upload(), Some(Transfer::Publish));
        let (local, remote) = worker.passages().unwrap();
        assert!(local.starts_with("The Harbour Bell"));
        assert!(remote.unwrap().starts_with("The Green Buoy"));
        self.press([SELECT]); // Resume reading, no transfer.
    }

    fn download(&mut self, feed: u32) {
        self.press([Input::Home, CATALOG, SELECT]);
        self.settle();
        assert_eq!(self.panel.0, feed);
        self.press([SELECT, NEXT, SELECT]);
        assert!(self.reader.loading() && self.board.review.catalog.is_some());
    }

    fn sleep(mut self, card: &'a Card) -> Self {
        assert!(
            self.reader
                .step(&mut self.panel, Input::Sleep, &mut self.board)
                .unwrap()
        );
        self.idle();
        drop(self.reader);
        Self::open(card, self.board)
    }
}

struct Snapshot {
    page: u32,
    turns: u64,
    book: PathBuf,
    files: Vec<(PathBuf, Vec<u8>, SystemTime)>,
}

impl Snapshot {
    fn new(run: &Run<'_>, root: &Path) -> Self {
        let session = run.reader.app().session();
        let book = session.path().unwrap().to_owned();
        let state = root.join("Sinopia");
        let id = session.reader().book_id();
        assert_eq!(book, state.join(format!("Books/{id}.epub")));
        assert!(
            fs::read(&book).unwrap()
                == include_bytes!("../../../../../../../examples/the-tide-clock.epub")
        );
        let files = [
            book.clone(),
            state.join(format!("{id}.position")),
            state.join(format!("{id}.bak")),
            state.join("x4sync.txt"),
            state.join("x4opds.txt"),
        ]
        .into_iter()
        .map(|path| {
            let bytes = fs::read(&path).unwrap();
            let modified = fs::metadata(&path).unwrap().modified().unwrap();
            (path, bytes, modified)
        })
        .collect();
        Self {
            page: run.panel.0,
            turns: session.tools().totals().turns,
            book,
            files,
        }
    }
}

fn exercise(server: &str) {
    let root = std::env::temp_dir().join(format!(
        "sinopia-online-soak-{}-{server}",
        std::process::id()
    ));
    fs::create_dir(&root).unwrap();
    let card = Card(root);
    let mut run = Run::open(&card, Board::open());
    run.press([CATALOG]);
    run.remember(server, "fixture");
    let feed = run.panel.0;
    run.press([SELECT, NEXT, SELECT]);
    run.settle();
    let imported = run.panel.0;
    run.press([SELECT, tap(128, 646), tap(240, 130), NEXT, PREVIOUS]);
    assert!(run.reader.reading());
    run.press(SYNC);
    run.press([tap(350, 590)]); // Distinct standard sync and OPDS accounts.
    run.remember(server, "standard");
    run.review();
    let saved = Snapshot::new(&run, &card.0);
    run.check_page(&saved);

    super::super::tests::failed_catalog_release_then_retry(&card.0, server == "reader");
    run.check_page(&saved);
    let mut duplicate = None;
    let cycles = if cfg!(debug_assertions) { 2 } else { 8 };
    for cycle in 0..cycles {
        run.press(SYNC);
        run.press([SELECT]);
        assert!(run.board.review.review.is_some());
        run.press([BACK]); // Cancel before consuming even a completed job.
        run.check_page(&saved);

        run.press(SYNC);
        run.press([SELECT]);
        run.settle();
        run.review();
        run.check_page(&saved);

        run.download(feed);
        run.press([BACK]);
        run.idle();
        run.press([tap(240, 528)]);
        run.check_page(&saved);

        // Exhaust exactly the bounded staging slots. The acquisition must
        // fail without claiming any leftover or modifying the existing EPUB.
        let slot = |i| saved.book.parent().unwrap().join(format!("SINO{i:04}.TMP"));
        for i in 0..8 {
            fs::write(slot(i), b"prior").unwrap();
        }
        run.download(feed);
        run.settle();
        run.idle();
        let failed = run.panel.0;
        for i in 0..8 {
            assert_eq!(fs::read(slot(i)).unwrap(), b"prior");
            fs::remove_file(slot(i)).unwrap();
        }
        run.press([Input::Home, tap(240, 528)]);
        run.check_page(&saved);
        run.download(feed);
        run.settle();
        run.idle();
        assert_ne!(run.panel.0, failed);
        assert_ne!(run.panel.0, imported);
        assert_eq!(run.panel.0, *duplicate.get_or_insert(run.panel.0));
        run.press([SELECT, tap(240, 528)]);
        run.check_page(&saved);

        if cycle % 2 == 0 {
            run.download(feed);
        } else {
            run.press(SYNC);
            run.press([SELECT]);
            run.settle();
            assert!(run.board.review.upload().is_some());
        }
        run = run.sleep(&card);
        run.check_page(&saved);
    }
}

#[test]
fn connected_jobs_release_state_across_cancel_retry_sleep_and_reopen() {
    // Bound descriptors in a private process, never the parallel test harness.
    #[cfg(unix)]
    if std::env::var_os("SINOPIA_CONNECTED_SOAK").is_none() {
        let status = std::process::Command::new("sh")
            .args(["-c", "ulimit -n 16 && exec \"$@\"", "soak"])
            .arg(std::env::current_exe().unwrap())
            .args(["workflow::soak::", "--test-threads=1"])
            .env("SINOPIA_CONNECTED_SOAK", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    for &server in SERVERS {
        exercise(server);
    }
}
