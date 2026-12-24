use super::*;
use sinopia_core::{
    Publication, TextReader, TextStyle,
    touch::{
        Direction,
        Gesture::{Swipe, Tap},
    },
};
use sinopia_kindle::{
    Event::{Command, Sleep, Touch, Wake},
    PW5, PW6,
};

const TURNS: usize = 100;
const CYCLES: usize = 10;

// Retain only the last acknowledged page and the rejected attempt.
#[derive(Default)]
struct RunPanel {
    shown: usize,
    last: Vec<u8>,
    rejected: Vec<u8>,
}

impl Display for RunPanel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        // Shelf, open and all consecutive turns precede the wake repaints.
        let after_turns = 2 + TURNS;
        if self.shown == after_turns + CYCLES {
            self.rejected.extend_from_slice(frame.pixels());
            return Err(io::Error::other("turn rejected"));
        }
        assert_eq!(
            self.last == frame.pixels(),
            self.shown >= after_turns,
            "frame {}",
            self.shown
        );
        self.last.clear();
        self.last.extend_from_slice(frame.pixels());
        self.shown += 1;
        Ok(())
    }
}

#[test]
fn consecutive_buttons_and_gestures_resume_before_the_rejected_turn() {
    use Cause::{Close, Open, Resume, Suspend, Turn};
    let source = lighthouse_log(1_200);
    for profile in [PW5, PW6] {
        let dir = Directory::new();
        fs::write(dir.0.join("log.epub"), &source).unwrap();
        let limits = Limits {
            frame_bytes: usize::from(profile.width).div_ceil(8) * usize::from(profile.height),
            ..Limits::embedded()
        };
        let mut library = dir.open();
        let id = library.shelf().selected().unwrap().id.unwrap();
        let store = FileHost::new(&dir.state());
        let trace = observe(&mut library);

        // Drive the core directly as a reference. An increasing anchor alone
        // wouldn't catch a single press that advances by two pages.
        let mut reader = TextReader::from_publication(
            Publication::with_limits(&source[..], limits.epub)
                .unwrap()
                .into(),
            0,
            FONT,
            &limits.frame(profile.width, profile.height).unwrap(),
            TextStyle::new(profile.font_size),
        )
        .unwrap();
        let mut expected = vec![(id, reader.position(), Open)];
        for _ in 0..TURNS {
            assert!(reader.try_turn(Input::Next).unwrap());
            expected.push((id, reader.position(), Turn));
        }
        let saved = reader.position();
        assert_eq!(saved.chapter, Some(0));
        assert!(saved.byte_offset > 64 * 1024);
        let check_save = |i: usize| {
            assert_eq!(store.load(id).unwrap(), Some(expected[i].1), "turn {i}");
            assert_eq!(overview::counts(&dir).2, i as u64);
        };
        let mut inputs = std::iter::once(Command(Select))
            .chain((0..TURNS).map(|i| {
                // The adapter must publish before asking for another input.
                if i > 0 {
                    check_save(i);
                }
                match i {
                    0..50 => Command(Right),
                    _ if i % 2 == 0 => Touch(Tap(1100, 800)),
                    _ => Touch(Swipe(Direction::Left)),
                }
            }))
            .chain((0..CYCLES).flat_map(|_| {
                check_save(TURNS);
                [Sleep, Command(Right), Touch(Tap(1100, 800)), Wake]
            }))
            .chain([Command(Right), Command(Left)]);
        let mut panel = RunPanel::default();
        assert!(matches!(
            library.run_inputs(profile, FONT, &limits, &mut panel, &mut inputs),
            Err(Error::Display(_))
        ));
        assert_eq!(inputs.next(), Some(Command(Left)));
        drop(library);
        for _ in 0..CYCLES {
            expected.extend([(id, saved, Suspend), (id, saved, Resume)]);
        }
        expected.push((id, saved, Close));
        assert_eq!(*trace.borrow(), expected);
        assert_eq!(store.load(id).unwrap(), Some(saved));
        let (books, sessions, turns, elapsed) = overview::counts(&dir);
        assert_eq!((books, sessions, turns), (1, 1, TURNS as u64));
        assert!(panel.rejected != panel.last);

        // A new library must reproduce the accepted page first. The next
        // fresh gesture should retry exactly the previously rejected page.
        let mut fresh = dir.open();
        let trace = observe(&mut fresh);
        let mut retry = Panel::default();
        let keys = [Touch(Tap(600, 250)), Touch(Swipe(Direction::Left))];
        let shown = fresh
            .run_inputs(profile, FONT, &limits, &mut retry, keys)
            .unwrap();
        assert!(reader.try_turn(Input::Next).unwrap());
        let next = reader.position();
        assert_eq!(shown, Some(next));
        assert_eq!(retry.frames.len(), 3);
        assert!(retry.frames[1] == panel.last && retry.frames[2] == panel.rejected);
        assert_eq!(
            *trace.borrow(),
            [(id, saved, Open), (id, next, Turn), (id, next, Close)]
        );
        assert_eq!(store.load(id).unwrap(), Some(next));
        let (books, sessions, turns, total) = overview::counts(&dir);
        assert_eq!((books, sessions, turns), (1, 2, TURNS as u64 + 1));
        assert!(total >= elapsed);
    }
}
