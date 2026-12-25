//! Real portrait controls, SD session, worker, EPUB mapper and request
//! serialization. The station and server are in-memory firmware fixtures.
use super::super::Board;
use sinopia_core::{Display, Frame, Input as Page, ReadingPosition, touch::Gesture};
use sinopia_esp32::{
    checksum,
    waveshare::Button,
    x4::{
        Event,
        daily::{Input, Reader, Reviewer},
    },
};
use std::{
    fs, io,
    path::PathBuf,
    time::{Duration, Instant},
};

#[path = "workflow/restore.rs"]
mod restore;

// The combined image must handle both kinds of server through the same UI.
// A short name is only valid inside the authenticated peer map.
const SERVERS: &[&str] = &[
    "reader.example",
    #[cfg(feature = "x4-tailnet")]
    "reader",
];

const NEXT: Input = Input::Reader(Event::Button(Button::Page(Page::Next)));
const PREVIOUS: Input = Input::Reader(Event::Button(Button::Page(Page::Previous)));
const SELECT: Input = Input::Reader(Event::Button(Button::Middle));
const GREEN_BUOY: ReadingPosition = ReadingPosition {
    chapter: Some(1),
    byte_offset: 0,
};

struct Card(PathBuf);
impl Drop for Card {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap()
    }
}

struct Panel(u32);
impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.0 = checksum(frame);
        Ok(())
    }
}

fn tap(x: u16, y: u16) -> Input {
    Input::Reader(Event::Touch(Gesture::Tap(x, y)))
}

