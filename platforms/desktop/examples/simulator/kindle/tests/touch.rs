use super::*;
use sinopia_core::touch::{
    Direction,
    Gesture::{Hold, Swipe, Tap},
};

// Each coordinate lies within the same control on both native profiles.
#[test]
fn turn_adjust_cancel_and_reopen_match_the_button_path() -> io::Result<()> {
    for (device, width, height, size) in PROFILES {
        let root = card();
        let state = root.path().join("Sinopia");
        let mut panel = Panel::new(width, height);
        let gestures = [
            Tap(600, 250), // open
            Tap(10, 800),  // boundary
            Swipe(Direction::Left),
            Tap(600, 800), // Aa
            Swipe(Direction::Right),
            Hold(900, 580),
            Tap(10, 800),   // gutter
            Tap(900, 580),  // size +1
            Tap(900, 705),  // Sans
            Tap(600, 1070), // Apply
            Tap(600, 800),
            Tap(300, 580),  // draft size -1
            Tap(600, 1200), // Cancel
            Tap(600, 1600), // shelf
            Tap(600, 250),
        ];
        run(
            device,
            root.path(),
            &mut panel,
            gestures.into_iter().map(Touch),
        )?;
        assert_eq!(panel.shown, 12);
        let id = BookId::from_key(&fs::read_to_string(state.join("recent.ids"))?).unwrap();
        assert_eq!(fs::read(state.join(format!("{id}.position")))?, b"2:1:0");
        assert_eq!(
            fs::read_to_string(state.join(format!("sizes/{id}.txt")))?,
            (size + 1).to_string()
        );
        assert_eq!(typography::load(&state, id, size + 1).font, 1);
        assert_eq!(turns(&state), 1);

        let reference = card();
        let mut buttons = Panel::new(width, height);
        let keys = [Select, Right, Menu, Right, Down, Right, Select];
        run(device, reference.path(), &mut buttons, keys.into_iter())?;
        assert!(panel.last == buttons.last, "{device:?} touch reflow");
        let keys = [
            Touch(Tap(600, 250)),
            Touch(Swipe(Direction::Right)),
            Touch(Tap(1100, 800)),
        ];
        run(device, root.path(), &mut panel, keys.into_iter())?;
        assert!(panel.last == buttons.last, "{device:?} touch round trip");
        assert_eq!(turns(&state), 3);
    }
    Ok(())
}

#[test]
fn rejected_touch_refresh_stops_input_before_saving() -> io::Result<()> {
    for (device, width, height, _) in PROFILES {
        for failed in [3, 6] {
            let root = card();
            let state = root.path().join("Sinopia");
            let mut panel = Panel::new(width, height);
            panel.fail_at = Some(failed);
            let gestures = [
                Tap(600, 250),
                Tap(1100, 800),
                Tap(600, 800),
                Tap(900, 580),
                Tap(600, 1070),
                Tap(600, 1600),
            ];
            let mut keys = gestures.into_iter().map(Touch);
            let error = run(device, root.path(), &mut panel, &mut keys).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
            assert_eq!(keys.next(), Some(Touch(gestures[failed - 1])));
            assert!(!state.join("sizes").exists());
            let id = fs::read_to_string(state.join("recent.ids"))?;
            let position = state.join(format!("{id}.position"));
            if failed == 3 {
                assert!(!position.exists());
                assert_eq!(turns(&state), 0);
            } else {
                assert_eq!(fs::read(position)?, b"2:1:0");
                assert_eq!(turns(&state), 1);
            }
        }
    }
    Ok(())
}
