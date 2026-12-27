#![cfg(feature = "filesystem")]

use sinopia_core::{
    BookId, Display, Frame, Input, ProgressStore, ReadingPosition,
    controls::{Cause, Command::*},
};
use sinopia_kindle::{
    Error, Host, Profile,
    filesystem::{FileHost, Library},
};
use sinopia_reader::Limits;
use std::{
    cell::RefCell,
    fs, io,
    path::PathBuf,
    process::Command,
    rc::Rc,
    sync::atomic::{AtomicUsize, Ordering},
};

const FONT: &[u8] = sinopia_fonts::SERIF;
const EPUB: &[u8] = include_bytes!("../../../examples/the-tide-clock.epub");
const PROFILE: Profile = Profile {
    width: 480,
    height: 800,
    font_size: 44,
};

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "sinopia-kindle-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn state(&self) -> PathBuf {
        self.0.join("state")
    }

    fn open(&self) -> Library {
        Library::open(&self.0, &self.state()).unwrap()
    }

    fn books(&self) {
        fs::write(self.0.join("a.epub"), EPUB).unwrap();
        // Repack the local fixture with a distinct title and publication ID.
        assert!(
            Command::new("python3")
                .current_dir(&self.0)
                .args([
                    "-c",
                    r#"
import zipfile
with zipfile.ZipFile("a.epub") as src, zipfile.ZipFile("b.epub", "w") as dst:
    for entry in src.infolist():
        dst.writestr(entry, src.read(entry).replace(b"The Tide Clock", b"Another Clock"))
"#
                ])
                .status()
                .unwrap()
                .success()
        );
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

// Reuse the verifier's multi-page chapter so returning to the beginning
// of the same chapter cannot satisfy an interior passage check.
fn lighthouse_log(paragraphs: usize) -> Vec<u8> {
    let fixture = Directory::new();
    let book = fixture.0.join("log.epub");
    assert!(
        Command::new("python3")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "-B",
                "-c",
                "import sys, verify; verify.long_book(sys.argv[1], int(sys.argv[2]))"
            ])
            .arg(&book)
            .arg(paragraphs.to_string())
            .status()
            .unwrap()
            .success()
    );
    fs::read(book).unwrap()
}

#[derive(Default)]
struct Panel {
    frames: Vec<Vec<u8>>,
    fail_at: usize,
    buffer: Option<*const u8>,
}

impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        let pixels = frame.pixels();
        assert_eq!(*self.buffer.get_or_insert(pixels.as_ptr()), pixels.as_ptr());
        if self.frames.len() + 1 == self.fail_at {
            return Err(io::Error::other("refresh failed"));
        }
        self.frames.push(pixels.to_vec());
        Ok(())
    }
}

#[test]
fn two_books_keep_separate_sizes_and_interior_anchors_across_rename() {
    let dir = Directory::new();
    dir.books();
    let mut library = dir.open();
    let ids: Vec<_> = library
        .shelf()
        .books()
        .iter()
        .map(|b| b.id.unwrap())
        .collect();
    assert_eq!(ids.len(), 2);
    let mut panel = Panel::default();
    let mut commands = [
        Up, Select, Right, Menu, Right, Select, Back, Down, Select, Right, Right, Menu, Left,
        Select, Back, Back, Down,
    ]
    .into_iter();
    let last = library
        .run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut panel,
            &mut commands,
        )
        .unwrap();
    assert_eq!(commands.next(), Some(Down));
    assert_eq!(library.shelf().focus(), 1);
    assert_eq!(panel.frames.len(), 15);
    drop(library);
    fs::rename(dir.0.join("a.epub"), dir.0.join("renamed.EPUB")).unwrap();

    let host = FileHost::new(&dir.state());
    let anchors = [
        host.load(ids[0]).unwrap().unwrap(),
        host.load(ids[1]).unwrap().unwrap(),
    ];
    assert!(anchors[0].byte_offset > 0);
    assert_ne!(anchors[0], anchors[1]);
    assert_eq!(last, Some(anchors[1]));
    assert_eq!(dir.open().shelf().selected().unwrap().id, Some(ids[1]));
    for (i, size, frame) in [(0, 45, 5), (1, 43, 13)] {
        assert_eq!(host.load_size(ids[i]).unwrap(), Some(size));
        let mut reopened = dir.open();
        assert_eq!(reopened.shelf().selected().unwrap().id, Some(ids[1 - i]));
        let commands = [Down, Select];
        let mut resumed = Panel::default();
        let actual = reopened
            .run(PROFILE, FONT, &Limits::embedded(), &mut resumed, commands)
            .unwrap();
        assert_eq!(actual, Some(anchors[i]));
        assert!(resumed.frames.last().unwrap() == &panel.frames[frame]);
    }
}

