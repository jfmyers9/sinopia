//! Drive the real board worker and UI. The transport fixture checks wire
//! order within one job. A second, stateful peer counts writes across jobs.
use super::*;
use sinopia_kosync::{Request, Response, Sender, TransportError};
use std::{
    sync::{Arc, Mutex},
    time::SystemTime,
};

// Reviewed 480 × 800 Mono1 status frames, including the Resume reading
// button. Compare what reached the panel, even if the worker finished
// before a cancellation or lost its receipt.
const POSITION_SAVED: u32 = 0x0447_6b0e;
const SAVE_NOT_CONFIRMED: u32 = 0x60ca_528c;
const ALREADY_IN_SYNC: u32 = 0x1553_423c;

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
        for input in [tap(128, 646), tap(120, 180), NEXT, PREVIOUS] {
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

    fn configure(&mut self, account: &str, standard: bool, server: &str) {
        setup_network(&mut self.reader, &mut self.panel, &mut self.board, server);
        self.press([tap(240, 438)]);
        self.press(SYNC);
        if standard {
            self.press([STANDARD]);
        }
        setup_account(
            &mut self.reader,
            &mut self.panel,
            &mut self.board,
            server,
            account,
        );
        self.settle();
    }

    fn recheck(&mut self) {
        self.press(SYNC);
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

    fn resume(&mut self, expected_frame: u32) {
        assert_eq!(self.panel.0, expected_frame, "unexpected sync result");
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
        for &server in SERVERS {
            send_twice(account, standard, verified, server);
        }
    }
}

fn send_twice(account: &str, standard: bool, verified: bool, server: &str) {
    let card = card(account);
    let mut session = Session::open(&card);
    for attempt in 0..2 {
        let before = session.checkpoint();
        if attempt == 0 {
            session.configure(account, standard, server);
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
            session.resume(POSITION_SAVED);
        } else {
            session.resume(SAVE_NOT_CONFIRMED);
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
                session.configure("lost", standard, SERVERS[0]);
            } else {
                session.recheck();
            }
            assert_eq!(peer.lock().unwrap().methods, ["GET"]);
            session.send();
            session.settle();
            session.resume(SAVE_NOT_CONFIRMED);
            assert_eq!(session.checkpoint(), before);
            assert_eq!(peer.lock().unwrap().methods, ["GET", "GET", "PUT"]);
            session.recheck();
            session.resume(ALREADY_IN_SYNC);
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

#[test]
fn opt_in_reading_time_uses_its_own_post_and_preserves_the_passage() {
    use sinopia_esp32::x4::time_log::Batch;
    for &server in SERVERS {
        let card = card("time");
        let mut session = Session::open(&card);
        session.configure("publish", false, server);
        session.press([SELECT]); // cancel progress comparison
        let before = session.checkpoint();
        let id = session.reader.app().session().reader().book_id();
        let queued = || Batch::load(&card.0, id, 128).unwrap();
        assert!(queued().is_none());
        let menu = [tap(240, 400), PREVIOUS, SELECT];
        session.press(menu);
        session.press([NEXT, SELECT, SELECT]); // enable recording, Back
        assert!(session.reader.reading());
        std::thread::sleep(Duration::from_millis(1100));
        session.press(menu);
        let batch = queued().expect("settled on opening the menu");
        assert_eq!(batch.events().len(), 1);
        assert!(batch.events()[0].seconds >= 1);
        session.press([SELECT]); // back without sending
        assert_eq!(session.checkpoint(), before);
        assert!(queued().is_some());
        session.press(menu);
        session.press([tap(240, 544)]);
        session.settle();
        session.press([SELECT]);
        assert!(queued().is_none());
        assert_eq!(session.checkpoint(), before);
    }
}

#[derive(Default)]
struct LostTimeReceipt {
    attempts: usize,
    saved: Vec<u8>,
}

impl Sender for LostTimeReceipt {
    fn send(&mut self, request: Request) -> Result<Response, TransportError> {
        let hash = sinopia_kosync::page_stats_request(&request).expect("only one scoped POST");
        self.attempts += 1;
        if self.attempts == 1 {
            self.saved = request.body;
            return Err(TransportError::Timeout);
        }
        assert_eq!(request.body, self.saved);
        let reply = if self.attempts == 2 {
            format!(r#"{{"results":[],"unmatched":["{hash}"]}}"#)
        } else {
            let body = std::str::from_utf8(&request.body).unwrap();
            let watermark = body
                .split_once(r#""startTime":"#)
                .unwrap()
                .1
                .split(',')
                .next()
                .unwrap();
            format!(
                r#"{{"results":[{{"hash":"{hash}","accepted":0,"duplicates":1,"watermark":{watermark}}}],"unmatched":[]}}"#
            )
        };
        Ok(Response {
            status: 201,
            headers: vec![],
            body: reply.into_bytes(),
        })
    }
}

#[test]
fn interrupted_time_upload_survives_restart_and_duplicate_receipt() {
    use sinopia_esp32::x4::time_log::Batch;
    let card = card("replay-time");
    let mut session = Session::open(&card);
    session.configure("publish", false, SERVERS[0]);
    session.press([SELECT]);
    let menu = [tap(240, 400), PREVIOUS, SELECT];
    session.press(menu);
    session.press([NEXT, SELECT, SELECT]);
    std::thread::sleep(Duration::from_millis(1100));
    session.press(menu);
    session.press([NEXT, SELECT]); // stop recording, keep this exact batch
    let id = session.reader.app().session().reader().book_id();
    let peer = Arc::new(Mutex::new(LostTimeReceipt::default()));
    for attempt in 1..=3 {
        session.board.review.fixture = Some(peer.clone());
        session.press([PREVIOUS, SELECT]);
        session.settle();
        assert_eq!(peer.lock().unwrap().attempts, attempt);
        assert_eq!(
            Batch::load(&card.0, id, 128).unwrap().is_none(),
            attempt == 3
        );
        session.press([SELECT]);
        if attempt == 1 {
            drop(session);
            session = Session::open(&card);
        }
        if attempt < 3 {
            session.press(menu)
        }
    }
}
