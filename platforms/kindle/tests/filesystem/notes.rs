use super::*;
use sinopia_core::{Publication, TextReader, TextStyle, touch::Gesture::Tap};
use sinopia_kindle::{
    Event,
    Event::{Command, Sleep, Touch, Wake},
    PW5, PW6,
};

const BOOK: &[u8] = include_bytes!("../../../desktop/tests/fixtures/northern-reach.epub");

struct Trial {
    dir: Directory,
    id: BookId,
    limits: Limits,
    origin: ReadingPosition,
    target: ReadingPosition,
    marker: Event,
}

impl Trial {
    fn new(profile: Profile) -> Self {
        let dir = Directory::new();
        fs::write(dir.0.join("Reach.epub"), BOOK).unwrap();
        let book = Publication::open(BOOK).unwrap();
        let id = book.book_id();
        let origin = book.fragment_position(0, "bell").unwrap();
        let target = book.fragment_position(1, "tide").unwrap();
        assert_ne!(origin.byte_offset, 0);
        FileHost::new(&dir.state()).save(id, origin).unwrap();

        let limits = Limits {
            frame_bytes: usize::from(profile.width).div_ceil(8) * usize::from(profile.height),
            ..Limits::embedded()
        };
        let frame = limits.frame(profile.width, profile.height).unwrap();
        let mut reader = TextReader::from_publication(
            book.into(),
            0,
            FONT,
            &frame,
            TextStyle::new(profile.font_size),
        )
        .unwrap();
        assert!(reader.restore_position(origin));
        let start = reader.page_text().find("tide table").unwrap();
        let mut point = None;
        reader.highlight_rects(start..start + 4, |x, y| {
            point = Some(((x.start + x.end) / 2, (y.start + y.end) / 2));
        });
        let (x, y) = point.unwrap();
        assert!(x >= frame.width() - frame.width() / 3);
        let marker = Touch(Tap(x as u16, y as u16));
        Self {
            dir,
            id,
            limits,
            origin,
            target,
            marker,
        }
    }

    fn saved(&self) -> ReadingPosition {
        FileHost::new(&self.dir.state())
            .load(self.id)
            .unwrap()
            .unwrap()
    }

    fn check_no_turns(&self) {
        assert_eq!(overview::counts(&self.dir).2, 0);
        assert_eq!(
            FileHost::new(&self.dir.state()).load_size(self.id).unwrap(),
            None
        );
    }
}

#[test]
fn tapping_a_note_precedes_page_zones_and_wake_keeps_the_preview() {
    use Cause::*;
    for profile in [PW5, PW6] {
        let trial = Trial::new(profile);
        let mut library = trial.dir.open();
        // A redundant replacement with the identical position would
        // preserve its bytes but lose this modification time.
        let position = trial.dir.state().join(format!("{}.position", trial.id));
        let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        fs::File::options()
            .write(true)
            .open(&position)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        let trace = observe(&mut library);
        let mut panel = Panel::default();
        let shown = library
            .run_inputs(
                profile,
                FONT,
                &trial.limits,
                &mut panel,
                [
                    Command(Select),
                    trial.marker,
                    Sleep,
                    Command(Select),
                    Wake,
                    Touch(Tap(2, 2)),
                ],
            )
            .unwrap();
        assert_eq!(shown, Some(trial.origin));
        assert_eq!(panel.frames.len(), 5);
        assert!(panel.frames[1] != panel.frames[2] && panel.frames[2] == panel.frames[3]);
        assert!(panel.frames[1] == panel.frames[4]);
        let events = trace.borrow();
        assert_eq!(
            events.iter().map(|e| e.2).collect::<Vec<_>>(),
            [Open, Hidden, Suspend, Resume, Shown, Close]
        );
        assert!(events.iter().all(|e| e.1 == trial.origin));
        assert_eq!(trial.saved(), trial.origin);
        assert_eq!(position.metadata().unwrap().modified().unwrap(), stamp);
        trial.check_no_turns();
    }
}

#[test]
fn tools_open_the_page_note_and_return_to_the_exact_source_after_going_to_it() {
    use Cause::*;
    for profile in [PW5, PW6] {
        let trial = Trial::new(profile);
        let mut library = trial.dir.open();
        let trace = observe(&mut library);
        let mut panel = Panel::default();
        let shown = library
            .run(
                profile,
                FONT,
                &trial.limits,
                &mut panel,
                [
                    Select, Up, Down, Down, Select, Select, Select, Up, Down, Down, Down, Select,
                ],
            )
            .unwrap();
        let events = trace.borrow();
        assert_eq!(
            events.iter().map(|e| e.2).collect::<Vec<_>>(),
            [Open, Hidden, Jump, Shown, Hidden, Jump, Shown, Close]
        );
        assert!(events[2..5].iter().all(|e| e.1 == trial.target));
        assert!(events[5..].iter().all(|e| e.1 == trial.origin));
        assert_eq!(shown, Some(trial.origin));
        assert!(panel.frames[1] == *panel.frames.last().unwrap());
        assert_eq!(trial.saved(), trial.origin);
        trial.check_no_turns();
    }
}