#[test]
fn only_a_presented_book_can_change_recent_order_and_history_is_optional() {
    let dir = Directory::new();
    dir.books();
    let mut library = dir.open();
    let second = library.shelf().books()[1].id;
    let limits = Limits::embedded();
    for fail_at in [3, 4] {
        let mut panel = Panel {
            fail_at,
            ..Panel::default()
        };
        assert!(matches!(
            library.run(PROFILE, FONT, &limits, &mut panel, [Down, Select, Right]),
            Err(Error::Display(_))
        ));
        library = dir.open();
        assert_eq!(
            library.shelf().selected().unwrap().id == second,
            fail_at == 4
        );
    }
    let recent = dir.state().join("recent.ids");
    fs::remove_file(&recent).unwrap();
    fs::create_dir(recent).unwrap();
    assert!(
        dir.open()
            .run(
                PROFILE,
                FONT,
                &limits,
                &mut Panel::default(),
                [Select, Right]
            )
            .unwrap()
            .is_some()
    );
}

#[test]
fn failed_turn_and_failed_apply_leave_prior_records_intact() {
    let dir = Directory::new();
    fs::write(dir.0.join("book.epub"), EPUB).unwrap();
    let mut library = dir.open();
    let id = library.shelf().selected().unwrap().id.unwrap();
    let mut host = FileHost::new(&dir.state());
    let start = ReadingPosition {
        chapter: Some(0),
        byte_offset: 0,
    };
    host.save(id, start).unwrap();
    host.save_size(id, 42).unwrap();

    for (fail_at, input) in [
        (3, &[Select, Right][..]),
        (5, &[Select, Menu, Right, Select][..]),
    ] {
        let mut panel = Panel {
            fail_at,
            ..Panel::default()
        };
        let trace = observe(&mut library);
        let result = library.run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut panel,
            input.iter().copied(),
        );
        assert!(matches!(result, Err(Error::Display(_))));
        let events = trace.borrow();
        assert!(events.iter().all(|e| e.1 == start));
        let expected = if fail_at == 3 {
            &[Cause::Open, Cause::Close][..]
        } else {
            &[Cause::Open, Cause::Hidden, Cause::Close][..]
        };
        assert_eq!(events.iter().map(|e| e.2).collect::<Vec<_>>(), expected);
        assert_eq!(host.load(id).unwrap(), Some(start));
        assert_eq!(host.load_size(id).unwrap(), Some(42));
    }

    // Make just the staging path unwritable, including for privileged test runners.
    fs::create_dir(dir.state().join("sizes").join(format!("{id}.new"))).unwrap();
    let result = library.run(
        PROFILE,
        FONT,
        &Limits::embedded(),
        &mut Panel::default(),
        [Select, Right, Menu, Right, Select, Right],
    );
    assert!(matches!(result, Err(Error::Store(_))));
    assert_ne!(host.load(id).unwrap(), Some(start));
    assert_eq!(host.load_size(id).unwrap(), Some(42));
}

