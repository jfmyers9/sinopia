use super::{Device, Key::*, POSITION, Panel, card, fs, io, run, turns};
use sinopia_core::touch::{
    Direction::{Left, Right, Up},
    Gesture::{Hold, Swipe, Tap},
};

// Centers of the two panels, and the first turn of The Tide Clock.
const PROFILES: [(Device, u16, u16, &str); 2] = [
    (Device::X4Pro, 240, 400, "2:1:0"),
    (Device::Waveshare, 400, 240, "2:0:519"),
];

#[test]
fn turn_cancel_apply_and_restore_the_same_passage() {
    for (device, x, y, expected) in PROFILES {
        let root = card();
        let state = root.path().join("Sinopia");
        let position = state.join(POSITION);
        let mut panel = Panel::new(device);
        let keys = [
            Tap(2 * x - 1, y),
            Tap(x, y), // Aa
            Swipe(Left),
            Tap(2 * x - 1, y),
            Hold(x, y),
            Tap(x - 80, y - 96), // smaller
            Tap(x, y + 144),     // cancel
            Tap(x, y),
            Tap(x + 80, y - 96), // larger
            Tap(x, y + 96),      // apply
        ];
        run(device, root.path(), &mut panel, keys.into_iter().map(Touch)).unwrap();
        assert_eq!(panel.frames.len(), 8);
        assert_eq!(panel.frames[4], panel.frames[1]);
        assert_eq!(panel.frames[5], panel.frames[2]);
        assert_ne!(panel.frames[7], panel.frames[1]);
        assert_eq!(fs::read_to_string(&position).unwrap(), expected);
        assert!(!position.with_extension("bak").exists());
        assert_eq!(
            fs::read_to_string(state.join("sizes/9ad7e5a436520384.txt")).unwrap(),
            "25"
        );
        assert_eq!(turns(&state), 1);

        let mut resumed = Panel::new(device);
        run(
            device,
            root.path(),
            &mut resumed,
            [Touch(Swipe(Right)), Touch(Swipe(Left))].into_iter(),
        )
        .unwrap();
        assert_eq!(resumed.frames.len(), 3);
        assert_eq!(resumed.frames[0], panel.frames[7]);
        assert_eq!(turns(&state), 3);
    }
}

#[test]
fn rejected_touch_turn_and_reflow_do_not_publish_unseen_changes() {
    for (device, x, y, expected) in PROFILES {
        let root = card();
        let state = root.path().join("Sinopia");
        let position = state.join(POSITION);
        for (after, keys) in [
            (2, vec![Swipe(Left), Swipe(Left)]),
            (3, vec![Tap(x, y), Tap(x + 80, y - 96), Tap(x, y + 96)]),
        ] {
            let mut panel = Panel::new(device);
            panel.fail_at = Some(after);
            let keys = keys.into_iter().map(Touch).chain(std::iter::once_with(|| {
                panic!("read input after rejected frame")
            }));
            assert_eq!(
                run(device, root.path(), &mut panel, keys)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::Interrupted
            );
            assert_eq!(panel.frames.len(), after);
            assert_eq!(fs::read_to_string(&position).unwrap(), expected);
            assert!(!position.with_extension("bak").exists());
            assert!(!state.join("sizes").exists());
            assert!(!state.join("typography").exists());
            assert_eq!(turns(&state), 1);
        }
    }
}

#[test]
fn tools_shelf_and_actions_consume_gestures_without_turns() {
    use sinopia_core::Publication;
    use sinopia_storage::library::marks;

    for (device, x, y, _) in PROFILES {
        let root = card();
        let state = root.path().join("Sinopia");
        let mut panel = Panel::new(device);
        let unit = if device == Device::X4Pro { 24 } else { 20 };
        let keys = [
            Touch(Tap(x, 20)),         // Tools
            Touch(Tap(2 * x - 1, 20)), // outside the panel
            Back,
            Touch(Tap(x, 2 * y - 1)),    // Library
            Touch(Tap(2 * x - 1, y)),    // outside any row
            Touch(Hold(x, 90)),          // first book's actions
            Touch(Tap(20, 90)),          // book visible behind the modal
            Touch(Swipe(Up)),            // focus the second action
            Touch(Tap(x, y - 7 * unit)), // tap the first action directly
            Touch(Tap(x, 90)),           // resume
        ];
        run(device, root.path(), &mut panel, keys.into_iter()).unwrap();
        assert_eq!(panel.frames.len(), 8);
        assert_ne!(panel.frames[0], panel.frames[1]);
        assert_eq!(panel.frames[0], panel.frames[2]);
        assert_ne!(panel.frames[4], panel.frames[5]);
        assert_ne!(panel.frames[3], panel.frames[6]);
        assert_eq!(panel.frames[0], panel.frames[7]);
        let id = Publication::open(super::EPUB).unwrap().book_id();
        let flags = marks::load(&state, id).unwrap();
        assert!(flags.favourite && !flags.finished);
        assert!(!state.join(POSITION).exists());
        assert_eq!(turns(&state), 0);
    }
}
