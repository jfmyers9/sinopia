//! Exercise the real Connect/EOF boundary without configuring a server.
use crate::{Device, Key::*, card, run};
use sinopia_core::{BookId, Display, Frame, ProgressStore, ReadingPosition};
use sinopia_device::overview::OverviewScan;
use sinopia_esp32::checksum;
use sinopia_storage::FileProgressStore;
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

const BOOK: &str = "9ad7e5a436520384";
const DEVICES: [Device; 4] = [Device::X4Pro, Device::Waveshare, Device::Pw5, Device::Pw6];

#[derive(Debug, PartialEq)]
struct Saved {
    position: Option<(String, SystemTime)>,
    sessions: u64,
    turns: u64,
    ms: u64,
}

fn saved(state: &Path) -> Saved {
    let path = state.join(format!("{BOOK}.position"));
    let position = path.try_exists().unwrap().then(|| {
        let modified = path.metadata().unwrap().modified().unwrap();
        (fs::read_to_string(path).unwrap(), modified)
    });
    let mut scan = OverviewScan::open(state).unwrap();
    while !scan.advance(4).unwrap() {}
    assert_eq!(scan.skipped(), 0);
    let totals = &scan.overview().totals;
    assert_eq!(totals.active_ms, totals.undated_ms);
    Saved {
        position,
        sessions: totals.sessions,
        turns: totals.turns,
        ms: totals.active_ms,
    }
}

struct Attempt {
    pixels: u32,
    saved: Saved,
    at: Instant,
}

// A short opening can end before the monotonic clock advances one whole
// millisecond. Without a turn it earns a session only if it earned time.
fn check_no_turn(open: &Attempt, close: &Saved, until: Instant) {
    let elapsed = close.ms.checked_sub(open.saved.ms).unwrap();
    assert!(u128::from(elapsed) <= (until - open.at).as_millis());
    assert_eq!(close.sessions, open.saved.sessions + u64::from(elapsed > 0));
    assert_eq!(close.turns, 0);
    assert_eq!(close.position, open.saved.position);
}

struct Panel {
    state: PathBuf,
    attempts: Vec<Attempt>,
    reject: Option<usize>,
}

impl Panel {
    fn new(root: &Path) -> Self {
        card::prepare(root, None).unwrap();
        Self {
            state: root.join("Sinopia"),
            attempts: Vec::new(),
            reject: None,
        }
    }
}

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        // The pending frame is still unacknowledged at this boundary.
        self.attempts.push(Attempt {
            pixels: checksum(frame),
            saved: saved(&self.state),
            at: Instant::now(),
        });
        if self.reject == Some(self.attempts.len()) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(())
    }
}

#[test]
fn connect_from_tools_closes_one_session_and_the_next_turn_starts_another() {
    for device in DEVICES {
        let root = tempfile::tempdir().unwrap();
        let mut panel = Panel::new(root.path());
        let kindle = device.is_kindle();
        let open = kindle.then_some(Select);
        let tools = if kindle { Up } else { Menu };
        let mut hidden = None;
        let keys = open
            .into_iter()
            .chain([Right, tools, Connect, Back])
            .chain(open)
            .chain([Right]);
        let state = panel.state.clone();
        let mut keys = keys.inspect(|key| {
            if *key == Connect {
                hidden = Some(saved(&state));
            }
        });
        run(device, root.path(), &mut panel, &mut keys).unwrap();
        assert_eq!(keys.next(), None);
        let end = Instant::now();
        let hidden = hidden.unwrap();
        assert_eq!((hidden.sessions, hidden.turns), (1, 1));
        let (first, next) = match device {
            Device::X4Pro | Device::X4Daily => ("2:1:0", "2:1:628"),
            Device::Waveshare => ("2:0:519", "2:1:0"),
            Device::Pw5 | Device::Pw6 => ("2:1:0", "2:2:0"),
        };
        assert_eq!(hidden.position.as_ref().unwrap().0, first);

        // Skip the initial Kindle shelf. The last two frames are the
        // reopened book and the next turn. Kindle returns via its shelf.
        let frames = &panel.attempts[usize::from(kindle)..];
        assert!(frames.len() >= 6 + usize::from(kindle));
        let resumed = &frames[frames.len() - 2];
        assert_ne!(frames[3].pixels, frames[2].pixels);
        assert_eq!(resumed.pixels, frames[1].pixels);
        assert_ne!(resumed.pixels, frames.last().unwrap().pixels);
        for frame in &frames[3..] {
            assert_eq!(
                frame.saved, hidden,
                "{device:?} changed state before acknowledgement"
            );
        }
        let final_save = saved(&state);
        assert_eq!(final_save.position.unwrap().0, next);
        assert_eq!((final_save.sessions, final_save.turns), (2, 2));
        // Both opens earned a turn even if the clock never advanced a whole
        // millisecond. Bound the second interval from the resumed page only.
        let additional = final_save.ms.checked_sub(hidden.ms).unwrap();
        assert!(u128::from(additional) <= (end - resumed.at).as_millis());
    }
}

#[test]
fn rejected_setup_stops_input_and_cancel_preserves_an_interior_save() {
    for device in DEVICES {
        let root = tempfile::tempdir().unwrap();
        let mut panel = Panel::new(root.path());
        let kindle = device.is_kindle();
        let mut store = if kindle {
            FileProgressStore::new(&panel.state)
        } else {
            FileProgressStore::on_fat(&panel.state)
        };
        let target = ReadingPosition {
            chapter: Some(1),
            byte_offset: 439,
        };
        store.save(BookId::from_key(BOOK).unwrap(), target).unwrap();
        let path = panel.state.join(format!("{BOOK}.position"));
        // An identical rewrite also fails this check, even on coarse filesystems.
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(946_684_800))
            .unwrap();
        let initial = saved(&panel.state);
        let open = kindle.then_some(Select);
        let page = usize::from(kindle);
        panel.reject = Some(page + 2);
        let mut keys = open.into_iter().chain([Connect, Back, Right]);
        let error = run(device, root.path(), &mut panel, &mut keys).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(keys.collect::<Vec<_>>(), [Back, Right]);
        let stopped = saved(&panel.state);
        let rejected = &panel.attempts[page + 1];
        assert_eq!(panel.attempts[page].saved, initial);
        assert_ne!(panel.attempts[page].pixels, rejected.pixels);
        assert_eq!(stopped, rejected.saved);
        check_no_turn(&panel.attempts[page], &stopped, rejected.at);

        panel.reject = None;
        let original = panel.attempts[page].pixels;
        panel.attempts.clear();
        let mut keys = open.into_iter().chain([Connect, Back]).chain(open);
        run(device, root.path(), &mut panel, &mut keys).unwrap();
        assert_eq!(keys.next(), None);
        let frames = &panel.attempts[page..];
        assert!(frames.len() >= 3 + page);
        assert_eq!(frames[0].saved, stopped);
        check_no_turn(&frames[0], &frames[1].saved, frames[1].at);
        assert_eq!(frames[0].pixels, original);
        assert_ne!(frames[1].pixels, original);
        let resumed = frames.last().unwrap();
        assert_eq!(resumed.pixels, original);
        for frame in &frames[2..] {
            assert_eq!(frame.saved, frames[1].saved);
        }
        check_no_turn(resumed, &saved(&panel.state), Instant::now());
        assert!(!path.with_extension("bak").exists());
        assert!(!path.with_extension("new").exists());
    }
}
