use super::*;
use sinopia_core::touch::{
    Direction,
    Gesture::{Hold, Swipe, Tap},
};
use sinopia_kindle::{Event, PW5, PW6};
use sinopia_storage::library::marks;

#[test]
fn touch_wake_and_cold_resume_keep_only_the_acknowledged_page() {
    use Cause::{Close, Hidden, Open, Reflow, Resume, Shown, Suspend, Turn};
    use Event::{Sleep, Touch, Wake};

    let source = lighthouse_log(40);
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

fn paperwhite(dir: &Directory) -> (Library, Limits) {
    let mut lib = dir.open();
    lib.enable_touch_ui();
    let limits = Limits {
        format: sinopia_core::PixelFormat::Gray8,
        frame_bytes: 1236 * 1648,
        ..Limits::embedded()
    };
    (lib, limits)
}

#[test]
fn contents_jumps_and_returns_save_only_displayed_anchors() {
    use Event::{Command, Touch};
    let dir = Directory::new();
    fs::write(dir.0.join("a.epub"), EPUB).unwrap();
    for fail_at in [4, 0] {
        let (mut lib, limits) = paperwhite(&dir);
        let trace = observe(&mut lib);
        let id = lib.shelf().selected().unwrap().id.unwrap();
        let mut panel = Panel {
            fail_at,
            ..Panel::default()
        };
        let result = lib.run_inputs(
            PW5,
            FONT,
            &limits,
            &mut panel,
            [
                Touch(Tap(600, 250)),
                Touch(Tap(100, 1590)),
                Touch(Tap(600, 824)),
                Command(Back),
            ],
        );
        let history = trace.borrow();
        let causes = history.iter().map(|e| e.2).collect::<Vec<_>>();
        let saved = FileHost::new(&dir.state()).load(id).unwrap();
        if fail_at == 4 {
            assert!(matches!(result, Err(Error::Display(_))));
            assert_eq!(saved, None);
            assert_eq!(causes, [Cause::Open, Cause::Hidden, Cause::Close]);
        } else {
            assert_eq!(result.unwrap(), Some(history[0].1));
            assert_eq!(
                causes,
                [
                    Cause::Open,
                    Cause::Hidden,
                    Cause::Jump,
                    Cause::Shown,
                    Cause::Jump,
                    Cause::Close
                ]
            );
            assert_eq!(history[2].1.chapter, Some(1));
            assert_eq!(saved, Some(history[0].1));
            assert!(panel.frames[1] == panel.frames[4]);
        }
    }
}

#[test]
fn two_word_selection_survives_restart_and_does_not_count_as_a_turn() {
    use Event::{Command, Touch};
    let dir = Directory::new();
    fs::write(dir.0.join("a.epub"), EPUB).unwrap();
    let (mut lib, limits) = paperwhite(&dir);
    let trace = observe(&mut lib);
    let id = lib.shelf().selected().unwrap().id.unwrap();
    let mut panel = Panel::default();
    let open = Touch(Tap(610, 600));
    lib.run_inputs(
        PW5,
        FONT,
        &limits,
        &mut panel,
        [
            open,
            Touch(Tap(1020, 1590)),
            Touch(Tap(502, 151)),
            Touch(Tap(296, 151)),
            Touch(Tap(1040, 1590)),
            Command(Back),
            Command(Back),
        ],
    )
    .unwrap();
    let marks = sinopia_device::annotations::Marks::load(&dir.state(), id).unwrap();
    let m = &marks.entries()[0];
    assert!(m.end.unwrap() > m.start.byte_offset);
    assert!(
        m.excerpt.contains("morning") && m.excerpt.contains(' '),
        "{}",
        m.excerpt
    );
    assert_eq!(
        trace.borrow().iter().map(|e| e.2).collect::<Vec<_>>(),
        [
            Cause::Open,
            Cause::Hidden,
            Cause::Shown,
            Cause::Hidden,
            Cause::Close
        ]
    );
    assert_eq!(FileHost::new(&dir.state()).load(id).unwrap(), None);
    assert!(panel.frames[1] != panel.frames[5]);
    let mut reopened = Panel::default();
    paperwhite(&dir)
        .0
        .run_inputs(PW5, FONT, &limits, &mut reopened, [open])
        .unwrap();
    assert!(reopened.frames[1] == panel.frames[5]);
}

#[test]
fn library_turn_grid_home_and_reversed_taps_keep_the_right_book() {
    use Event::{Command, Touch};
    let dir = Directory::new();
    fs::write(dir.0.join("a.epub"), EPUB).unwrap();
    assert!(std::process::Command::new("python3").current_dir(&dir.0).args(["-c",r#"
import zipfile
with zipfile.ZipFile("a.epub") as src:
    for i in range(7):
        with zipfile.ZipFile(f"book{i}.epub","w") as dst:
            for entry in src.infolist():
                dst.writestr(entry.filename,src.read(entry).replace(b"The Tide Clock",f"Clock {i}".encode()))
"#]).status().unwrap().success());
    let (mut lib, limits) = paperwhite(&dir);
    let id = lib.shelf().selected().unwrap().id.unwrap();
    let mut panel = Panel::default();
    let back = Command(Back);
    let settings = Touch(Tap(1070, 1567));
    let home = Touch(Tap(155, 1567));
    let open = Touch(Tap(600, 250));
    lib.run_inputs(
        PW5,
        FONT,
        &limits,
        &mut panel,
        [
            Touch(Tap(458, 1567)),
            Touch(Tap(851, 232)),
            Touch(Swipe(Direction::Left)),
            home,
            settings,
            Touch(Tap(800, 419)),
            home,
            open,
            Touch(Tap(126, 800)),
            back,
            back,
        ],
    )
    .unwrap();
    assert!(panel.frames[0] == panel.frames[4]);
    assert!(panel.frames[1] != panel.frames[2] && panel.frames[2] != panel.frames[3]);
    assert_eq!(lib.shelf().selected().unwrap().id, Some(id));
    assert_eq!(
        FileHost::new(&dir.state())
            .load(id)
            .unwrap()
            .unwrap()
            .chapter,
        Some(1)
    );
    let mut reopened = Panel::default();
    paperwhite(&dir)
        .0
        .run_inputs(
            PW5,
            FONT,
            &limits,
            &mut reopened,
            [open, Touch(Tap(1137, 800))],
        )
        .unwrap();
    assert!(panel.frames[10] == reopened.frames[0]);
    assert!(panel.frames[9] == reopened.frames[1]);
    assert_eq!(
        FileHost::new(&dir.state())
            .load(id)
            .unwrap()
            .unwrap()
            .chapter,
        Some(0)
    );
}

#[cfg(feature = "bookorbit")]
#[test]
fn bookorbit_overlay_suspends_and_resumes_without_a_turn_or_connection() {
    use Event::{Sleep, Touch, Wake};
    use sinopia_core::PixelFormat;
    let dir = Directory::new();
    fs::write(dir.0.join("a.epub"), EPUB).unwrap();
    let mut library = dir.open();
    library.enable_touch_ui();
    library.enable_bookorbit(&dir.0, None, || panic!("unexpected connection"));
    let events = Rc::new(RefCell::new(Vec::new()));
    let observer = events.clone();
    library.on_event(move |_, anchor, cause| observer.borrow_mut().push((anchor, cause)));
    let mut panel = Panel::default();
    let limits = Limits {
        format: PixelFormat::Gray8,
        frame_bytes: 1236 * 1648,
        ..Limits::embedded()
    };
    let back = Event::Command(Back);
    let here = library
        .run_inputs(
            PW5,
            FONT,
            &limits,
            &mut panel,
            [
                Touch(Tap(600, 250)),
                Touch(Hold(1180, 1580)),
                Sleep,
                Touch(Tap(600, 570)),
                Wake,
                back,
                Touch(Tap(1190, 1590)),
                Touch(Tap(600, 1010)),
                back,
                back,
                back,
            ],
        )
        .unwrap()
        .unwrap();
    let events = events.borrow();
    assert!(events.iter().all(|(anchor, _)| *anchor == here));
    use Cause::{Close, Hidden, Open, Resume, Shown, Suspend};
    assert_eq!(
        events.iter().map(|e| e.1).collect::<Vec<_>>(),
        [
            Open, Hidden, Suspend, Resume, Shown, Hidden, Shown, Hidden, Close
        ]
    );
    assert_eq!(panel.frames[2], panel.frames[3]);
    assert_eq!(panel.frames[2], panel.frames[6]);
    assert!(
        FileHost::new(&dir.state())
            .load(library.shelf().selected().unwrap().id.unwrap())
            .unwrap()
            .is_none()
    );
}

#[test]
fn touch_typography_keeps_the_passage_and_saves_only_a_presented_layout() {
    use Cause::{Close, Hidden, Open, Reflow, Resume, Shown, Suspend, Turn};
    use Event::{Sleep, Touch, Wake};
    let tap = |x, y| Touch(Tap(x, y));
    for fail_at in [13, 0] {
        let dir = Directory::new();
        fs::write(dir.0.join("log.epub"), lighthouse_log(40)).unwrap();
        let (mut library, limits) = paperwhite(&dir);
        let id = library.shelf().selected().unwrap().id.unwrap();
        let trace = observe(&mut library);
        let mut panel = Panel {
            fail_at,
            ..Panel::default()
        };
        let open = tap(600, 250);
        let result = library.run_inputs(
            PW5,
            FONT,
            &limits,
            &mut panel,
            [
                open,
                Touch(Swipe(Direction::Left)),
                tap(290, 1590),
                tap(1090, 813),
                tap(940, 970),
                tap(992, 1405), // larger, bold, justified
                tap(900, 534),
                tap(1090, 660), // Layout, left +1
                tap(1000, 60),
                Sleep,
                tap(600, 800),
                Wake,
                tap(600, 800), // full preview
                tap(1000, 1560),
            ],
        );
        assert_eq!(panel.frames.len(), if fail_at == 0 { 13 } else { 12 });
        assert!(panel.frames[9] == panel.frames[10] && panel.frames[8] == panel.frames[11]);
        let events = trace.borrow();
        let anchor = events[1].1;
        assert!(anchor.byte_offset > 0 && events[1..].iter().all(|e| e.1 == anchor));
        let store = FileHost::new(&dir.state());
        assert_eq!(store.load(id).unwrap(), Some(anchor));
        let mut causes = vec![Open, Turn, Hidden, Suspend, Resume];
        if fail_at != 0 {
            assert!(matches!(result, Err(Error::Display(_))));
            assert_eq!(store.load_size(id).unwrap(), None);
            assert!(!dir.state().join("typography").exists());
        } else {
            assert_eq!(result.unwrap(), Some(anchor));
            causes.extend([Reflow, Shown]);
            assert_eq!(store.load_size(id).unwrap(), Some(43));
            let draft = sinopia_device::typography::load_draft(&dir.state(), id, 43, false);
            assert!(draft.layout.bold && draft.justified);
            assert_eq!(draft.layout.left, Some(54));
            let (mut fresh, limits) = paperwhite(&dir);
            let mut reboot = Panel::default();
            assert_eq!(
                fresh
                    .run_inputs(PW5, FONT, &limits, &mut reboot, [open])
                    .unwrap(),
                Some(anchor)
            );
            assert!(reboot.frames[1] == panel.frames[12]);
        }
        causes.push(Close);
        assert_eq!(events.iter().map(|e| e.2).collect::<Vec<_>>(), causes);
    }
}

#[test]
fn touch_typography_selection_revert_and_cancel_leave_no_record() {
    let dir = Directory::new();
    fs::write(dir.0.join("story.epub"), EPUB).unwrap();
    let (mut library, limits) = paperwhite(&dir);
    let trace = observe(&mut library);
    let tap = |x, y| Event::Touch(Tap(x, y));
    let mut panel = Panel::default();
    library
        .run_inputs(
            PW5,
            FONT,
            &limits,
            &mut panel,
            [
                tap(600, 250),
                tap(290, 1590),
                tap(657, 660), // selected Serif
                tap(1000, 660),
                tap(1000, 660), // Sans twice
                tap(530, 1560), // Revert
                tap(1090, 813),
                tap(120, 1560), // Size and Cancel
            ],
        )
        .unwrap();
    assert_eq!(panel.frames.len(), 7);
    assert!(panel.frames[2] != panel.frames[3] && panel.frames[2] == panel.frames[4]);
    assert!(panel.frames[1] == panel.frames[6]);
    assert_eq!(
        trace.borrow().iter().map(|e| e.2).collect::<Vec<_>>(),
        [Cause::Open, Cause::Hidden, Cause::Shown, Cause::Close]
    );
    assert!(!dir.state().join("typography").exists());
}

#[test]
fn library_views_keep_the_saved_passage_and_remove_finished_copies_from_continue() {
    let dir = Directory::new();
    for name in ["Zebra.epub", "apple.epub"] {
        fs::write(dir.0.join(name), EPUB).unwrap()
    }
    let (mut library, limits) = paperwhite(&dir);
    let id = library.shelf().selected().unwrap().id.unwrap();
    let store = FileHost::new(&dir.state());
    let trace = observe(&mut library);
    let tap = |x, y| Event::Touch(Tap(x, y));
    let mut panel = Panel::default();
    let books = tap(460, 1550);
    let view = tap(210, 239);
    let show = tap(870, 1400);
    let more = tap(1110, 405);
    let events = [
        tap(600, 250),
        Event::Command(Right),
        Event::Command(Back),
        books,
        view,
        tap(881, 492),
        tap(600, 981),
        show,
        more,
        tap(301, 984), // favourite
        more,
        tap(859, 984), // mark finished
    ];
    library
        .run_inputs(PW5, FONT, &limits, &mut panel, events)
        .unwrap();
    let anchor = store.load(id).unwrap().unwrap();
    assert_eq!(anchor.chapter, Some(1));
    assert!(library.shelf().books().is_empty());
    assert!(marks::load(&dir.state(), id).unwrap().favourite);
    assert!(marks::load(&dir.state(), id).unwrap().finished);
    assert_eq!(
        trace.borrow().iter().map(|e| e.2).collect::<Vec<_>>(),
        [Cause::Open, Cause::Turn, Cause::Hidden, Cause::Close]
    );
    let mut panel = Panel::default();
    library
        .run_inputs(PW5, FONT, &limits, &mut panel, [view, tap(951, 650), show])
        .unwrap();
    assert_eq!(library.shelf().books().len(), 2);
    assert!(library.shelf().selected().unwrap().locations[0].ends_with("apple.epub"));
    let mut panel = Panel::default();
    library
        .run_inputs(
            PW5,
            FONT,
            &limits,
            &mut panel,
            [tap(340, 602), Event::Command(Back), tap(132, 1530)],
        )
        .unwrap();
    assert_eq!(library.shelf().selected().unwrap().id, Some(id));
    assert_eq!(store.load(id).unwrap(), Some(anchor));
    assert_eq!(dir.open().shelf().selected().unwrap().id, Some(id));
}

#[test]
fn library_view_scan_can_be_cancelled_after_wake_without_replacing_the_window() {
    let dir = Directory::new();
    for n in 0..33 {
        fs::write(dir.0.join(format!("book-{n}.epub")), EPUB).unwrap()
    }
    let (mut library, limits) = paperwhite(&dir);
    let trace = observe(&mut library);
    let tap = |x, y| Event::Touch(Tap(x, y));
    let before = library.shelf().selected().unwrap().locations.clone();
    let mut panel = Panel::default();
    library
        .run_inputs(
            PW5,
            FONT,
            &limits,
            &mut panel,
            [
                tap(460, 1550),
                tap(230, 234),
                tap(265, 650),
                tap(868, 1400),
                Event::Sleep,
                tap(868, 1400),
                Event::Wake,
                tap(132, 1400),
            ],
        )
        .unwrap();
    assert_eq!(panel.frames.len(), 7);
    assert!(panel.frames[1] == panel.frames[6] && panel.frames[4] == panel.frames[5]);
    assert_eq!(library.shelf().selected().unwrap().locations, before);
    assert!(trace.borrow().is_empty());
}

#[test]
fn activity_is_read_only_and_owns_its_own_book_cursor_across_wake() {
    let dir = Directory::new();
    for n in 0..7 {
        fs::write(dir.0.join(format!("copy-{n}.epub")), EPUB).unwrap();
    }
    let (mut library, limits) = paperwhite(&dir);
    let trace = observe(&mut library);
    let mut panel = Panel::default();
    let tap = |x, y| Event::Touch(Tap(x, y));
    let books = tap(456, 1550);
    let before = library.shelf().selected().unwrap().locations.clone();
    library
        .run_inputs(
            PW5,
            FONT,
            &limits,
            &mut panel,
            [
                books,
                tap(774, 1550),
                Event::Command(Select),
                Event::Command(Menu),
                Event::Command(Down),
                tap(420, 242),
                tap(719, 245),
                Event::Touch(Swipe(Direction::Left)),
                Event::Sleep,
                books,
                Event::Wake,
                tap(1037, 245),
                books,
            ],
        )
        .unwrap();
    assert_eq!(panel.frames.len(), 9);
    assert!(panel.frames[2] != panel.frames[3]);
    assert!(panel.frames[4] != panel.frames[5]);
    assert!(panel.frames[5] == panel.frames[6]);
    assert!(panel.frames[1] == panel.frames[8]);
    assert_eq!(library.shelf().selected().unwrap().locations, before);
    assert_eq!(library.shelf().page_number(), 1);
    assert!(trace.borrow().is_empty());
    for folder in ["statistics", "recent.ids", "days"] {
        assert!(!dir.state().join(folder).exists());
    }
}

fn dictionary_book() -> Directory {
    let dir = Directory::new();
    fs::write(dir.0.join("a.epub"), EPUB).unwrap();
    fs::create_dir_all(dir.state()).unwrap();
    let short = "A sheltered stretch of water where ships can anchor safely.\n\n\
                 Also a place of refuge or safety.";
    for (stem, body) in [
        ("dictionary", short.to_string()),
        (
            "dictionary3",
            "Nell can see the harbour from the clock tower.\n".repeat(40),
        ),
    ] {
        let path = dir.state().join(stem);
        let mut index = b"harbour\0".to_vec();
        index.extend(0u32.to_be_bytes());
        index.extend((body.len() as u32).to_be_bytes());
        let info = format!(
            "StarDict's dict ifo file\nversion=3.0.0\nbookname=Test\nwordcount=1\n\
             idxfilesize={}\nsametypesequence=m\n",
            index.len()
        );
        fs::write(path.with_extension("ifo"), info).unwrap();
        fs::write(path.with_extension("idx"), index).unwrap();
        fs::write(path.with_extension("dict"), body).unwrap();
    }
    dir
}

#[test]
fn dictionary_sheet_pages_switches_and_hands_the_held_word_to_highlights() {
    use Event::{Command, Sleep, Touch, Wake};
    let dir = dictionary_book();
    let (mut lib, limits) = paperwhite(&dir);
    let trace = observe(&mut lib);
    let id = lib.shelf().selected().unwrap().id.unwrap();
    let mut panel = Panel::default();
    lib.run_inputs(
        PW5,
        FONT,
        &limits,
        &mut panel,
        [
            Touch(Tap(610, 600)),
            Touch(Hold(280, 75)),
            Command(Select),
            Touch(Tap(902, 1030)),
            Touch(Swipe(Direction::Up)),
            Sleep,
            Wake,
            Touch(Swipe(Direction::Down)),
            Touch(Tap(1020, 1570)),
            Touch(Tap(1020, 1570)),
            Touch(Tap(305, 1030)),
            Touch(Tap(611, 1570)),
            Touch(Tap(1040, 1590)),
            Command(Back),
            Command(Back),
        ],
    )
    .unwrap();
    let marks = sinopia_device::annotations::Marks::load(&dir.state(), id).unwrap();
    assert_eq!(marks.entries().len(), 1);
    assert!(marks.entries()[0].excerpt.contains("Harbour"));
    assert_eq!(FileHost::new(&dir.state()).load(id).unwrap(), None);
    let trace = trace.borrow();
    assert!(
        trace
            .iter()
            .all(|e| e.1 == trace[0].1 && e.2 != Cause::Turn)
    );
    assert_eq!(
        trace.iter().map(|e| e.2).collect::<Vec<_>>(),
        [
            Cause::Open,
            Cause::Hidden,
            Cause::Suspend,
            Cause::Resume,
            Cause::Shown,
            Cause::Hidden,
            Cause::Close
        ]
    );
    let f = &panel.frames;
    // Initial slot choice paints the index check before the first entry.
    assert!(f[2] != f[3] && f[3] != f[4]);
    // The other slot has multiple pages. Wake restores its second page.
    assert!(f[4] != f[5] && f[5] != f[6] && f[6] == f[7] && f[5] == f[8]);
    assert!(f[9] != f[8] && f[10] == f[8] && f[11] == f[4]);
}

#[test]
fn dictionary_taps_retry_a_failed_slot_and_cancel_a_highlight_without_saving() {
    use Event::{Command, Touch};
    let dir = dictionary_book();
    fs::write(dir.state().join("dictionary3.idx"), b"broken").unwrap();
    let (mut lib, limits) = paperwhite(&dir);
    let id = lib.shelf().selected().unwrap().id.unwrap();
    let trace = observe(&mut lib);
    let mut panel = Panel::default();
    lib.run_inputs(
        PW5,
        FONT,
        &limits,
        &mut panel,
        [
            Touch(Tap(610, 600)),
            Touch(Hold(280, 75)),
            Touch(Tap(610, 820)),   // First source in the slot chooser.
            Touch(Tap(902, 1030)),  // Damaged third slot.
            Touch(Tap(305, 1030)),  // Retry the original word in slot one.
            Touch(Tap(230, 1570)),  // Change word.
            Touch(Tap(625, 1550)),  // Next word.
            Touch(Tap(230, 1550)),  // Previous word.
            Touch(Tap(1010, 1550)), // Look up.
            Touch(Tap(611, 1570)),  // Highlight.
            Touch(Tap(130, 1590)),  // Cancel.
            Command(Back),
            Command(Back),
        ],
    )
    .unwrap();
    let f = &panel.frames;
    assert!(f[3] != f[4] && f[3] == f[5]);
    assert!(f[6] != f[7] && f[6] == f[8] && f[9] == f[3]);
    assert!(f[11] == f[1]);
    assert!(
        sinopia_device::annotations::Marks::load(&dir.state(), id)
            .unwrap()
            .entries()
            .is_empty()
    );
    assert_eq!(FileHost::new(&dir.state()).load(id).unwrap(), None);
    assert_eq!(
        trace.borrow().iter().map(|e| e.2).collect::<Vec<_>>(),
        [
            Cause::Open,
            Cause::Hidden,
            Cause::Shown,
            Cause::Hidden,
            Cause::Close
        ]
    );
}

#[path = "../../../../tests/conformance/passages.rs"]
mod passages;

#[test]
fn saved_sheet_keeps_filtered_page_across_sleep_and_removes_only_the_selected_range() {
    use Event::{Command, Sleep, Touch, Wake};
    let dir = Directory::new();
    fs::write(dir.0.join("a.epub"), EPUB).unwrap();
    let (mut lib, limits) = paperwhite(&dir);
    let id = lib.shelf().selected().unwrap().id.unwrap();
    let mut expected = passages::install(&dir.state(), EPUB);
    let trace = observe(&mut lib);
    let mut panel = Panel::default();
    let tap = |x, y| Touch(Tap(x, y));
    lib.run_inputs(
        PW5,
        FONT,
        &limits,
        &mut panel,
        [
            tap(610, 600),
            tap(862, 1590),
            tap(980, 347),
            Touch(Swipe(Direction::Left)),
            Sleep,
            Wake,
            Touch(Hold(280, 500)),
            tap(326, 1050),
            tap(1070, 502),
            tap(895, 1050),
            Command(Back),
            Command(Back),
        ],
    )
    .unwrap();
    let f = &panel.frames;
    assert!(f[2] != f[3] && f[3] != f[4] && f[4] == f[5]);
    assert!(f[6] != f[5] && f[7] == f[5] && f[8] == f[6]);
    assert!(expected.pop().unwrap().end.is_some());
    let saved = sinopia_device::annotations::Marks::load(&dir.state(), id).unwrap();
    assert_eq!(saved.entries(), expected);
    assert_eq!(FileHost::new(&dir.state()).load(id).unwrap(), None);
    assert_eq!(
        trace.borrow().iter().map(|e| e.2).collect::<Vec<_>>(),
        [
            Cause::Open,
            Cause::Hidden,
            Cause::Suspend,
            Cause::Resume,
            Cause::Shown,
            Cause::Hidden,
            Cause::Close
        ]
    );
}

#[test]
fn saved_sheet_adjusts_both_edges_and_opens_the_saved_highlight() {
    use Event::{Command, Touch};
    let dir = Directory::new();
    fs::write(dir.0.join("a.epub"), EPUB).unwrap();
    let (mut lib, limits) = paperwhite(&dir);
    let id = lib.shelf().selected().unwrap().id.unwrap();
    let trace = observe(&mut lib);
    let mut panel = Panel::default();
    let tap = |x, y| Touch(Tap(x, y));
    lib.run_inputs(
        PW5,
        FONT,
        &limits,
        &mut panel,
        [
            tap(610, 600),
            tap(862, 1590),
            tap(280, 220),
            Touch(Swipe(Direction::Up)),
            tap(915, 210),
            tap(280, 75),
            tap(800, 1590),
            tap(375, 1590),
            tap(500, 1590),
            tap(1040, 1590),
            tap(862, 1590),
            tap(980, 347),
            tap(330, 510),
            Command(Back),
            Command(Back),
        ],
    )
    .unwrap();
    let saved = sinopia_device::annotations::Marks::load(&dir.state(), id).unwrap();
    assert_eq!(saved.entries().len(), 2);
    assert_eq!(saved.entries()[1].excerpt, "Harbour Bell");
    assert_eq!(
        FileHost::new(&dir.state()).load(id).unwrap(),
        Some(saved.entries()[1].start)
    );
    let causes = trace.borrow().iter().map(|e| e.2).collect::<Vec<_>>();
    assert_eq!(causes.iter().filter(|&&c| c == Cause::Jump).count(), 1);
    assert!(!causes.contains(&Cause::Turn));
}