#[test]
fn empty_broken_and_replaced_rows_never_open_a_different_book() {
    let dir = Directory::new();
    for expected in [1, 2] {
        let mut panel = Panel::default();
        let anchor = dir
            .open()
            .run(
                PROFILE,
                FONT,
                &Limits::embedded(),
                &mut panel,
                [Select, Back],
            )
            .unwrap();
        assert_eq!(anchor, None);
        assert_eq!(panel.frames.len(), expected);
        fs::write(dir.0.join("bad.epub"), b"bad").unwrap();
    }
    fs::remove_file(dir.0.join("bad.epub")).unwrap();
    dir.books();
    let mut library = dir.open();
    let books = library.shelf().books();
    fs::copy(&books[1].locations[0], &books[0].locations[0]).unwrap();
    let mut panel = Panel::default();
    let anchor = library
        .run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut panel,
            [Select, Back],
        )
        .unwrap();
    assert_eq!(anchor, None);
    assert_eq!(panel.frames.len(), 2);
    assert!(!dir.state().exists());
}

#[test]
fn progress_write_failure_after_refresh_stops_before_the_next_command() {
    let dir = Directory::new();
    fs::write(dir.0.join("book.epub"), EPUB).unwrap();
    let mut panel = Panel::default();
    let mut input = [Select, Right, Menu].into_iter();
    // The state directory becomes unavailable after the first page was read.
    let commands = input.by_ref().inspect(|command| {
        if *command == Right {
            if dir.state().exists() {
                fs::rename(dir.state(), dir.0.join("detached-state")).unwrap();
            }
            fs::write(dir.state(), b"blocked").unwrap();
        }
    });
    let result = dir
        .open()
        .run(PROFILE, FONT, &Limits::embedded(), &mut panel, commands);
    assert!(matches!(result, Err(Error::Store(_))));
    assert_eq!(input.next(), Some(Menu));
    assert_eq!(panel.frames.len(), 3);
    assert_eq!(fs::read(dir.state()).unwrap(), b"blocked");
}

type Trace = Rc<RefCell<Vec<(BookId, ReadingPosition, Cause)>>>;

fn observe(library: &mut Library) -> Trace {
    let trace = Trace::default();
    let sink = trace.clone();
    library.on_event(move |id, anchor, cause| sink.borrow_mut().push((id, anchor, cause)));
    trace
}

#[test]
fn tools_return_to_the_same_passage_and_aa_still_owns_its_arrows() {
    use Cause::*;
    let dir = Directory::new();
    fs::write(dir.0.join("book.epub"), EPUB).unwrap();
    let mut library = dir.open();
    let id = library.shelf().selected().unwrap().id.unwrap();
    let trace = observe(&mut library);
    let mut panel = Panel::default();
    let commands = [
        Select,
        Left,
        Right, // first boundary, then one real turn
        Up,
        Up,
        sinopia_core::controls::Command::Turn(Input::Next),
        Menu,
        Select,
        Back, // statistics
        Up,
        Down,
        Select,
        Back, // loading, dictionary, dismiss
        Menu,
        Up,
        Right,
        Select, // Aa reflow
        Back,
        Select,
        Back,
        Back, // shelf, same book, shelf, exit
    ];
    let saved = library
        .run(PROFILE, FONT, &Limits::embedded(), &mut panel, commands)
        .unwrap()
        .unwrap();
    let host = FileHost::new(&dir.state());
    assert_eq!(host.load(id).unwrap(), Some(saved));
    assert_eq!(host.load_size(id).unwrap(), Some(PROFILE.font_size + 1));
    let events = trace.borrow();
    assert_eq!(
        events.iter().map(|e| e.2).collect::<Vec<_>>(),
        [
            Open, Turn, Hidden, Shown, Hidden, Shown, Hidden, Reflow, Shown, Hidden, Shown, Hidden,
            Close
        ]
    );
    assert!(
        events[1..]
            .iter()
            .all(|&(book, anchor, _)| book == id && anchor == saved)
    );
    let frames = &panel.frames;
    assert_eq!(frames.len(), 17);
    assert!(frames[2] != frames[3] && frames[3] != frames[4]);
    assert!(frames[2] == frames[5] && frames[2] == frames[10]);
    assert!(frames[7] != frames[8] && frames[8] != frames[9] && frames[9] != frames[10]);
    assert!(frames[13] != frames[2] && frames[13] == frames[15]);

    let mut resumed = Panel::default();
    let anchor = dir
        .open()
        .run(PROFILE, FONT, &Limits::embedded(), &mut resumed, [Select])
        .unwrap();
    assert_eq!(anchor, Some(saved));
    assert!(resumed.frames[1] == frames[13]);
}

