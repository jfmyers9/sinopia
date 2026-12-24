use super::*;
use sinopia_core::controls::Command as Key;
use sinopia_device::overview::OverviewScan;
use sinopia_kindle::{PW5, PW6};

const ALL_BOOKS: [Key; 8] = [Menu, Down, Down, Down, Down, Down, Down, Select];

pub(super) fn counts(dir: &Directory) -> (u64, u64, u64, u64) {
    let mut scan = OverviewScan::open(&dir.state()).unwrap();
    // These fixtures fit in at most two batches.
    assert!(scan.advance(16).unwrap() || scan.advance(16).unwrap());
    let summary = scan.overview();
    let totals = &summary.totals;
    assert_eq!(totals.undated_ms, totals.active_ms);
    assert_eq!(totals.today_ms, None);
    (
        summary.books,
        totals.sessions,
        totals.turns,
        totals.active_ms,
    )
}

#[test]
fn waking_on_aa_or_the_shelf_keeps_the_reading_clock_hidden() {
    use sinopia_core::touch::Gesture;
    use sinopia_kindle::Event::{Command, Sleep, Touch, Wake};
    use std::{thread, time::Duration};

    for profile in [PW5, PW6] {
        let limits = Limits {
            frame_bytes: usize::from(profile.width).div_ceil(8) * usize::from(profile.height),
            ..Limits::embedded()
        };
        for cover in [Menu, Back] {
            let dir = Directory::new();
            fs::write(dir.0.join("story.epub"), EPUB).unwrap();
            let mut library = dir.open();
            let trace = observe(&mut library);
            let mut panel = Panel::default();
            let mut hidden = None;
            let inputs = [
                Command(Select),
                Command(Right),
                Command(cover),
                Sleep,
                Sleep,
                Command(Select),
                Touch(Gesture::Tap(600, 250)),
                Wake,
                Wake,
                Sleep,
            ]
            .into_iter()
            .inspect(|event| {
                // Cross a real clock tick before sleep, during sleep and after
                // waking under the cover. No wall-time upper bound is needed.
                if *event == Sleep {
                    hidden.get_or_insert_with(|| counts(&dir));
                    thread::sleep(Duration::from_millis(3));
                }
            });
            let last = library
                .run_inputs(profile, FONT, &limits, &mut panel, inputs)
                .unwrap();
            let saved = counts(&dir);
            assert_eq!(Some(saved), hidden);
            assert_eq!((saved.0, saved.1, saved.2), (1, 1, 1));
            assert_eq!(panel.frames.len(), 5);
            assert!(panel.frames[3] == panel.frames[4]);
            let events = trace.borrow();
            assert_eq!(
                events.iter().map(|e| e.2).collect::<Vec<_>>(),
                [
                    Cause::Open,
                    Cause::Turn,
                    Cause::Hidden,
                    Cause::Suspend,
                    Cause::Resume,
                    Cause::Suspend,
                    Cause::Close
                ]
            );
            assert!(events[1..].iter().all(|e| Some(e.1) == last));
        }
    }
}

#[test]
fn failed_wake_closes_at_the_sleep_checkpoint_without_resuming() {
    use sinopia_kindle::Event::{Command, Sleep, Wake};
    for profile in [PW5, PW6] {
        let dir = Directory::new();
        fs::write(dir.0.join("story.epub"), EPUB).unwrap();
        let mut library = dir.open();
        let trace = observe(&mut library);
        let limits = Limits {
            frame_bytes: 265_440,
            ..Limits::embedded()
        };
        let mut panel = Panel {
            fail_at: 4,
            ..Panel::default()
        };
        let mut asleep = None;
        let mut inputs = [Command(Select), Command(Right), Sleep, Wake, Command(Right)]
            .into_iter()
            .inspect(|event| {
                if *event == Wake {
                    asleep = Some(counts(&dir));
                    std::thread::sleep(std::time::Duration::from_millis(3));
                }
            });
        assert!(matches!(
            library.run_inputs(profile, FONT, &limits, &mut panel, &mut inputs),
            Err(Error::Display(_))
        ));
        assert_eq!(inputs.next(), Some(Command(Right)));
        assert_eq!(Some(counts(&dir)), asleep);
        let events = trace.borrow();
        assert_eq!(
            events.iter().map(|e| e.2).collect::<Vec<_>>(),
            [Cause::Open, Cause::Turn, Cause::Suspend, Cause::Close]
        );
        let mut fresh = Panel::default();
        let shown = dir
            .open()
            .run(profile, FONT, &limits, &mut fresh, [Select])
            .unwrap();
        assert_eq!(shown, Some(events[1].1));
        assert!(fresh.frames[1] == panel.frames[2]);
        assert_eq!(counts(&dir).2, 1);
    }
}

fn summary(library: &mut Library, profile: Profile, dismiss: Key) -> (Vec<u8>, Vec<u8>) {
    let focus = library.shelf().selected().unwrap().id;
    let trace = observe(library);
    let limits = Limits {
        frame_bytes: usize::from(profile.width).div_ceil(8) * usize::from(profile.height),
        ..Limits::embedded()
    };
    let mut panel = Panel::default();
    let keys = ALL_BOOKS.into_iter().chain([dismiss, Back]);
    let result = library
        .run(profile, FONT, &limits, &mut panel, keys)
        .unwrap();
    assert_eq!(result, None);
    assert!(trace.borrow().is_empty());
    assert_eq!(library.shelf().selected().unwrap().id, focus);
    let shelf = panel.frames.pop().unwrap();
    assert!(shelf == panel.frames[0]);
    let totals = panel.frames.pop().unwrap();
    assert!(totals != shelf && totals != *panel.frames.last().unwrap());
    (shelf, totals)
}

