use super::*;
use sinopia_storage::library::marks::{self, Marks};

#[test]
fn sync_info_on_the_second_row_distinguishes_missing_and_damaged_saves_without_repairs() {
    use sinopia_kindle::{PW5, PW6};

    for profile in [PW5, PW6] {
        let dir = Directory::new();
        dir.books();
        let state = dir.state();
        let mut library = dir.open();
        let first = library.shelf().books()[0].id.unwrap();
        let second = library.shelf().books()[1].id.unwrap();
        let path = state.join(format!("{second}.position"));
        let limits = Limits {
            frame_bytes: usize::from(profile.width).div_ceil(8) * usize::from(profile.height),
            ..Limits::embedded()
        };

        let info = [Down, Menu, Down, Down, Down, Down, Down, Down, Down, Select];
        let trace = observe(&mut library);
        let mut panel = Panel::default();
        // Leave a real reading session hidden while inspecting the other book.
        let keys = [Select, Right, Back]
            .into_iter()
            .chain(info)
            .chain([Left, Right, Up, Down, Menu, Back, Select]);
        let anchor = library
            .run(profile, FONT, &limits, &mut panel, keys)
            .unwrap()
            .unwrap();
        let events = trace.borrow();
        assert_eq!(
            events.iter().map(|e| e.2).collect::<Vec<_>>(),
            [Cause::Open, Cause::Turn, Cause::Hidden, Cause::Close]
        );
        assert!(events.iter().all(|e| e.0 == first));
        assert!(events[1..].iter().all(|e| e.1 == anchor));
        assert_eq!(library.shelf().selected().unwrap().id, Some(second));
        assert!(!path.exists());
        let shelf = panel.frames.pop().unwrap();
        let missing = panel.frames.pop().unwrap();
        assert!(shelf == panel.frames[4] && missing != shelf);

        // Restart with an unreadable record. Select dismisses the panel, Back
        // exits the shelf, and the trailing Select must never open the book.
        let recent = fs::read(state.join("recent.ids")).unwrap();
        fs::write(&path, b"damaged").unwrap();
        let mut restarted = dir.open();
        let trace = observe(&mut restarted);
        let mut panel = Panel::default();
        let keys = info.into_iter().chain([Select, Back, Select]);
        assert_eq!(
            restarted
                .run(profile, FONT, &limits, &mut panel, keys)
                .unwrap(),
            None
        );
        assert!(trace.borrow().is_empty());
        assert_eq!(restarted.shelf().selected().unwrap().id, Some(second));
        assert!(panel.frames.pop().unwrap() == shelf);
        let damaged = panel.frames.pop().unwrap();
        assert!(damaged != missing && damaged != shelf);
        assert_eq!(fs::read(&path).unwrap(), b"damaged");
        assert_eq!(fs::read(state.join("recent.ids")).unwrap(), recent);
        assert_eq!(FileHost::new(&state).load(first).unwrap(), Some(anchor));
    }
}

#[test]
fn actions_on_another_book_leave_the_reader_hidden_and_recents_unchanged() {
    let dir = Directory::new();
    dir.books();
    let state = dir.state();
    let mut library = dir.open();
    let first = library.shelf().books()[0].id.unwrap();
    let second = library.shelf().books()[1].id.unwrap();
    let trace = observe(&mut library);
    let mut panel = Panel::default();
    let keys = [
        Select,
        Right,
        Menu,
        Right,
        Select,
        Back, // Read and hide the first book.
        Down,
        Menu,
        Up,
        Left,
        Turn(Input::Previous),
        Select, // Favourite the second.
        Menu,
        Down,
        Select, // Also mark it finished.
        Menu,
        Down,
        Down,
        Select,
        Back, // Statistics and dismissal.
        Menu,
        Menu,
        Back, // Cancel actions, then exit the shelf.
    ];
    let anchor = library
        .run(PROFILE, FONT, &Limits::embedded(), &mut panel, keys)
        .unwrap()
        .unwrap();
    let events = trace.borrow();
    assert!(events.iter().all(|e| e.0 == first));
    assert_eq!(
        events.iter().map(|e| e.2).collect::<Vec<_>>(),
        [
            Cause::Open,
            Cause::Turn,
            Cause::Hidden,
            Cause::Reflow,
            Cause::Shown,
            Cause::Hidden,
            Cause::Close,
        ]
    );
    assert_eq!(library.shelf().selected().unwrap().id, Some(second));
    assert_eq!(marks::load(&state, first).unwrap(), Marks::default());
    assert_eq!(
        marks::load(&state, second).unwrap(),
        Marks {
            favourite: true,
            finished: true
        }
    );
    let host = FileHost::new(&state);
    assert_eq!(host.load(first).unwrap(), Some(anchor));
    assert_eq!(host.load_size(first).unwrap(), Some(PROFILE.font_size + 1));
    assert_eq!(host.load(second).unwrap(), None);
    assert_eq!(host.load_size(second).unwrap(), None);
    // Initial shelf, six reader frames, then moving focus to the second row.
    let frames = &panel.frames;
    assert_eq!(frames.len(), 20);
    assert!(frames[7] != frames[9] && frames[9] != frames[12]);
    assert!(frames[16] != frames[12] && frames[17] == frames[12] && frames[19] == frames[12]);

    // Recents promote only the book that reached the reading display.
    let mut reopened = dir.open();
    assert_eq!(reopened.shelf().selected().unwrap().id, Some(first));
    let trace = observe(&mut reopened);
    let mut after = Panel::default();
    let result = reopened
        .run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut after,
            [Down, Menu, Select, Menu, Down, Select, Back],
        )
        .unwrap();
    assert_eq!(result, None);
    assert!(trace.borrow().is_empty());
    assert!(after.frames[1] == frames[12]); // Both marks restored.
    assert!(after.frames[3] != frames[9] && after.frames[3] != frames[7]); // Finished alone.
    assert!(after.frames[6] == frames[7]);
    assert_eq!(marks::load(&state, second).unwrap(), Marks::default());
    assert_eq!(dir.open().shelf().selected().unwrap().id, Some(first));
}