fn enter(reader: &mut Reader<'_>, panel: &mut Panel, board: &mut Board, index: u16, text: &str) {
    let mut press = |input| assert!(!reader.step(panel, input, board).unwrap());
    let stride = 90;
    press(tap(190, 138 + stride * index));
    if index == 0 {
        assert!(reader.loading());
        let start = Instant::now();
        while reader.loading() {
            reader
                .step(panel, Input::Reader(Event::Poll), board)
                .unwrap();
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
        reader.step(panel, tap(220, 120), board).unwrap();
        return;
    }
    let keys = "1234567890qwertyuiopasdfghjkl@zxcvbnm.-_";
    for c in text.chars() {
        let i = keys.find(c).unwrap() as u16;
        press(tap(32 + 46 * (i % 10), 326 + 60 * (i / 10)));
    }
    press(tap(396, 640));
}

#[test]
fn manual_board_check_reads_one_epub_and_resumes_the_unchanged_page() {
    for standard in [false, true] {
        for &server in SERVERS {
            check_epub(standard, Finish::Forget, server);
        }
    }
}

#[derive(Debug)]
enum Finish {
    Forget,
    Restore,
}

fn check_epub(standard: bool, finish: Finish, server: &str) {
    let root = std::env::temp_dir().join(format!(
        "sinopia-board-review-{}-{standard}-{finish:?}",
        std::process::id()
    ));
    fs::create_dir(&root).unwrap();
    let card = Card(root);
    let book = include_bytes!("../../../../../../examples/the-tide-clock.epub");
    fs::write(card.0.join("book.epub"), book).unwrap();
    let mut panel = Panel(0);
    let mut board = Board::open();
    let mut reader = Reader::open(&card.0, &mut board).unwrap();
    reader.start(&mut panel).unwrap();
    for input in [tap(128, 646), tap(240, 130)] {
        reader.step(&mut panel, input, &mut board).unwrap();
    }
    assert!(reader.reading());
    let page = panel.0;
    // The fixture points at The Green Buoy, despite reporting 0%.
    // Record its actual pixels and leave a durable first-page save.
    reader.step(&mut panel, NEXT, &mut board).unwrap();
    let target = panel.0;
    assert_ne!(target, page);
    assert_eq!(reader.app().session().displayed(), Some(GREEN_BUOY));
    reader.step(&mut panel, PREVIOUS, &mut board).unwrap();
    assert_eq!(panel.0, page);
    let id = reader.app().session().reader().book_id();
    let save = card.0.join(format!("Sinopia/{id}.position"));
    assert_eq!(fs::read(&save).unwrap(), b"2:0:0");
    let modified = fs::metadata(&save).unwrap().modified().unwrap();
    let position = reader.app().session().displayed().unwrap();
    let turns = reader.app().session().tools().totals().turns;
    for input in [tap(240, 400), tap(360, 720)] {
        reader.step(&mut panel, input, &mut board).unwrap();
    }
    // A result already waiting on the worker must not be applied when
    // the user goes back before polling, even on a fast scan.
    let setup = panel.0;
    reader.step(&mut panel, tap(190, 138), &mut board).unwrap();
    assert!(reader.loading() && board.review.scan.is_some());
    reader.step(&mut panel, tap(350, 730), &mut board).unwrap();
    assert!(!reader.loading() && board.review.scan.is_none());
    assert_eq!(panel.0, setup);
    if standard {
        reader.step(&mut panel, tap(350, 590), &mut board).unwrap();
    }
    let user = if standard { "standard" } else { "fixture" };
    for (i, text) in ["demo", "password", server, user, "fixture-pass"]
        .iter()
        .enumerate()
    {
        enter(&mut reader, &mut panel, &mut board, i as u16, text);
    }
    assert!(board.review.review.is_none());
    // Wi-Fi succeeds without resetting any of the five fields.
    reader.step(&mut panel, tap(184, 710), &mut board).unwrap();
    let wifi_start = Instant::now();
    while reader.loading() {
        reader
            .step(&mut panel, Input::Reader(Event::Poll), &mut board)
            .unwrap();
        assert!(wifi_start.elapsed() < Duration::from_secs(5));
        std::thread::yield_now();
    }
    assert!(!card.0.join("Sinopia/x4sync.txt").exists());
    reader.step(&mut panel, tap(70, 590), &mut board).unwrap();
    reader.step(&mut panel, tap(364, 708), &mut board).unwrap();
    assert!(reader.loading());
    let start = Instant::now();
    #[cfg(feature = "x4-tailnet")]
    let mut login_frames = Vec::new();
    while reader.loading() {
        reader
            .step(&mut panel, Input::Reader(Event::Poll), &mut board)
            .unwrap();
        #[cfg(feature = "x4-tailnet")]
        if login_frames.last() != Some(&panel.0) {
            login_frames.push(panel.0);
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::yield_now();
    }
    #[cfg(feature = "x4-tailnet")]
    {
        let mut result =
            Frame::with_format(480, 800, sinopia_core::PixelFormat::Mono1, 48000).unwrap();
        sinopia_esp32::x4::connect::draw_login(&mut result, "https://login.tailscale.com/a/demo")
            .unwrap();
        assert_eq!(
            login_frames.contains(&checksum(&result)),
            server == "reader"
        );
    }
    let compared = panel.0;
    let (local, remote) = board.review.passages().expect("expected an exact review");
    assert!(local.starts_with("The Harbour Bell"));
    assert!(remote.unwrap().starts_with("The Green Buoy"));
    let resume = SELECT;
    assert!(board.review.review.is_none());
    reader.step(&mut panel, resume, &mut board).unwrap();
    assert!(reader.reading());
    assert!(board.review.upload().is_none() && board.review.passages().is_none());
    assert_eq!(fs::read(&save).unwrap(), b"2:0:0");
    assert_eq!(fs::metadata(&save).unwrap().modified().unwrap(), modified);
    assert_eq!(panel.0, page);
    assert_eq!(reader.app().session().displayed(), Some(position));
    assert_eq!(reader.app().session().tools().totals().turns, turns);
    assert_eq!(fs::read(card.0.join("book.epub")).unwrap(), book);
    assert!(!card.0.join("Sinopia/bookorbit.origin").exists());

    // A new worker and reader can check again without either password
    // being typed. The removable card has no literal password fields.
    let profile = card.0.join("Sinopia/x4sync.txt");
    let saved = fs::read(&profile).unwrap();
    assert!(saved.starts_with(b"x4sync2\0"));
    for field in ["demo", user, "password", "fixture-pass"] {
        assert!(!saved.windows(field.len()).any(|w| w == field.as_bytes()));
    }
    drop(reader);
    drop(board);
    let mut board = Board::open();
    let mut reader = Reader::open(&card.0, &mut board).unwrap();
    reader.start(&mut panel).unwrap();
    assert_eq!(panel.0, page);
    assert_eq!(reader.app().session().tools().totals().turns, turns);
    for input in [tap(240, 400), tap(360, 720)] {
        reader.step(&mut panel, input, &mut board).unwrap();
    }
    // Loading the saved account is local. Checking still takes one explicit
    // action and never needs another trip through the keyboard.
    assert!(!reader.loading() && board.review.review.is_none());
    assert_ne!(panel.0, setup);
    reader.step(&mut panel, SELECT, &mut board).unwrap();
    assert!(reader.loading() && board.review.review.is_some());
    let start = Instant::now();
    while reader.loading() {
        reader
            .step(&mut panel, Input::Reader(Event::Poll), &mut board)
            .unwrap();
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::yield_now();
    }
    assert_eq!(panel.0, compared);
    assert_eq!(saved, fs::read(&profile).unwrap());
    assert_eq!(fs::metadata(&save).unwrap().modified().unwrap(), modified);
    if matches!(finish, Finish::Restore) {
        return restore::confirmed(&card, reader, board, panel, save, target);
    }
    // Edit setup, then turn off password storage.
    for input in [
        resume,
        tap(240, 400),
        tap(360, 720),
        tap(240, 590),
        tap(70, 590),
    ] {
        reader.step(&mut panel, input, &mut board).unwrap();
    }
    assert!(!profile.exists());
    // Forget removes all persisted copies. The open form remains usable
    // until closed. Power must discard even a completed Wi-Fi job.
    reader.step(&mut panel, tap(184, 710), &mut board).unwrap();
    assert!(reader.loading() && board.review.review.is_some());
    assert!(reader.step(&mut panel, Input::Sleep, &mut board).unwrap());
    assert!(board.review.review.is_none());
    drop(reader);
    let mut resumed = Reader::open(&card.0, &mut board).unwrap();
    resumed.start(&mut panel).unwrap();
    assert_eq!(panel.0, page);
    assert_eq!(resumed.app().session().displayed(), Some(position));
    for input in [tap(240, 400), tap(360, 720), tap(190, 138)] {
        resumed.step(&mut panel, input, &mut board).unwrap();
    }
    assert!(resumed.loading() && board.review.scan.is_some());
    assert!(resumed.step(&mut panel, Input::Sleep, &mut board).unwrap());
    assert!(board.review.scan.is_none());
}

#[path = "workflow/publish.rs"]
mod publish;

#[path = "workflow/catalog.rs"]
mod catalog;

#[path = "workflow/soak.rs"]
mod soak;
