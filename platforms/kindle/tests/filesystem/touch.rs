use super::*;
use sinopia_core::touch::{
    Direction,
    Gesture::{Hold, Swipe, Tap},
};
use sinopia_kindle::{Event, PW5, PW6};
use sinopia_storage::library::marks;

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