#[test]
fn both_profiles_show_distinct_saved_totals_after_turns_rename_and_restart() {
    for profile in [PW5, PW6] {
        let dir = Directory::new();
        dir.books();
        let mut library = dir.open();
        let first = library.shelf().books()[0].id.unwrap();
        let second = library.shelf().books()[1].id.unwrap();
        let limits = Limits {
            frame_bytes: 265_440,
            ..Limits::embedded()
        };
        // Favourite the second book so its row has the same label before and
        // after the second read. Only the summary should change.
        let a = library
            .run(
                profile,
                FONT,
                &limits,
                &mut Panel::default(),
                [Select, Right, Back, Down, Menu, Select, Back],
            )
            .unwrap()
            .unwrap();
        let (before, one) = summary(&mut library, profile, Back);
        let (books, sessions, turns, _) = counts(&dir);
        assert_eq!((books, sessions, turns), (1, 1, 1));

        let b = library
            .run(
                profile,
                FONT,
                &limits,
                &mut Panel::default(),
                [Select, Right, Right, Back, Back],
            )
            .unwrap()
            .unwrap();
        let saved = counts(&dir);
        assert_eq!((saved.0, saved.1, saved.2), (2, 2, 3));
        let (after, two) = summary(&mut library, profile, Menu);
        assert!(before == after && one != two);
        let recent = fs::read(dir.state().join("recent.ids")).unwrap();
        drop(library);

        fs::rename(dir.0.join("a.epub"), dir.0.join("renamed.epub")).unwrap();
        fs::copy(dir.0.join("b.epub"), dir.0.join("copy.epub")).unwrap();
        let mut restarted = dir.open();
        assert_eq!(restarted.shelf().selected().unwrap().id, Some(second));
        assert_eq!(restarted.shelf().books().len(), 2);
        // The renamed shelf has a different order. Compare only like views.
        let (_, reopened) = summary(&mut restarted, profile, Back);
        let (_, repeated) = summary(&mut dir.open(), profile, Menu);
        assert!(reopened == repeated);
        assert_eq!(counts(&dir), saved);
        let host = FileHost::new(&dir.state());
        assert_eq!(host.load(first).unwrap(), Some(a));
        assert_eq!(host.load(second).unwrap(), Some(b));
        assert_eq!(fs::read(dir.state().join("recent.ids")).unwrap(), recent);
    }
}

#[test]
fn bounded_scan_can_be_cancelled_or_completed_while_the_reader_stays_hidden() {
    let dir = Directory::new();
    fs::write(dir.0.join("book.epub"), EPUB).unwrap();
    let mut library = dir.open();
    let trace = observe(&mut library);
    let mut panel = Panel::default();
    let mut checkpoint = None;
    let keys = [Select, Right, Back]
        .into_iter()
        .chain(ALL_BOOKS)
        .chain([Back, Back])
        .inspect(|key| {
            if *key == Menu {
                checkpoint = Some(counts(&dir));
            }
        });
    let anchor = library
        .run(PROFILE, FONT, &Limits::embedded(), &mut panel, keys)
        .unwrap()
        .unwrap();
    let saved = checkpoint.unwrap();
    assert_eq!(counts(&dir), saved); // Close while hidden earns no extra time.
    let events = trace.borrow();
    assert_eq!(
        events.iter().map(|e| e.2).collect::<Vec<_>>(),
        [Cause::Open, Cause::Turn, Cause::Hidden, Cause::Close]
    );
    assert!(events[1..].iter().all(|e| e.1 == anchor));
    let completed = &panel.frames[panel.frames.len() - 2];
    let shelf = panel.frames.last().unwrap();

    // Ignored directory entries still spend the 16-entry allowance.
    for n in 0..17 {
        fs::write(
            dir.state().join("statistics").join(format!("note-{n}")),
            b"",
        )
        .unwrap();
    }
    for tail in [&[Menu][..], &[Back][..], &[Select, Back][..]] {
        let mut library = dir.open();
        let trace = observe(&mut library);
        let mut result = Panel::default();
        let commands = ALL_BOOKS.into_iter().chain(tail.iter().copied());
        let last = library
            .run(PROFILE, FONT, &Limits::embedded(), &mut result, commands)
            .unwrap();
        assert_eq!(last, None);
        assert!(trace.borrow().is_empty());
        assert_eq!(result.frames.len(), 1 + ALL_BOOKS.len() + tail.len());
        assert!(result.frames[ALL_BOOKS.len()] != *completed);
        assert!(result.frames.last().unwrap() == shelf);
        if tail[0] == Select {
            assert!(result.frames[ALL_BOOKS.len() + 1] == *completed);
        }
        assert_eq!(counts(&dir), saved);
    }
}

#[test]
fn unavailable_statistics_can_be_dismissed_without_a_reader_session() {
    let dir = Directory::new();
    fs::write(dir.0.join("story.epub"), EPUB).unwrap();
    let (_, empty) = summary(&mut dir.open(), PROFILE, Back);
    assert!(!dir.state().join("statistics").exists());
    fs::create_dir_all(dir.state()).unwrap();
    let blocked = dir.state().join("statistics");
    fs::write(&blocked, b"blocked").unwrap();
    let (_, error) = summary(&mut dir.open(), PROFILE, Menu);
    assert!(error != empty);
    assert_eq!(fs::read(&blocked).unwrap(), b"blocked");
    assert!(!dir.state().join("recent.ids").exists());
}
