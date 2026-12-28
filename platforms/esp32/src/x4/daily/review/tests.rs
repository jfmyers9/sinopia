//! Synchronous display and delayed worker using only the bundled test book.
use super::super::{Host, Input, Reader, View};
use super::*;
use crate::checksum;
use alloc::vec::Vec;
use sinopia_core::Display;
use std::{fs, io};

const USE_READER: Input = Input::Reader(Event::Touch(Gesture::Tap(125, 364)));
const USE_SERVER: Input = Input::Reader(Event::Touch(Gesture::Tap(355, 364)));
const SELECT: Input = Input::Reader(Event::Button(Button::Middle));
const BACK: Input = Input::Reader(Event::Button(Button::HoldMiddle));
const NEXT: Input = Input::Reader(Event::Button(Button::Page(sinopia_core::Input::Next)));
const POLL: Input = Input::Reader(Event::Poll);
const fn tap(y: u16) -> Input {
    Input::Reader(Event::Touch(Gesture::Tap(240, y)))
}

#[derive(Default)]
struct Panel {
    count: usize,
    crc: u32,
    reject: bool,
}

impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        if core::mem::take(&mut self.reject) {
            return Err(io::Error::other("panel failure"));
        }
        self.count += 1;
        self.crc = checksum(frame);
        Ok(())
    }
}

#[derive(Default)]
struct Worker {
    running: bool,
    held: bool,
    polls: usize,
    sends: usize,
    cancels: usize,
    outcome: Option<Outcome>,
    link: Option<Vec<u8>>,
}

impl Host for Worker {
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
    fn reviewer(&mut self) -> Option<&mut dyn Reviewer> {
        Some(self)
    }
}

impl Reviewer for Worker {
    fn begin(
        &mut self,
        check: Check,
        _: Box<connect::Form>,
        _: &Path,
        _: ReadingPosition,
    ) -> core::result::Result<(), Outcome> {
        assert!(check == Check::Progress && !self.running && !self.held);
        self.running = true;
        Ok(())
    }
    fn poll(&mut self) -> Option<Outcome> {
        assert!(self.running);
        self.polls += 1;
        let result = self.outcome.take()?;
        self.running = false;
        self.held = result == Outcome::Behind;
        Some(result)
    }
    fn take_login(&mut self) -> Option<Vec<u8>> {
        self.link.take()
    }
    fn upload(&self) -> Option<Transfer> {
        self.held.then_some(Transfer::SetNow)
    }
    fn confirm(
        &mut self,
        action: Transfer,
        _: &Path,
        _: BookId,
        _: ReadingPosition,
    ) -> core::result::Result<(), Outcome> {
        assert!(self.held && !self.running);
        assert_eq!(action, Transfer::SetNow);
        self.held = false;
        self.running = true;
        self.sends += 1;
        Ok(())
    }
    fn cancel(&mut self) {
        assert!(self.held || self.running);
        self.running = false;
        self.held = false;
        self.cancels += 1;
    }
}

fn send(reader: &mut Reader<'_>, panel: &mut Panel, worker: &mut Worker, input: Input) {
    assert!(!reader.step(panel, input, worker).unwrap());
}

fn start(reader: &mut Reader<'_>, panel: &mut Panel, worker: &mut Worker) {
    let mut form = Box::new(connect::Form::default());
    form.can_save_passwords = true;
    assert!(form.recall(
        ["sample", "12345678", "https://demo.test", "reader", "test"],
        true
    ));
    form.remember = false;
    form.saved = false;
    reader.show(panel, worker, View::Setup(form)).unwrap();
    send(
        reader,
        panel,
        worker,
        Input::Reader(Event::Touch(Gesture::Tap(364, 708))),
    );
    assert!(reader.loading() && worker.running);
}

fn quiet(reader: &mut Reader<'_>, panel: &mut Panel, worker: &mut Worker) {
    let count = panel.count;
    let polls = worker.polls;
    for _ in 0..1024 {
        for input in [NEXT, tap(544), Input::Settings, POLL] {
            send(reader, panel, worker, input);
        }
    }
    assert_eq!(worker.polls, polls + 1024);
    assert_eq!(panel.count, count);
    assert!(reader.loading() && worker.running);
}

