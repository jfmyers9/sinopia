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

const fn tap(x: u16, y: u16) -> Input {
    Input::Reader(Event::Touch(Gesture::Tap(x, y)))
}

const CATALOG: Input = tap(240, 766);
const SETTINGS: Input = tap(346, 650);
const NETWORKS: Input = tap(240, 506);
const FIRST_ROW: Input = tap(240, 143);
const BACK_TO_MENU: Input = tap(76, 42);
const TEST_WIFI: Input = tap(184, 710);
const SAVE: Input = tap(364, 708);
const STANDARD: Input = tap(350, 415);
const REMEMBER: Input = tap(70, 498);
const SYNC: [Input; 2] = [tap(240, 400), tap(240, 595)];

fn enter(reader: &mut Reader<'_>, panel: &mut Panel, board: &mut Board, index: u16, text: &str) {
    assert!(
        !reader
            .step(panel, tap(190, 138 + 90 * index), board)
            .unwrap()
    );
    type_value(reader, panel, board, text);
}

fn type_value(reader: &mut Reader<'_>, panel: &mut Panel, board: &mut Board, text: &str) {
    let mut press = |input| assert!(!reader.step(panel, input, board).unwrap());
    let keys = "1234567890qwertyuiopasdfghjkl@zxcvbnm.-_";
    for c in text.chars() {
        let i = keys.find(c).unwrap() as u16;
        press(tap(32 + 46 * (i % 10), 326 + 60 * (i / 10)));
    }
    press(tap(396, 640));
}

fn poll_until_idle(
    reader: &mut Reader<'_>,
    panel: &mut Panel,
    board: &mut Board,
    timeout: Duration,
) {
    assert!(reader.loading());
    let start = Instant::now();
    while reader.loading() {
        reader
            .step(panel, Input::Reader(Event::Poll), board)
            .unwrap();
        assert!(start.elapsed() < timeout);
        std::thread::yield_now();
    }
}

// Configure connectivity from Home, including when no book has been downloaded.
fn setup_network(reader: &mut Reader<'_>, panel: &mut Panel, board: &mut Board, server: &str) {
    for input in [Input::Home, SETTINGS, NETWORKS] {
        assert!(!reader.step(panel, input, board).unwrap());
    }
    // Cancel before polling, even if the scan has already completed.
    let setup = panel.0;
    let scan = tap(355, 160);
    assert!(!reader.loading() && board.review.scan.is_none());
    reader.step(panel, scan, board).unwrap();
    assert!(reader.loading() && board.review.scan.is_some());
    reader.step(panel, scan, board).unwrap();
    assert!(!reader.loading() && board.review.scan.is_none());
    assert_eq!(panel.0, setup);
    reader.step(panel, scan, board).unwrap();
    poll_until_idle(reader, panel, board, Duration::from_secs(5));
    reader.step(panel, tap(220, 230), board).unwrap(); // Select the fixture SSID.
    type_value(reader, panel, board, "password");
    assert!(board.review.review.is_none());
    reader.step(panel, TEST_WIFI, board).unwrap();
    poll_until_idle(reader, panel, board, Duration::from_secs(5));
    assert!(board.review.review.is_none());
    for input in [SAVE, BACK_TO_MENU] {
        reader.step(panel, input, board).unwrap();
    }
    if server == "reader" {
        for input in [tap(240, 578), FIRST_ROW, BACK_TO_MENU] {
            reader.step(panel, input, board).unwrap();
        }
    }
    reader.step(panel, tap(65, 44), board).unwrap();
    assert!(!reader.loading());
}

fn setup_account(
    reader: &mut Reader<'_>,
    panel: &mut Panel,
    board: &mut Board,
    server: &str,
    user: &str,
) {
    for (i, field) in [server, user, "fixture-pass"].iter().enumerate() {
        enter(reader, panel, board, i as u16, field);
    }
    reader.step(panel, REMEMBER, board).unwrap();
    assert!(!reader.loading() && board.review.review.is_none());
    reader.step(panel, SAVE, board).unwrap();
    assert!(reader.loading());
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
    for input in [tap(128, 646), tap(120, 180)] {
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
    setup_network(&mut reader, &mut panel, &mut board, server);
    let wifi = card.0.join("Sinopia/x4wifi.txt");
    let network = fs::read(&wifi).unwrap();
    assert!(network.starts_with(b"x4wifi1\0"));
    for field in ["demo", "password"] {
        assert!(!network.windows(field.len()).any(|w| w == field.as_bytes()));
    }
    assert!(!card.0.join("Sinopia/x4sync.txt").exists());
    reader.step(&mut panel, tap(240, 438), &mut board).unwrap();
    assert!(reader.reading());
    assert_eq!(panel.0, page);
    for input in SYNC {
        reader.step(&mut panel, input, &mut board).unwrap();
    }
    let setup = panel.0;
    if standard {
        reader.step(&mut panel, STANDARD, &mut board).unwrap();
    }
    let user = if standard { "standard" } else { "fixture" };
    setup_account(&mut reader, &mut panel, &mut board, server, user);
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
    // Opening the reading menu is local. Selecting the saved service
    // explicitly starts one check without another prompt or keyboard.
    reader.step(&mut panel, SYNC[0], &mut board).unwrap();
    assert!(!reader.loading() && board.review.review.is_none());
    reader.step(&mut panel, SYNC[1], &mut board).unwrap();
    assert!(reader.loading() && board.review.review.is_some());
    assert_ne!(panel.0, setup);
    poll_until_idle(&mut reader, &mut panel, &mut board, Duration::from_secs(10));
    assert_eq!(panel.0, compared);
    assert_eq!(saved, fs::read(&profile).unwrap());
    assert_eq!(fs::metadata(&save).unwrap().modified().unwrap(), modified);
    if matches!(finish, Finish::Restore) {
        return restore::confirmed(&card, reader, board, panel, save, target);
    }
    // Forget only the service, leaving the independently saved Wi-Fi usable.
    let sync_row = if cfg!(feature = "x4-tailnet") {
        650
    } else {
        578
    };
    for input in [
        resume,
        Input::Home,
        SETTINGS,
        tap(240, sync_row),
        tap(112, 704),
    ] {
        reader.step(&mut panel, input, &mut board).unwrap();
    }
    assert!(!reader.loading() && board.review.review.is_none());
    assert_eq!(saved, fs::read(&profile).unwrap());
    reader.step(&mut panel, FIRST_ROW, &mut board).unwrap();
    for ext in ["txt", "bak", "new"] {
        assert!(!profile.with_extension(ext).exists());
    }
    assert_eq!(network, fs::read(&wifi).unwrap());
    // Power must discard even a completed Wi-Fi job.
    for input in [NETWORKS, FIRST_ROW, TEST_WIFI] {
        reader.step(&mut panel, input, &mut board).unwrap();
    }
    assert!(reader.loading() && board.review.review.is_some());
    assert!(reader.step(&mut panel, Input::Sleep, &mut board).unwrap());
    assert!(board.review.review.is_none());
    drop(reader);
    let mut resumed = Reader::open(&card.0, &mut board).unwrap();
    resumed.start(&mut panel).unwrap();
    assert_eq!(panel.0, page);
    assert_eq!(resumed.app().session().displayed(), Some(position));
    // Scan is below the saved network. Sleep cancels discovery too.
    for input in [Input::Home, SETTINGS, NETWORKS, tap(355, 230)] {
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
