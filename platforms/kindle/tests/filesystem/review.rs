use super::*;
use sinopia_core::touch::{
    Direction,
    Gesture::{Hold, Swipe, Tap},
};
use sinopia_kindle::{
    Event::{Command, Sleep, Touch, Wake},
    PW5, PW6,
};
use std::{collections::BTreeMap, path::Path, time::SystemTime};

// Preserve both contents and modification times, including any staging files.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(snapshot(&path));
        } else {
            let modified = path.metadata().unwrap().modified().unwrap();
            files.insert(path.clone(), (fs::read(path).unwrap(), modified));
        }
    }
    files
}

#[test]
fn repeated_sync_info_keeps_the_exact_passage_and_accepts_the_next_gesture() {
    use Cause::{Close, Hidden, Open, Resume, Shown, Suspend, Turn};
    for profile in [PW5, PW6] {
        let dir = Directory::new();
        dir.books();
        let state = dir.state();
        let mut library = dir.open();
        let id = library.shelf().books()[0].id.unwrap();
        let other = library.shelf().books()[1].id.unwrap();
        let mut store = FileHost::new(&state);
        let saved = ReadingPosition {
            chapter: Some(1),
            byte_offset: 439,
        };
        store.save(id, saved).unwrap();
        fs::write(state.join(format!("{id}.bak")), "2:0:0").unwrap();
        let trace = observe(&mut library);
        let limits = Limits {
            frame_bytes: usize::from(profile.width).div_ceil(8) * usize::from(profile.height),
            ..Limits::embedded()
        };

        // The Sync info action and the Back row of a six-line report share
        // this tap target on both Paperwhite panels.
        let info = Touch(Tap(600, 1260));
        let current = Touch(Hold(600, 250));
        let mut checkpoint = None;
        let review = [Command(Menu), Command(Down), Command(Up)]
            .into_iter()
            .chain([Command(Down); 7])
            .chain([
                Command(Select),
                Command(Down),
                Touch(Swipe(Direction::Left)),
                Sleep,
                Command(Back),
                Touch(Tap(600, 400)),
                Wake,
                Command(Back),
                Touch(Hold(600, 430)),
                info,
                Command(Menu), // other book, no save
                current,
                info,
                Sleep,
                info,
                Wake,
                info, // wake, dismiss by touch
                Command(Select),
            ])
            .inspect(|_| {
                let now = snapshot(&state);
                assert_eq!(checkpoint.get_or_insert_with(|| now.clone()), &now);
            });
        let inputs = [Command(Select), Command(Back)]
            .into_iter()
            .chain(review)
            .chain([
                Touch(Swipe(Direction::Left)),
                Command(Back),
                current,
                info,
                Command(Back),
                Command(Select),
            ]);
        let mut panel = Panel::default();
        let last = library
            .run_inputs(profile, FONT, &limits, &mut panel, inputs)
            .unwrap()
            .unwrap();
        let turned = ReadingPosition {
            chapter: Some(2),
            byte_offset: 0,
        };
        assert_eq!(last, turned);
        let frames = &panel.frames;
        assert_eq!(frames.len(), 30);
        // Every move changes just the highlight. Returning to the same row,
        // dismissing an overlay and waking must reproduce the entire frame.
        assert!(frames[3] != frames[4] && frames[3] == frames[5] && frames[3] == frames[19]);
        assert!(frames[2] == frames[15] && frames[2] == frames[22]);
        assert!(frames[13] == frames[14] && frames[13] == frames[20] && frames[13] == frames[21]);
        assert!(frames[13] != frames[17] && frames[13] != frames[27]);
        assert!(frames[1] == frames[23] && frames[23] != frames[24] && frames[24] == frames[29]);
        let events = trace.borrow();
        assert_eq!(
            events.iter().map(|e| e.2).collect::<Vec<_>>(),
            [
                Open, Hidden, Suspend, Resume, Suspend, Resume, Shown, Turn, Hidden, Shown, Close,
            ]
        );
        assert!(events[..7].iter().all(|e| (e.0, e.1) == (id, saved)));
        assert!(events[7..].iter().all(|e| (e.0, e.1) == (id, turned)));
        assert_eq!(store.load(id).unwrap(), Some(turned));
        assert_eq!(store.load(other).unwrap(), None);
        assert_eq!(overview::counts(&dir).2, 1);
    }
}

#[test]
fn failed_focus_and_info_wake_stop_before_the_next_command_without_writes() {
    for profile in [PW5, PW6] {
        let dir = Directory::new();
        fs::write(dir.0.join("book.epub"), EPUB).unwrap();
        let mut library = dir.open();
        let id = library.shelf().selected().unwrap().id.unwrap();
        let saved = ReadingPosition {
            chapter: Some(1),
            byte_offset: 439,
        };
        FileHost::new(&dir.state()).save(id, saved).unwrap();
        let before = snapshot(&dir.state());
        let trace = observe(&mut library);
        let limits = Limits {
            frame_bytes: usize::from(profile.width).div_ceil(8) * usize::from(profile.height),
            ..Limits::embedded()
        };
        // Shelf, menu, seven focus moves, Sync info, then the wake repaint.
        for (fail_at, pending) in [(3, Down), (11, Select)] {
            let mut inputs = [Command(Menu)]
                .into_iter()
                .chain([Command(Down); 7])
                .chain([Command(Select), Sleep, Command(Back), Wake, Command(Select)]);
            let mut panel = Panel {
                fail_at,
                ..Panel::default()
            };
            assert!(matches!(
                library.run_inputs(profile, FONT, &limits, &mut panel, &mut inputs),
                Err(Error::Display(_))
            ));
            assert_eq!(inputs.next(), Some(Command(pending)));
            assert_eq!(panel.frames.len(), fail_at - 1);
            assert!(trace.borrow().is_empty());
            assert_eq!(snapshot(&dir.state()), before);
        }
        let shown = dir
            .open()
            .run(profile, FONT, &limits, &mut Panel::default(), [Select])
            .unwrap();
        assert_eq!(shown, Some(saved));
        assert_eq!(overview::counts(&dir).2, 0);
    }
}