#[test]
fn cancel_and_menu_boundaries_do_not_save_or_turn() {
    let dir = Directory::new();
    fs::write(dir.0.join("book.epub"), EPUB).unwrap();
    let mut library = dir.open();
    let id = library.shelf().selected().unwrap().id.unwrap();
    let trace = observe(&mut library);
    let mut panel = Panel::default();
    library
        .run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut panel,
            [Select, Up, Down, Back, Up, Down, Down, Down, Down, Select],
        )
        .unwrap();
    // Three moves reach Back after Statistics, Dictionary and Notes & links.
    assert_eq!(panel.frames.len(), 10);
    assert!(panel.frames[1] == panel.frames[4] && panel.frames[4] == panel.frames[9]);
    assert_eq!(
        trace.borrow().iter().map(|e| e.2).collect::<Vec<_>>(),
        [
            Cause::Open,
            Cause::Hidden,
            Cause::Shown,
            Cause::Hidden,
            Cause::Shown,
            Cause::Close
        ]
    );
    let host = FileHost::new(&dir.state());
    assert_eq!(host.load(id).unwrap(), None);
    assert_eq!(host.load_size(id).unwrap(), None);
}

#[test]
fn failed_frames_never_publish_a_transition_or_switch_context() {
    use Cause::{Close, Hidden, Open, Shown};
    let dir = Directory::new();
    dir.books();
    // Library, first page, tools, page, library, next row, second page.
    for (fail_at, expected) in [
        (2, &[][..]),
        (3, &[Open, Close][..]),
        (4, &[Open, Hidden, Close][..]),
        (5, &[Open, Hidden, Shown, Close][..]),
        (7, &[Open, Hidden, Shown, Hidden, Close][..]),
        (0, &[Open, Hidden, Shown, Hidden, Close, Open, Close][..]),
    ] {
        let mut library = dir.open();
        let first = library.shelf().books()[0].id.unwrap();
        let second = library.shelf().books()[1].id.unwrap();
        let trace = observe(&mut library);

        let mut panel = Panel {
            fail_at,
            ..Panel::default()
        };
        let result = library.run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut panel,
            [Select, Up, Back, Back, Down, Select],
        );
        if fail_at == 0 {
            result.unwrap();
        } else {
            assert!(matches!(result, Err(Error::Display(_))));
        }
        let events = trace.borrow();
        assert_eq!(events.iter().map(|e| e.2).collect::<Vec<_>>(), expected);
        for (i, &(book, _, _)) in events.iter().enumerate() {
            assert_eq!(book, if i < 5 { first } else { second });
        }
    }
}

