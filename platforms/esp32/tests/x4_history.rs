//! Each boot runs in a new host process. Exiting with the reader live skips
//! its Drop/Close checkpoint, as on a cold reset between button presses.
#![cfg(feature = "sdcard")]

#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use sinopia_core::{Display, Frame, Input};
use sinopia_device::overview::OverviewScan;
use sinopia_esp32::{
    sdcard::{Session, ShelfLabels},
    waveshare::Button,
    x4::{App, Event},
};
use sinopia_reader::Limits;
use sinopia_storage::record;
use std::{env, fs, io, path::Path, process};

const BOOT: &str = "SINOPIA_TEST_X4_HISTORY_BOOT";
const PROGRESS: &str = "Sinopia/9ad7e5a436520384.position";
const HISTORY: &str = "Sinopia/statistics/9ad7e5a436520384.txt";

struct Panel {
    reject: bool,
}

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!(frame.pixels().len(), 48_000);
        if self.reject {
            return Err(io::Error::other("refresh rejected"));
        }
        Ok(())
    }
}

fn boot(root: &Path, reject: bool) -> ! {
    let frame = Limits::embedded().frame(480, 800).unwrap();
    let session = Session::open(Some(root), &frame, |_| {}).unwrap();
    assert!(session.path().is_some());
    let mut app = App::new(session, frame).unwrap();
    let mut panel = Panel { reject: false };
    app.start(&mut panel).unwrap();
    let anchor = app.session().displayed().unwrap();
    let progress = root.join(PROGRESS);
    if progress.try_exists().unwrap() {
        assert_eq!(
            fs::read_to_string(&progress).unwrap(),
            record::encode(anchor)
        );
    }
    let before = app.session().tools().totals();
    panel.reject = reject;
    let next = Event::Button(Button::Page(Input::Next));
    let result = app.step(&mut panel, next, &ShelfLabels::BUTTONS);
    let after = app.session().tools().totals();
    if reject {
        assert!(result.is_err());
        assert_ne!(app.session().screen().anchor(), anchor);
        assert_eq!(app.session().displayed(), Some(anchor));
        assert_eq!(after, before);
    } else {
        result.unwrap();
        let page = app.session().displayed().unwrap();
        assert_ne!(page, anchor);
        assert_eq!(fs::read_to_string(progress).unwrap(), record::encode(page));
        assert_eq!(after.sessions, before.sessions + 1);
        assert_eq!(after.turns, before.turns + 1);
        assert!(after.active_ms >= before.active_ms);
    }
    assert_eq!(after.undated_ms, after.active_ms);
    assert_eq!(after.today_ms, None);
    let mut scan = OverviewScan::open(&root.join("Sinopia")).unwrap();
    while !scan.advance(1).unwrap() {}
    assert_eq!(scan.skipped(), 0);
    assert_eq!(scan.overview().books, 1);
    assert_eq!(scan.overview().totals, after);
    process::exit(0);
}

#[test]
fn x4_history_across_cold_boots() {
    if let Ok(mode) = env::var(BOOT) {
        let root = env::current_dir().unwrap();
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("sinopia-card-")
        );
        boot(&root, mode == "reject");
    }

    let card = card::Card::new();
    fs::write(card.0.join("clock.epub"), card::EPUB).unwrap();
    // At 25 px the second chapter spans two portrait pages.
    fs::create_dir_all(card.0.join("Sinopia/sizes")).unwrap();
    fs::write(card.0.join("Sinopia/sizes/9ad7e5a436520384.txt"), "25").unwrap();
    let run = |mode| {
        let output = process::Command::new(env::current_exe().unwrap())
            .args(["--exact", "x4_history_across_cold_boots", "--nocapture"])
            .current_dir(&card.0)
            .env(BOOT, mode)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "boot {mode} failed\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let history = card.0.join(HISTORY);
    let backup = history.with_extension("bak");
    let staged = history.with_extension("new");
    let progress = card.0.join(PROGRESS);
    run("turn");
    let first = fs::read(&history).unwrap();
    run("turn");
    let second = fs::read(&history).unwrap();
    let passage = fs::read(&progress).unwrap();
    assert_ne!(first, second);
    assert_eq!(fs::read(&backup).unwrap(), first);
    run("reject");
    assert_eq!(fs::read(&history).unwrap(), second);
    assert_eq!(fs::read(&progress).unwrap(), passage);

    // History falls back one checkpoint. The separately committed passage
    // stays put, and a complete staging file never contributes a turn.
    fs::rename(&history, &staged).unwrap();
    fs::write(&history, [0xff; 65]).unwrap();
    run("reject");
    assert_eq!(fs::read(&progress).unwrap(), passage);
    assert_eq!(fs::read(&staged).unwrap(), second);
    run("turn");
    assert_ne!(fs::read(&progress).unwrap(), passage);
    assert!(!staged.exists());
    assert_eq!(fs::read(backup).unwrap(), first);
    let mut scan = OverviewScan::open(&card.0.join("Sinopia")).unwrap();
    while !scan.advance(1).unwrap() {}
    let totals = &scan.overview().totals;
    assert_eq!((totals.sessions, totals.turns), (2, 2));
}
