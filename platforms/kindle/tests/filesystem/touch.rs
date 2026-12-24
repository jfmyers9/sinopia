use super::*;
use sinopia_core::touch::{
    Direction,
    Gesture::{Hold, Swipe, Tap},
};
use sinopia_kindle::{Event, PW5, PW6};
use sinopia_storage::library::marks;

// Reuse the verifier's multi-page chapter so returning to the beginning
// of the same chapter cannot satisfy an interior passage check.
fn lighthouse_log() -> Vec<u8> {
    let fixture = Directory::new();
    let book = fixture.0.join("log.epub");
    assert!(
        Command::new("python3")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "-B",
                "-c",
                "import sys, verify; verify.long_book(sys.argv[1])"
            ])
            .arg(&book)
            .status()
            .unwrap()
            .success()
    );
    fs::read(book).unwrap()
}

#[test]
fn touch_wake_and_cold_resume_keep_only_the_acknowledged_page() {
    use Cause::{Close, Hidden, Open, Reflow, Resume, Shown, Suspend, Turn};
    use Event::{Sleep, Touch, Wake};

    let source = lighthouse_log();
    let rows = [Touch(Tap(600, 250)), Touch(Tap(600, 430))];
    let apply = Touch(Tap(600, 1070));
    let shelf = Touch(Tap(600, 1600));
    let previous = Touch(Swipe(Direction::Right));
    for profile in [PW5, PW6] {
        let limits = Limits {
            frame_bytes: usize::from(profile.width).div_ceil(8) * usize::from(profile.height),
            ..Limits::embedded()
        };
        // Reject Apply, the shelf wake repaint, or the next page turn.
        for fail_at in [7, 9, 11] {
            let dir = Directory::new();
            let log = dir.0.join("log.epub");
            fs::write(&log, &source).unwrap();
            fs::write(dir.0.join("story.epub"), EPUB).unwrap();
            let mut library = dir.open();
            let books = library.shelf().books();
            let row = books
                .iter()
                .position(|b| b.locations.contains(&log))
                .unwrap();
            let id = books[row].id.unwrap();
            let other = books[1 - row].id.unwrap();
            let open = rows[row];
            let trace = observe(&mut library);
            let mut panel = Panel {
                fail_at,
                ..Panel::default()
            };
            // Repeat the same tap on either side of each wake. Only the
            // first fresh tap may apply the draft or reopen the book.
            let mut inputs = [
                open,
                Touch(Swipe(Direction::Left)),
                Touch(Tap(600, 800)),
                Touch(Tap(900, 580)), // Aa, +1
                Sleep,
                Touch(Tap(600, 1200)),
                apply,
                Wake,
                apply,
                shelf,
                Sleep,
                rows[1 - row],
                Touch(Hold(600, 430)),
                open,
                Wake,
                open,
                Touch(Tap(1100, 800)),
                previous,
            ]
            .into_iter();
            assert!(matches!(
                library.run_inputs(profile, FONT, &limits, &mut panel, &mut inputs),
                Err(Error::Display(_))
            ));
            drop(library);
            let frames = &panel.frames;
            assert_eq!(frames.len(), fail_at - 1);
            assert!(frames[4] == frames[5]); // exact draft after wake
            let mut causes = vec![Open, Turn, Hidden, Suspend, Resume];
            let (pending, expected) = if fail_at == 7 {
                (shelf, &frames[2])
            } else {
                assert!(frames[2] != frames[6]);
                causes.extend([Reflow, Shown, Hidden, Suspend]);
                if fail_at == 9 {
                    (open, &frames[6])
                } else {
                    assert!(frames[7] == frames[8] && frames[6] == frames[9]);
                    causes.extend([Resume, Shown]);
                    (previous, &frames[6])
                }
            };
            causes.push(Close);
            assert_eq!(inputs.next(), Some(pending));
            let events = trace.borrow();
            assert_eq!(events.iter().map(|e| e.2).collect::<Vec<_>>(), causes);
            let anchor = events[1].1;
            assert_eq!(anchor.chapter, Some(0));
            assert!(anchor.byte_offset > 0);
            assert!(events[1..].iter().all(|e| e.0 == id && e.1 == anchor));
            let store = FileHost::new(&dir.state());
            assert_eq!(store.load(other).unwrap(), None);
            assert_eq!(store.load(id).unwrap(), Some(anchor));
            assert_eq!(
                store.load_size(id).unwrap(),
                (fail_at > 7).then_some(profile.font_size + 1)
            );
            assert_eq!(overview::counts(&dir).2, 1);

            let mut fresh = dir.open();
            assert_eq!(fresh.shelf().selected().unwrap().id, Some(id));
            let mut reboot = Panel::default();
            let shown = fresh
                .run_inputs(profile, FONT, &limits, &mut reboot, [rows[0]])
                .unwrap();
            assert_eq!(shown, Some(anchor));
            assert!(reboot.frames[1] == *expected);
            assert_eq!(overview::counts(&dir).2, 1);
        }
    }
}