#[test]
fn full_aa_reflows_once_and_cancel_and_unchanged_apply_do_not_write() {
    use sinopia_core::{Publication, TextReader, TextStyle, View};
    use sinopia_device::typography::SANS;
    let dir = Directory::new();
    fs::write(dir.0.join("book.epub"), EPUB).unwrap();
    let mut library = dir.open();
    let id = library.shelf().selected().unwrap().id.unwrap();
    let trace = observe(&mut library);
    let mut panel = Panel::default();
    // Resize after customizing both spacing fields.
    let apply = [
        Select, Right, Menu, Down, Right, Down, Right, Down, Left, Up, Up, Up, Right, Select,
    ];
    let cancel = [Menu, Down, Left, Back];
    let unchanged = [Menu, Select];
    let commands = apply.into_iter().chain(cancel).chain(unchanged);
    let anchor = library
        .run(PROFILE, FONT, &Limits::embedded(), &mut panel, commands)
        .unwrap()
        .unwrap();
    let host = FileHost::new(&dir.state());
    assert!(anchor.byte_offset > 0);
    assert_eq!(host.load(id).unwrap(), Some(anchor));
    assert_eq!(host.load_size(id).unwrap(), Some(45));
    // A second legacy write would have rotated the first into a backup.
    assert!(!dir.state().join("sizes").join(format!("{id}.bak")).exists());
    let events = trace.borrow();
    assert_eq!(
        events.iter().map(|e| e.2).collect::<Vec<_>>(),
        [
            Cause::Open,
            Cause::Turn,
            Cause::Hidden,
            Cause::Reflow,
            Cause::Shown,
            Cause::Hidden,
            Cause::Shown,
            Cause::Hidden,
            Cause::Shown,
            Cause::Close
        ]
    );
    assert!(events[1..].iter().all(|e| e.1 == anchor));

    let mut expected = Limits::embedded().frame(480, 800).unwrap();
    let mut style = TextStyle::new(44);
    style.font_size += 1;
    style.margin += 1;
    style.line_gap -= 1;
    let mut reader = TextReader::from_publication(
        Publication::open(EPUB).unwrap().into(),
        0,
        SANS,
        &expected,
        style,
    )
    .unwrap();
    assert!(reader.try_restore_position(anchor).unwrap());
    reader.render(&mut expected);
    // The initial shelf is frame zero. Each command here changes the display.
    let after_cancel = apply.len() + cancel.len();
    for i in [apply.len(), after_cancel, after_cancel + unchanged.len()] {
        assert!(
            panel.frames[i] == expected.pixels(),
            "unexpected layout at frame {i}"
        );
    }
}

#[test]
fn rejected_face_refresh_keeps_default_layout_and_does_not_create_a_size_record() {
    let dir = Directory::new();
    fs::write(dir.0.join("book.epub"), EPUB).unwrap();
    let mut library = dir.open();
    let id = library.shelf().selected().unwrap().id.unwrap();
    let trace = observe(&mut library);
    let mut panel = Panel {
        fail_at: 6,
        ..Panel::default()
    };
    let result = library.run(
        PROFILE,
        FONT,
        &Limits::embedded(),
        &mut panel,
        [Select, Menu, Down, Right, Select],
    );
    assert!(matches!(result, Err(Error::Display(_))));
    assert_eq!(
        trace.borrow().iter().map(|e| e.2).collect::<Vec<_>>(),
        [Cause::Open, Cause::Hidden, Cause::Close]
    );
    let host = FileHost::new(&dir.state());
    assert_eq!(host.load_size(id).unwrap(), None);
    assert_eq!(host.load(id).unwrap(), None);
    let mut reopened = Panel::default();
    dir.open()
        .run(PROFILE, FONT, &Limits::embedded(), &mut reopened, [Select])
        .unwrap();
    assert!(reopened.frames[1] == panel.frames[1]);
}

#[path = "filesystem/actions.rs"]
mod actions;

#[path = "filesystem/direct.rs"]
mod direct;

#[path = "filesystem/navigation.rs"]
mod navigation;

#[path = "filesystem/notes.rs"]
mod notes;

#[path = "filesystem/overview.rs"]
mod overview;

#[path = "filesystem/recovery.rs"]
mod recovery;

#[path = "filesystem/review.rs"]
mod review;

#[path = "filesystem/touch.rs"]
mod touch;

#[path = "filesystem/turns.rs"]
mod turns;

