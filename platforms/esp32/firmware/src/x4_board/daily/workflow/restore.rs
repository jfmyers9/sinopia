//! Exercise both provider routes through the board's actual worker.
use super::*;

#[test]
fn bookorbit_restore_requires_confirmation_and_survives_restart() {
    for &server in SERVERS {
        check_epub(false, Finish::Restore, server);
    }
}

#[test]
fn standard_kosync_restore_requires_confirmation_and_survives_restart() {
    for &server in SERVERS {
        check_epub(true, Finish::Restore, server);
    }
}

struct RestorePanel {
    panel: Panel,
    target: u32,
    save: PathBuf,
    presented: bool,
}

impl Display for RestorePanel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        // The host hasn't acknowledged the first restored frame yet.
        // Even if the job finished immediately, disk must still be local.
        if !self.presented {
            assert_eq!(fs::read(&self.save)?, b"2:0:0");
            self.presented = checksum(frame) == self.target;
        }
        self.panel.present(frame)
    }
}

pub(super) fn confirmed(
    card: &Card,
    mut reader: Reader<'_>,
    mut board: Board,
    panel: Panel,
    save: PathBuf,
    target: u32,
) {
    let turns = reader.app().session().tools().totals().turns;
    let mut display = RestorePanel {
        panel,
        target,
        save,
        presented: false,
    };
    assert!(board.review.upload().is_some(), "expected an exact review");
    // Advance from Resume to Restore, then open the separate prompt.
    for key in [NEXT, SELECT] {
        let before = display.panel.0;
        assert!(!reader.step(&mut display, key, &mut board).unwrap());
        assert_ne!(display.panel.0, before);
        assert!(!reader.loading() && !reader.reading() && !display.presented);
    }
    // A second deliberate choice must launch a fresh worker. No local
    // change is allowed before its result has reached the reader.
    for key in [NEXT, SELECT] {
        assert!(!reader.step(&mut display, key, &mut board).unwrap());
    }
    assert!(reader.loading(), "confirmation must recheck progress");
    assert!(!display.presented);
    assert_eq!(fs::read(&display.save).unwrap(), b"2:0:0");
    let start = Instant::now();
    while reader.loading() {
        reader
            .step(&mut display, Input::Reader(Event::Poll), &mut board)
            .unwrap();
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::yield_now();
    }
    assert!(display.presented && reader.reading());
    assert_eq!(display.panel.0, target);
    assert_eq!(reader.app().session().displayed(), Some(GREEN_BUOY));
    assert_eq!(reader.app().session().tools().totals().turns, turns);
    assert!(board.review.upload().is_none());
    assert_eq!(fs::read(&display.save).unwrap(), b"2:1:0");
    assert_eq!(
        fs::read(display.save.with_extension("bak")).unwrap(),
        b"2:0:0"
    );

    drop(reader);
    drop(board);
    let mut board = Board::open();
    let mut reader = Reader::open(&card.0, &mut board).unwrap();
    let mut panel = Panel(0);
    reader.start(&mut panel).unwrap();
    assert!(reader.reading() && !reader.loading());
    assert_eq!(panel.0, target);
    assert_eq!(reader.app().session().displayed(), Some(GREEN_BUOY));
    assert_eq!(reader.app().session().tools().totals().turns, turns);
    assert_eq!(fs::read(display.save).unwrap(), b"2:1:0");
}
