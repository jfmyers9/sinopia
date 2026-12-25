//! Drive the real board worker and UI. The transport fixture checks wire
//! order within one job. A second, stateful peer counts writes across jobs.
use super::*;
use sinopia_kosync::{Request, Response, Sender, TransportError};
use std::{
    sync::{Arc, Mutex},
    time::SystemTime,
};

#[derive(Debug, PartialEq)]
struct Checkpoint {
    frame: u32,
    position: ReadingPosition,
    turns: u64,
    saved: Vec<u8>,
    modified: SystemTime,
}

struct Session<'a> {
    reader: Reader<'a>,
    panel: Panel,
    board: Board,
    save: PathBuf,
}

fn card(account: &str) -> Card {
    let path =
        std::env::temp_dir().join(format!("sinopia-publish-{account}-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let card = Card(path);
    fs::write(
        card.0.join("book.epub"),
        include_bytes!("../../../../../../../examples/the-tide-clock.epub"),
    )
    .unwrap();
    card
}

impl<'a> Session<'a> {
    fn open(card: &'a Card) -> Self {
        let mut board = Board::open();
        let mut panel = Panel(0);
        let mut reader = Reader::open(&card.0, &mut board).unwrap();
        reader.start(&mut panel).unwrap();
        for input in [tap(128, 646), tap(240, 130), NEXT, PREVIOUS] {
            reader.step(&mut panel, input, &mut board).unwrap();
        }
        let id = reader.app().session().reader().book_id();
        let save = card.0.join(format!("Sinopia/{id}.position"));
        Self {
            reader,
            panel,
            board,
            save,
        }
    }

    fn checkpoint(&self) -> Checkpoint {
        assert!(self.reader.reading());
        let session = self.reader.app().session();
        Checkpoint {
            frame: self.panel.0,
            position: session.displayed().unwrap(),
            turns: session.tools().totals().turns,
            saved: fs::read(&self.save).unwrap(),
            modified: fs::metadata(&self.save).unwrap().modified().unwrap(),
        }
    }

    fn press(&mut self, inputs: impl IntoIterator<Item = Input>) {
        for input in inputs {
            let sleep = self
                .reader
                .step(&mut self.panel, input, &mut self.board)
                .unwrap();
            assert!(!sleep);
        }
    }

    fn settle(&mut self) {
        let start = Instant::now();
        assert!(self.reader.loading());
        while self.reader.loading() {
            assert!(start.elapsed() < Duration::from_secs(15));
            self.press([Input::Reader(Event::Poll)]);
            std::thread::yield_now();
        }
        assert!(self.board.review.review.is_none());
        assert!(self.board.review.take_login().is_none());
    }

    fn configure(&mut self, account: &str, standard: bool) {
        self.press([tap(240, 400), tap(360, 720)]);
        if standard {
            self.press([tap(350, 590)]);
        }
        let server = if cfg!(feature = "x4-tailnet") {
            "reader"
        } else {
            "reader.example"
        };
        for (index, field) in ["demo", "password", server, account, "fixture-pass"]
            .iter()
            .enumerate()
        {
            enter(
                &mut self.reader,
                &mut self.panel,
                &mut self.board,
                index as u16,
                field,
            );
        }
        self.press([tap(70, 590), tap(364, 708)]);
        self.settle();
    }

    fn recheck(&mut self) {
        self.press([tap(240, 400), tap(360, 720), tap(364, 708)]);
        self.settle();
    }

    fn send(&mut self) {
        assert!(self.board.review.upload().is_some());
        for input in [NEXT, NEXT, SELECT, NEXT] {
            self.press([input]);
            assert!(!self.reader.loading());
        }
        self.press([SELECT]);
        assert!(self.reader.loading());
        assert!(self.board.review.upload().is_none());
    }

    fn resume(&mut self, title: &str, detail: &str) {
        let mut result = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        result.clear();
        draw_list(&mut result, UI_FONT, title, &[detail, "Resume reading"], 1).unwrap();
        assert_eq!(self.panel.0, checksum(&result), "{title}");
        let worker = &mut self.board.review;
        assert!(worker.ready().is_ok());
        assert!(worker.take_login().is_none() && worker.take_form().is_none());
        self.press([SELECT]);
        assert!(self.reader.reading());
    }
}

#[test]
fn explicit_send_requires_confirmation_and_verified_readback() {
    for (account, standard, verified) in [
        ("publish", false, true),
        ("send", true, true),
        ("uncertain", false, false),
    ] {
        let card = card(account);
        let mut session = Session::open(&card);
        for attempt in 0..2 {
            let before = session.checkpoint();
            if attempt == 0 {
                session.configure(account, standard);
            } else {
                session.recheck();
            }
            session.send();
            if attempt == 0 && verified {
                // Cancel after the worker completed the PUT and read-back
                // but before the UI polled it. A queued success is discarded.
                let start = Instant::now();
                let job = session.board.review.review.as_ref().unwrap();
                while !job.handle.is_finished() {
                    assert!(start.elapsed() < Duration::from_secs(15));
                    std::thread::yield_now();
                }
                session.press([tap(240, 448), Input::Reader(Event::Poll)]);
            } else {
                session.settle();
            }
            if attempt == 1 && verified {
                session.resume("Progress sent", "Server verified");
            } else {
                session.resume("Send uncertain", "Check again");
            }
            assert_eq!(session.checkpoint(), before);
            if attempt == 0 {
                // The stateless wire fixture starts each job at The Green
                // Buoy. Move past it before explicitly comparing again.
                session.press([NEXT]);
                assert_eq!(session.reader.app().session().displayed(), Some(GREEN_BUOY));
                session.press([NEXT]);
                assert_eq!(session.checkpoint().turns, before.turns + 2);
            }
        }
    }
}

struct LostReceipt {
    methods: Vec<&'static str>,
    record: Vec<u8>,
}

impl Sender for LostReceipt {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        self.methods.push(request.method);
        match request.method {
            "GET" => Ok(Response {
                status: 200,
                headers: vec![],
                body: self.record.clone(),
            }),
            "PUT" => {
                // The server accepted the position but its reply was lost.
                self.record = request.body;
                Err(TransportError::Timeout)
            }
            _ => panic!("unexpected request"),
        }
    }
}

#[test]
fn lost_receipts_recover_with_one_read_and_no_resend() {
    for standard in [false, true] {
        let card = card("lost");
        let mut session = Session::open(&card);
        let peer = Arc::new(Mutex::new(LostReceipt {
            methods: Vec::new(),
            record: br#"{"document":"cb7cb42d05988b4a87504f2163a6af36","percentage":0.0,"progress":"/body[1]/DocFragment[3]/body[1]/h1[1]/text()[1].0"}"#.to_vec(),
        }));
        session.board.review.fixture = Some(peer.clone());
        for turn in [NEXT, PREVIOUS] {
            let before = session.checkpoint();
            if turn == NEXT {
                session.configure("lost", standard);
            } else {
                session.recheck();
            }
            assert_eq!(peer.lock().unwrap().methods, ["GET"]);
            session.send();
            session.settle();
            session.resume("Send uncertain", "Check again");
            assert_eq!(session.checkpoint(), before);
            assert_eq!(peer.lock().unwrap().methods, ["GET", "GET", "PUT"]);
            session.recheck();
            session.resume("KOReader Sync", "Same passage");
            assert_eq!(Arc::strong_count(&peer), 2); // Board and test only.
            assert_eq!(session.checkpoint(), before);
            session.press([turn]);
            assert_ne!(session.panel.0, before.frame);
            assert_eq!(session.checkpoint().turns, before.turns + 1);
            let methods = std::mem::take(&mut peer.lock().unwrap().methods);
            assert_eq!(methods, ["GET", "GET", "PUT", "GET"]);
        }
    }
}