#[test]
fn annotations_reopen_at_real_page_anchors_without_changing_resume_or_turns() {
    use sinopia_core::{Publication, TextReader, TextStyle};
    use sinopia_device::annotations::{Mark, Marks};
    use sinopia_kindle::{PW5, PW6};

    let source = lighthouse_log(100);
    for (profile, next) in [(PW5, PW6), (PW6, PW5)] {
        let dir = Directory::new();
        fs::write(dir.0.join("log.epub"), &source).unwrap();
        let limits = Limits {
            frame_bytes: 265_440,
            ..Limits::embedded()
        };
        let mut library = dir.open();
        let id = library.shelf().selected().unwrap().id.unwrap();
        let anchor = library
            .run(
                profile,
                FONT,
                &limits,
                &mut Panel::default(),
                [Select, Right],
            )
            .unwrap()
            .unwrap();
        drop(library);
        assert!(anchor.byte_offset > 0);
        let totals = overview::counts(&dir);
        assert_eq!(totals.2, 1);

        let book = Rc::new(Publication::with_limits(&source[..], limits.epub).unwrap());
        let open = |p: Profile, size| {
            TextReader::from_publication(
                book.clone(),
                0,
                FONT,
                &limits.frame(p.width, p.height).unwrap(),
                TextStyle::new(size),
            )
            .unwrap()
        };
        let mut reader = open(profile, profile.font_size);
        assert!(reader.try_turn(Input::Next).unwrap());
        assert_eq!(reader.position(), anchor);
        let excerpt: String = reader.page_text().chars().take(12).collect();
        assert!(!excerpt.trim().is_empty());
        let mut marks = Marks::load(&dir.state(), id).unwrap();
        let bookmark = Mark {
            start: anchor,
            end: None,
            excerpt,
        };
        marks.add(bookmark.clone()).unwrap();
        marks
            .add(Mark {
                end: Some(anchor.byte_offset + bookmark.excerpt.len() as u64),
                ..bookmark.clone()
            })
            .unwrap();
        drop(marks);

        fs::rename(dir.0.join("log.epub"), dir.0.join("renamed.epub")).unwrap();
        let reopened = dir.open().shelf().selected().unwrap().id.unwrap();
        let mut marks = Marks::load(&dir.state(), reopened).unwrap();
        let highlight = &marks.entries()[1];
        let mut reflowed = open(next, next.font_size + 4);
        assert!(reflowed.restore_position(highlight.start));
        let base = reflowed.page_range().start;
        let range =
            highlight.start.byte_offset as usize - base..highlight.end.unwrap() as usize - base;
        assert_eq!(&reflowed.page_text()[range], highlight.excerpt);
        marks.remove(1).unwrap();
        assert_eq!(Marks::load(&dir.state(), id).unwrap().entries(), [bookmark]);
        assert_eq!(FileHost::new(&dir.state()).load(id).unwrap(), Some(anchor));
        assert_eq!(overview::counts(&dir), totals);
    }
}

#[test]
fn passages_exchange_reflows_and_acknowledges_jump_without_turning() {
    use sinopia_core::touch::{Direction, Gesture};
    use sinopia_device::annotations::{Mark, Marks};
    use sinopia_kindle::Event::{Command, Touch};
    let dir = Directory::new();
    fs::write(dir.0.join("book.epub"), EPUB).unwrap();
    let mut library = dir.open();
    let id = library.shelf().selected().unwrap().id.unwrap();
    let mut panel = Panel::default();
    let anchor = library
        .run_inputs(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut panel,
            [
                Command(Select),
                Touch(Gesture::Swipe(Direction::Up)),
                Command(Select),
                Command(Right),
            ],
        )
        .unwrap()
        .unwrap();
    let mut saved = Marks::load(&dir.state(), id).unwrap();
    let first = saved.entries()[0].start;
    assert_ne!(anchor, first);
    let mut desktop = Marks::load(&dir.0.join("desktop"), id).unwrap();
    desktop.import_from(&saved).unwrap();
    desktop
        .add(Mark {
            start: first,
            end: Some(first.byte_offset + 3),
            excerpt: "The".into(),
        })
        .unwrap();
    saved.import_from(&desktop).unwrap();
    // The sixth frame is the requested jump, after the shelf, the page,
    // the passages panel and two focus moves. A failed refresh must
    // leave the last acknowledged position intact on disk.
    let mut rejected = Panel {
        fail_at: 6,
        ..Panel::default()
    };
    let commands = [Select, Down, Down, Down, Select];
    let result = dir
        .open()
        .run(PROFILE, FONT, &Limits::embedded(), &mut rejected, commands);
    assert!(matches!(result, Err(Error::Display(_))));
    assert_eq!(FileHost::new(&dir.state()).load(id).unwrap(), Some(anchor));
    let observed = Rc::new(RefCell::new(Vec::new()));
    let log = observed.clone();
    let mut resumed = dir.open();
    resumed.on_event(move |_, _, cause| log.borrow_mut().push(cause));
    let mut panel = Panel::default();
    let end = resumed
        .run(
            Profile {
                font_size: 32,
                ..PROFILE
            },
            FONT,
            &Limits::embedded(),
            &mut panel,
            commands,
        )
        .unwrap()
        .unwrap();
    assert_eq!(end, first);
    assert_eq!(FileHost::new(&dir.state()).load(id).unwrap(), Some(first));
    assert_eq!(
        observed.borrow().as_slice(),
        [
            Cause::Open,
            Cause::Hidden,
            Cause::Jump,
            Cause::Shown,
            Cause::Close
        ]
    );
}