fn with_book(name: &str, run: impl FnOnce(&mut Reader<'_>, &mut Panel, &mut Worker)) {
    let root =
        std::env::temp_dir().join(std::format!("sinopia-review-{name}-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("book.epub"), crate::BOOK).unwrap();
    let mut panel = Panel::default();
    let mut worker = Worker::default();
    let mut reader = Reader::open(&root, &mut worker).unwrap();
    reader.start(&mut panel).unwrap();
    for _ in 0..2 {
        send(&mut reader, &mut panel, &mut worker, SELECT);
    }
    assert!(reader.reading());
    let page = panel.crc;
    let position = reader.app().session().displayed();
    run(&mut reader, &mut panel, &mut worker);
    assert!(!worker.running && !worker.held);
    assert!(reader.reading() && !reader.loading());
    assert_eq!(panel.crc, page);
    assert_eq!(reader.app().session().displayed(), position);
    drop(reader);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn long_sends_only_present_transitions_and_never_replay_a_confirmation() {
    with_book("sends", |reader, panel, worker| {
        for cancel in [None, Some(tap(448)), Some(SELECT)] {
            start(reader, panel, worker);
            let buffer = reader.overlay.as_ref().unwrap().frame.pixels().as_ptr();
            quiet(reader, panel, worker);
            worker.outcome = Some(Outcome::Behind);
            send(reader, panel, worker, POLL);
            let sends = worker.sends;
            for e in [NEXT, NEXT, SELECT, NEXT, SELECT, SELECT, SELECT] {
                send(reader, panel, worker, e);
            }
            assert_eq!(worker.sends, sends + 1);
            quiet(reader, panel, worker);
            let before = panel.count;
            let wait = panel.crc;
            for _ in 0..20 {
                worker.link = Some(Vec::new());
                send(reader, panel, worker, POLL);
            }
            assert_eq!(panel.count, before);
            worker.link = Some(b"https://login.tailscale.com/a/example".to_vec());
            send(reader, panel, worker, POLL);
            assert_ne!(panel.crc, wait);
            quiet(reader, panel, worker);
            worker.link = Some(Vec::new());
            send(reader, panel, worker, POLL);
            assert_eq!(panel.count, before + 2);
            assert_eq!(panel.crc, wait);
            assert_eq!(
                reader.overlay.as_ref().unwrap().frame.pixels().as_ptr(),
                buffer
            );
            if let Some(event) = cancel {
                send(reader, panel, worker, event);
                assert!(matches!(
                    reader.overlay.as_ref().unwrap().view,
                    View::Result(Outcome::Unverified)
                ));
            } else {
                worker.outcome = Some(Outcome::Published);
                send(reader, panel, worker, POLL);
            }
            let done = panel.count;
            for e in [POLL, NEXT, tap(544), POLL] {
                send(reader, panel, worker, e);
            }
            assert_eq!(worker.sends, sends + 1);
            assert_eq!(panel.count, done);
            assert!(!reader.loading());
            send(reader, panel, worker, SELECT);
            assert!(reader.reading());
        }
        assert_eq!(worker.cancels, 2);
    });
}

#[test]
fn rejected_approval_choice_or_wait_releases_the_job_or_offer() {
    with_book("failure", |reader, panel, worker| {
        for stage in 0..3 {
            start(reader, panel, worker);
            let event = match stage {
                0 => {
                    worker.link = Some(b"https://login.tailscale.com/a/example".to_vec());
                    POLL
                }
                1 => {
                    worker.outcome = Some(Outcome::Behind);
                    POLL
                }
                _ => {
                    worker.outcome = Some(Outcome::Behind);
                    send(reader, panel, worker, POLL);
                    send(reader, panel, worker, USE_READER);
                    tap(544)
                }
            };
            panel.reject = true;
            assert!(reader.step(panel, event, worker).is_err());
            assert!(!worker.running && !worker.held && !reader.loading());
            assert_eq!(worker.cancels, stage + 1);
            for e in [POLL, tap(544), BACK] {
                send(reader, panel, worker, e);
            }
            assert_eq!(worker.sends, 0);
            assert!(reader.reading());
        }
    });
}

#[test]
fn unmappable_positions_only_offer_resume_and_leave_the_save_intact() {
    with_book("mapping", |reader, panel, worker| {
        send(reader, panel, worker, NEXT);
        send(
            reader,
            panel,
            worker,
            Input::Reader(Event::Button(Button::Page(sinopia_core::Input::Previous))),
        );
        let session = reader.app().session();
        let id = session.reader().book_id();
        let save = session
            .path()
            .unwrap()
            .parent()
            .unwrap()
            .join(std::format!("Sinopia/{id}.position"));
        let bytes = fs::read(&save).unwrap();
        let modified = fs::metadata(&save).unwrap().modified().unwrap();
        let turns = session.tools().totals().turns;
        let mut notices = Vec::new();
        for outcome in [
            Outcome::MissingPointer,
            Outcome::Unmapped,
            Outcome::LocalUnmapped,
        ] {
            start(reader, panel, worker);
            worker.outcome = Some(outcome);
            send(reader, panel, worker, POLL);
            assert!(
                matches!(reader.overlay.as_ref().unwrap().view, View::Result(result) if result == outcome)
            );
            assert!(!notices.contains(&panel.crc));
            notices.push(panel.crc);
            for event in [USE_SERVER, USE_READER, NEXT, tap(544), SELECT] {
                send(reader, panel, worker, event);
            }
            assert!(reader.reading());
            assert_eq!(worker.sends, 0);
            assert_eq!(reader.app().session().tools().totals().turns, turns);
            assert_eq!(fs::read(&save).unwrap(), bytes);
            assert_eq!(fs::metadata(&save).unwrap().modified().unwrap(), modified);
        }
    });
}

#[test]
fn status_copy_fits_and_only_the_visible_button_dismisses() {
    use Outcome::*;
    let mut frame = Frame::with_format(480, 800, sinopia_core::PixelFormat::Mono1, 48000).unwrap();
    for result in [
        WifiOk,
        Restore(ReadingPosition {
            chapter: None,
            byte_offset: 0,
        }),
        Published,
        TimeSent,
        TimeMore,
        TimeEmpty,
        TimeStorage,
        TimePending,
        TimeUnmatched,
        TimeUnsupported,
        Changed,
        Unverified,
        SaveFailed,
        Same,
        Ahead,
        Behind,
        Missing,
        MissingPointer,
        Unmapped,
        LocalUnmapped,
        NoBook,
        Credentials,
        Clock,
        Peer,
        TailnetLogin,
        Tunnel,
        SecureConnection,
        Certificate,
        Transfer,
        Disconnect,
        Identity,
        Unavailable,
        Timeout,
        TailnetTimeout,
        InvalidReply,
        Busy,
    ] {
        notice(&mut frame, result).unwrap_or_else(|e| panic!("{result:?} {e}"));
    }
    for action in [
        None,
        Some(super::Transfer::Restore),
        Some(super::Transfer::Publish),
        Some(super::Transfer::SetNow),
    ] {
        let job = Pending::new(action, Event::Button(Button::Middle));
        job.draw(&mut frame).unwrap();
        assert!(!job.should_cancel(&frame, Event::Button(Button::Middle)));
        assert!(job.should_cancel(&frame, Event::Button(Button::HoldMiddle)));
        for (x, y, inside) in [
            (240, 448, true),
            (72, 424, true),
            (407, 471, true),
            (71, 448, false),
            (408, 448, false),
            (240, 423, false),
            (240, 472, false),
            (240, 544, false),
            (240, 270, false),
        ] {
            assert_eq!(
                job.should_cancel(&frame, Event::Touch(Gesture::Tap(x, y))),
                inside
            );
        }
    }
}
