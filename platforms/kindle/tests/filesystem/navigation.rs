use super::*;
use sinopia_core::touch::{Direction, Gesture};
use sinopia_kindle::{
    Event::{Command, Touch},
    PW5, PW6,
};

#[test]
fn return_and_reopen_publish_only_acknowledged_surfaces() {
    use Cause::{Close, Hidden, Open, Shown, Turn};

    for (profile, open, turn, shelf) in [
        (PW5, Command(Select), Command(Right), Command(Back)),
        (
            PW6,
            Touch(Gesture::Tap(600, 430)),
            Touch(Gesture::Swipe(Direction::Left)),
            Touch(Gesture::Tap(600, 1600)),
        ),
    ] {
        let limits = Limits {
            frame_bytes: usize::from(profile.width).div_ceil(8) * usize::from(profile.height),
            ..Limits::embedded()
        };
        // Shelf, focus, open, turn, shelf, reopen, shelf. Back from the root
        // shelf exits even though the reading statistics session is still live.
        for (fail_at, causes) in [
            (5, &[Open, Turn, Close][..]),
            (6, &[Open, Turn, Hidden, Close][..]),
            (0, &[Open, Turn, Hidden, Shown, Hidden, Close][..]),
        ] {
            let dir = Directory::new();
            dir.books();
            let mut library = dir.open();
            let id = library.shelf().books()[1].id.unwrap();
            let trace = observe(&mut library);
            let mut panel = Panel {
                fail_at,
                ..Panel::default()
            };
            let mut inputs = [
                Command(Down),
                open,
                turn,
                shelf,
                open,
                shelf,
                Command(Back),
                turn,
            ]
            .into_iter();
            let result = library.run_inputs(profile, FONT, &limits, &mut panel, &mut inputs);
            let anchor = ReadingPosition {
                chapter: Some(1),
                byte_offset: 0,
            };
            if fail_at == 0 {
                assert_eq!(result.unwrap(), Some(anchor));
                assert_eq!(inputs.next(), Some(turn));
                assert_eq!(panel.frames.len(), 7);
                assert!(panel.frames[3] == panel.frames[5]);
                assert!(panel.frames[4] == panel.frames[6]);
            } else {
                assert!(matches!(result, Err(Error::Display(_))));
                assert_eq!(panel.frames.len(), fail_at - 1);
                assert_eq!(inputs.next(), Some(if fail_at == 5 { open } else { shelf }));
            }
            assert_eq!(library.shelf().focus(), 1);
            assert_eq!(FileHost::new(&dir.state()).load(id).unwrap(), Some(anchor));
            let events = trace.borrow();
            assert_eq!(events.iter().map(|e| e.2).collect::<Vec<_>>(), causes);
            assert!(events[1..].iter().all(|e| e.0 == id && e.1 == anchor));
        }
    }
}

#[test]
fn same_row_must_still_match_the_book_after_returning_to_the_shelf() {
    let dir = Directory::new();
    dir.books();
    let mut library = dir.open();
    let [(first, source), (second, target)] = [0, 1].map(|i| {
        let row = &library.shelf().books()[i];
        (row.id.unwrap(), row.locations[0].clone())
    });
    let trace = observe(&mut library);
    let mut panel = Panel::default();
    let mut commands = [Down, Select, Right, Back]
        .into_iter()
        .chain(std::iter::once_with(|| {
            // Replace the publication just before reopening the focused row.
            fs::copy(source, target).unwrap();
            Select
        }))
        .chain([Back, Right]);
    let last = library
        .run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut panel,
            &mut commands,
        )
        .unwrap()
        .unwrap();
    assert_eq!(commands.next(), Some(Right));
    assert_eq!(library.shelf().focus(), 1);
    assert_eq!(panel.frames.len(), 6);
    assert!(panel.frames[4] != panel.frames[5]); // Open error on the shelf.
    let store = FileHost::new(&dir.state());
    assert_eq!(store.load(first).unwrap(), None);
    assert_eq!(store.load(second).unwrap(), Some(last));
    assert_eq!(
        trace.borrow().iter().map(|e| e.2).collect::<Vec<_>>(),
        [Cause::Open, Cause::Turn, Cause::Hidden, Cause::Close]
    );
}