#[test]
fn removing_an_imported_highlight_requires_confirmation_and_never_moves_the_reader() {
    use sinopia_core::touch::Gesture;
    use sinopia_device::annotations::{Mark, Marks};
    use sinopia_kindle::Event::{Command, Touch};
    for by_touch in [false, true] {
        let dir = Directory::new();
        fs::write(dir.0.join("book.epub"), EPUB).unwrap();
        let mut library = dir.open();
        let id = library.shelf().selected().unwrap().id.unwrap();
        let anchor = library
            .run(
                PROFILE,
                FONT,
                &Limits::embedded(),
                &mut Panel::default(),
                [Select, Right],
            )
            .unwrap()
            .unwrap();
        let start = ReadingPosition {
            chapter: Some(0),
            byte_offset: 0,
        };
        assert_ne!(anchor, start);
        let bookmark = Mark {
            start,
            end: None,
            excerpt: "The".into(),
        };
        let highlight = Mark {
            end: Some(3),
            ..bookmark.clone()
        };
        let mut saved = Marks::load(&dir.state(), id).unwrap();
        saved.replace_with([&bookmark, &highlight]).unwrap();
        let open = [Command(Select), Command(Down), Command(Down), Command(Down)];
        // The third row on a four-row panel at 480 × 800 is the highlight.
        let request = if by_touch {
            Touch(Gesture::Hold(240, 448))
        } else {
            Command(Right)
        };
        // Enter alone accepts Cancel. Back closes the original panel.
        dir.open()
            .run_inputs(
                PROFILE,
                FONT,
                &Limits::embedded(),
                &mut Panel::default(),
                open.into_iter()
                    .chain([request, Command(Select), Command(Back)]),
            )
            .unwrap();
        assert_eq!(
            Marks::load(&dir.state(), id).unwrap().entries(),
            saved.entries()
        );
        let mut library = dir.open();
        let observed = Rc::new(RefCell::new(Vec::new()));
        let log = observed.clone();
        library.on_event(move |_, _, cause| log.borrow_mut().push(cause));
        let confirm = if by_touch {
            Touch(Gesture::Tap(240, 448))
        } else {
            Command(Select)
        };
        let shown = library
            .run_inputs(
                PROFILE,
                FONT,
                &Limits::embedded(),
                &mut Panel::default(),
                open.into_iter().chain([request, Command(Down), confirm]),
            )
            .unwrap();
        assert_eq!(shown, Some(anchor));
        assert_eq!(FileHost::new(&dir.state()).load(id).unwrap(), Some(anchor));
        assert_eq!(Marks::load(&dir.state(), id).unwrap().entries(), [bookmark]);
        assert_eq!(
            observed.borrow().as_slice(),
            [Cause::Open, Cause::Hidden, Cause::Shown, Cause::Close]
        );
    }
}