#[test]
fn only_presented_jumps_and_returns_replace_the_saved_position() {
    use Cause::*;
    for profile in [PW5, PW6] {
        for (fail_at, expected) in [
            (3, &[Open, Close][..]),
            (4, &[Open, Hidden, Close]),
            (5, &[Open, Hidden, Jump, Shown, Close]),
            (0, &[Open, Hidden, Jump, Shown, Jump, Close]),
        ] {
            let trial = Trial::new(profile);
            let mut library = trial.dir.open();
            let trace = observe(&mut library);
            let mut panel = Panel {
                fail_at,
                ..Panel::default()
            };
            let result = library.run_inputs(
                profile,
                FONT,
                &trial.limits,
                &mut panel,
                [
                    Command(Select),
                    trial.marker,
                    Command(Select),
                    Command(Back),
                ],
            );
            if fail_at == 0 {
                assert_eq!(result.unwrap(), Some(trial.origin));
            } else {
                assert!(matches!(result, Err(Error::Display(_))));
            }
            let anchor = if fail_at == 5 {
                trial.target
            } else {
                trial.origin
            };
            let events = trace.borrow();
            assert_eq!(events.iter().map(|e| e.2).collect::<Vec<_>>(), expected);
            assert_eq!(events.last().unwrap().1, anchor);
            assert_eq!(trial.saved(), anchor);
            trial.check_no_turns();
        }
    }
}

#[test]
fn return_reflows_the_source_anchor_and_reopening_has_no_stale_history() {
    use Cause::*;
    for profile in [PW5, PW6] {
        let trial = Trial::new(profile);
        let mut library = trial.dir.open();
        let trace = observe(&mut library);
        let mut panel = Panel::default();
        let saved = library
            .run_inputs(
                profile,
                FONT,
                &trial.limits,
                &mut panel,
                [
                    Command(Select),
                    trial.marker,
                    Command(Select),
                    Command(Menu),
                    Command(Right),
                    Command(Select),
                    Command(Back),
                    Command(Back),
                    Command(Select),
                    Command(Back),
                ],
            )
            .unwrap();
        let events = trace.borrow();
        assert_eq!(
            events.iter().map(|e| e.2).collect::<Vec<_>>(),
            [
                Open, Hidden, Jump, Shown, Hidden, Reflow, Shown, Jump, Hidden, Shown, Hidden,
                Close,
            ]
        );
        assert!(events[2..7].iter().all(|e| e.1 == trial.target));
        assert!(events[7..].iter().all(|e| e.1 == trial.origin));
        assert_eq!(saved, Some(trial.origin));
        assert_eq!(trial.saved(), trial.origin);
        assert_eq!(overview::counts(&trial.dir).2, 0);
        assert_eq!(
            FileHost::new(&trial.dir.state())
                .load_size(trial.id)
                .unwrap(),
            Some(profile.font_size + 1)
        );
    }
}

#[test]
fn a_link_inside_the_note_retraces_previews_without_committing_any_jump() {
    use Cause::*;
    for profile in [PW5, PW6] {
        let trial = Trial::new(profile);
        let mut library = trial.dir.open();
        let trace = observe(&mut library);
        let mut panel = Panel::default();
        let bottom = Touch(Tap(profile.width / 2, profile.height - 40));
        let shown = library
            .run_inputs(
                profile,
                FONT,
                &trial.limits,
                &mut panel,
                [
                    Command(Select),
                    trial.marker,
                    bottom, // Links
                    bottom, // Return to the bell
                    Command(Back),
                    Command(Back),
                    Command(Back),
                ],
            )
            .unwrap();
        assert_eq!(shown, Some(trial.origin));
        let frames = &panel.frames;
        assert_eq!(frames.len(), 8);
        assert!(frames[2] != frames[3] && frames[3] != frames[4] && frames[2] != frames[4]);
        assert!(frames[3] == frames[5] && frames[2] == frames[6] && frames[1] == frames[7]);
        assert_eq!(
            trace.borrow().iter().map(|e| e.2).collect::<Vec<_>>(),
            [Open, Hidden, Shown, Close]
        );
        assert_eq!(trial.saved(), trial.origin);
        trial.check_no_turns();
    }
}