#[test]
fn crossing_windows_refreshes_marks_for_copies_and_restores_the_saved_label() {
    let dir = Directory::new();
    for i in 0..6 {
        fs::write(dir.0.join(format!("{i}.epub")), EPUB).unwrap();
    }
    // Each five-file window groups identical copies into one row.
    let mut library = dir.open();
    let id = library.shelf().selected().unwrap().id.unwrap();
    let anchor = ReadingPosition {
        chapter: Some(1),
        byte_offset: 0,
    };
    let mut host = FileHost::new(&dir.state());
    host.save(id, anchor).unwrap();
    let trace = observe(&mut library);
    let mut panel = Panel::default();
    library
        .run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut panel,
            [Down, Up, Menu, Select, Down, Menu, Select, Up, Back],
        )
        .unwrap();
    assert_eq!(library.shelf().page_number(), 1);
    let frames = panel.frames;
    assert_eq!(frames.len(), 9);
    assert!(frames[1] != frames[5]); // Second window reflects first toggle.
    assert!(frames[1] == frames[7] && frames[0] == frames[8]);
    assert_eq!(host.load(id).unwrap(), Some(anchor));
    assert!(trace.borrow().is_empty());
    assert!(!dir.state().join("recent.ids").exists());
}

#[test]
fn empty_or_unavailable_actions_never_open_a_book() {
    let dir = Directory::new();
    let mut panel = Panel::default();
    dir.open()
        .run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut panel,
            [Menu, Select, Back],
        )
        .unwrap();
    assert_eq!(panel.frames.len(), 1);
    fs::write(dir.0.join("book.epub"), EPUB).unwrap();
    fs::write(dir.state(), b"blocked").unwrap();
    let mut library = dir.open();
    let trace = observe(&mut library);
    let mut panel = Panel::default();
    library
        .run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut panel,
            [Menu, Select, Back, Back],
        )
        .unwrap();
    assert_eq!(panel.frames.len(), 4);
    assert!(panel.frames[1] != panel.frames[2]);
    assert!(panel.frames[0] == panel.frames[3]);
    assert!(trace.borrow().is_empty());
    assert_eq!(fs::read(dir.state()).unwrap(), b"blocked");
}

#[test]
fn failed_menu_presentation_does_not_consume_select_or_leave_a_pending_toggle() {
    let dir = Directory::new();
    fs::write(dir.0.join("book.epub"), EPUB).unwrap();
    let mut library = dir.open();
    let id = library.shelf().selected().unwrap().id.unwrap();
    let trace = observe(&mut library);
    let mut input = [Menu, Select].into_iter();
    let mut failed = Panel {
        fail_at: 2,
        ..Panel::default()
    };
    let result = library.run(PROFILE, FONT, &Limits::embedded(), &mut failed, &mut input);
    assert!(matches!(result, Err(Error::Display(_))));
    assert_eq!(input.next(), Some(Select));
    let mut next = Panel::default();
    library
        .run(PROFILE, FONT, &Limits::embedded(), &mut next, [Back])
        .unwrap();
    assert!(next.frames == failed.frames);
    assert_eq!(marks::load(&dir.state(), id).unwrap(), Marks::default());
    assert!(trace.borrow().is_empty());
}