#[test]
fn target_visible_rows_and_isolate_actions_and_tools_from_reading() {
    for profile in [PW5, PW6] {
        let dir = Directory::new();
        dir.books();
        let state = dir.state();
        let mut library = dir.open();
        let first = library.shelf().books()[0].id.unwrap();
        let second = library.shelf().books()[1].id.unwrap();
        let trace = observe(&mut library);
        let limits = Limits {
            frame_bytes: usize::from(profile.width).div_ceil(8) * usize::from(profile.height),
            ..Limits::embedded()
        };
        let mut panel = Panel::default();
        let gestures = [
            Tap(600, 630), // empty row
            Hold(10, 250), // gutter
            Swipe(Direction::Up),
            Swipe(Direction::Left), // boundary
            Swipe(Direction::Down),
            Hold(600, 430), // second book without a focus-only frame
            Swipe(Direction::Right),
            Tap(600, 250),  // above the action rows, over the first book
            Tap(600, 400),  // favourite
            Hold(600, 250), // first book
            Tap(600, 1390), // Back
        ];
        let last = library
            .run_inputs(
                profile,
                FONT,
                &limits,
                &mut panel,
                gestures.map(Event::Touch),
            )
            .unwrap();
        assert!(last.is_none());
        assert_eq!(panel.frames.len(), 7);
        assert!(panel.frames[0] != panel.frames[1] && panel.frames[0] == panel.frames[2]);
        assert!(trace.borrow().is_empty());
        assert!(!state.join("recent.ids").exists());
        assert!(!marks::load(&state, first).unwrap().favourite);
        assert!(marks::load(&state, second).unwrap().favourite);
        assert_eq!(library.shelf().focus(), 0);

        let mut panel = Panel::default();
        let inputs = [
            Event::Touch(Tap(600, 430)),
            Event::Touch(Tap(1100, 800)),
            Event::Touch(Tap(600, 100)), // Tools
            Event::Touch(Tap(5, 800)),   // outside the panel
            Event::Command(Back),
            Event::Touch(Tap(600, 1600)), // shelf
            Event::Touch(Hold(600, 250)),
            Event::Touch(Tap(600, 1390)),
            Event::Touch(Tap(600, 430)),
        ];
        let anchor = library
            .run_inputs(profile, FONT, &limits, &mut panel, inputs)
            .unwrap()
            .unwrap();
        assert_eq!(panel.frames.len(), 9);
        assert!(panel.frames[2] != panel.frames[3]);
        assert!(panel.frames[2] == panel.frames[4] && panel.frames[2] == panel.frames[8]);
        let events = trace.borrow();
        assert_eq!(
            events.iter().map(|e| e.2).collect::<Vec<_>>(),
            [
                Cause::Open,
                Cause::Turn,
                Cause::Hidden,
                Cause::Shown,
                Cause::Hidden,
                Cause::Shown,
                Cause::Close
            ]
        );
        assert!(events.iter().all(|e| e.0 == second));
        assert!(events[1..].iter().all(|e| e.1 == anchor));
        assert_eq!(FileHost::new(&state).load(second).unwrap(), Some(anchor));
        assert_eq!(FileHost::new(&state).load(first).unwrap(), None);
    }
}
