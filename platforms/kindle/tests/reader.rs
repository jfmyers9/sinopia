use sinopia_core::{
    BookId, Display, Frame, FrameError, Input, PixelFormat, ProgressStore, ReadingPosition,
    controls::{Cause, Command::*},
};
use sinopia_kindle::{Error, Host, PW5, PW6, Profile};
use sinopia_reader::Limits;

const BOOK: &[u8] = include_bytes!("../../../examples/the-tide-clock.epub");
const FONT: &[u8] =
    include_bytes!("../../../crates/sinopia-core/tests/fixtures/LiberationSerif-Regular.ttf");
const SMALL: Profile = Profile {
    width: 320,
    height: 420,
    font_size: 26,
};

#[derive(Default)]
struct Store {
    position: Option<(BookId, ReadingPosition)>,
    size: Option<(BookId, u16)>,
    writes: usize,
    events: Vec<(ReadingPosition, Cause)>,
    fail_save: bool,
}

impl ProgressStore for Store {
    type Error = &'static str;
    fn load(&self, book: BookId) -> Result<Option<ReadingPosition>, Self::Error> {
        Ok(self.position.filter(|p| p.0 == book).map(|p| p.1))
    }
    fn save(&mut self, book: BookId, position: ReadingPosition) -> Result<(), Self::Error> {
        if self.fail_save {
            return Err("write failed");
        }
        self.position = Some((book, position));
        self.writes += 1;
        Ok(())
    }
}

impl Host for Store {
    fn load_size(&self, book: BookId) -> Result<Option<u16>, Self::Error> {
        Ok(self.size.filter(|p| p.0 == book).map(|p| p.1))
    }
    fn save_size(&mut self, book: BookId, size: u16) -> Result<(), Self::Error> {
        self.size = Some((book, size));
        self.writes += 1;
        Ok(())
    }
    fn event(&mut self, _: BookId, anchor: ReadingPosition, cause: Cause) {
        self.events.push((anchor, cause));
    }
}

#[derive(Default)]
struct Panel {
    count: usize,
    fail_at: usize,
    buffer: Option<*const u8>,
}

impl Display for Panel {
    type Error = &'static str;
    fn present(&mut self, frame: &Frame) -> Result<(), Self::Error> {
        self.count += 1;
        let pixels = frame.pixels();
        assert_eq!(*self.buffer.get_or_insert(pixels.as_ptr()), pixels.as_ptr());
        assert!(pixels.iter().any(|&p| p != 255));
        if self.count == self.fail_at {
            return Err("refresh failed");
        }
        Ok(())
    }
}

#[test]
fn directional_controls_preserve_an_interior_anchor_and_close_once() {
    let mut store = Store::default();
    let mut panel = Panel::default();
    // Ignore the first backward turn and a direct page gesture inside Aa.
    let mut input = [
        Left,
        Right,
        Select,
        Turn(Input::Next),
        Right,
        Down,
        Select,
        Back,
        Right,
    ]
    .into_iter();
    let saved = SMALL
        .run(
            BOOK,
            FONT,
            &Limits::embedded(),
            &mut panel,
            &mut store,
            &mut input,
        )
        .unwrap();
    assert_eq!(input.next(), Some(Right));
    assert_eq!(panel.count, 6);
    assert!(saved.byte_offset > 0);
    let (id, position) = store.position.unwrap();
    assert_eq!(position, saved);
    assert_eq!(store.size, Some((id, 27)));
    assert_eq!(store.writes, 2);
    let start = ReadingPosition {
        chapter: Some(0),
        byte_offset: 0,
    };
    assert_eq!(
        store.events,
        [
            (start, Cause::Open),
            (saved, Cause::Turn),
            (saved, Cause::Hidden),
            (saved, Cause::Reflow),
            (saved, Cause::Shown),
            (saved, Cause::Close),
        ]
    );

    store.events.clear();
    let mut panel = Panel::default();
    let resumed = SMALL
        .run(
            BOOK,
            FONT,
            &Limits::embedded(),
            &mut panel,
            &mut store,
            [Menu, Left, Back],
        )
        .unwrap();
    assert_eq!(resumed, saved);
    assert_eq!(panel.count, 4);
    assert_eq!(store.writes, 2);
    assert_eq!(
        store.events,
        [
            (saved, Cause::Open),
            (saved, Cause::Hidden),
            (saved, Cause::Shown),
            (saved, Cause::Close),
        ]
    );
}

#[test]
fn both_profiles_enforce_the_native_payload_before_opening_the_book() {
    for (profile, gray, mono) in [(PW5, 2_036_928, 255_440), (PW6, 2_123_520, 265_440)] {
        for (format, bytes) in [(PixelFormat::Gray8, gray), (PixelFormat::Mono1, mono)] {
            let mut limits = Limits {
                format,
                frame_bytes: bytes - 1,
                ..Limits::embedded()
            };
            let mut panel = Panel::default();
            let mut store = Store::default();
            let error = profile
                .run(&[][..], FONT, &limits, &mut panel, &mut store, [])
                .unwrap_err();
            assert!(
                matches!(error, Error::Frame(FrameError::OverBudget {required, budget})
                if (required, budget) == (bytes, bytes - 1))
            );
            assert_eq!(panel.count, 0);
            assert!(store.events.is_empty());
            limits.frame_bytes = bytes;
            profile
                .run(BOOK, FONT, &limits, &mut panel, &mut store, [Back])
                .unwrap();
            assert_eq!(panel.count, 1);
            assert_eq!(store.writes, 0);
        }
    }
}

#[test]
fn failed_refresh_never_commits_a_turn_or_size() {
    for fail_at in [1, 2, 5] {
        let mut panel = Panel {
            fail_at,
            ..Panel::default()
        };
        let mut store = Store::default();
        let result = SMALL.run(
            BOOK,
            FONT,
            &Limits::embedded(),
            &mut panel,
            &mut store,
            [Turn(Input::Next), Menu, Right, Select, Right],
        );
        assert!(matches!(result, Err(Error::Display("refresh failed"))));
        assert_eq!(panel.count, fail_at);
        assert_eq!(store.writes, usize::from(fail_at == 5));
        assert!(store.size.is_none());
        let causes: Vec<_> = store.events.iter().map(|e| e.1).collect();
        match fail_at {
            1 => assert!(causes.is_empty()),
            2 => {
                assert_eq!(causes, [Cause::Open, Cause::Close]);
                assert_eq!(store.events[0].0, store.events[1].0);
            }
            _ => assert_eq!(
                causes,
                [Cause::Open, Cause::Turn, Cause::Hidden, Cause::Close]
            ),
        }
    }
}

#[test]
fn failed_write_closes_at_the_displayed_anchor_and_stops_input() {
    let mut store = Store {
        fail_save: true,
        ..Store::default()
    };
    let mut panel = Panel::default();
    let result = SMALL.run(
        BOOK,
        FONT,
        &Limits::embedded(),
        &mut panel,
        &mut store,
        [Right, Right],
    );
    assert!(matches!(result, Err(Error::Store("write failed"))));
    assert_eq!(panel.count, 2);
    assert_eq!(store.events[1].1, Cause::Turn);
    assert_eq!(store.events[2], (store.events[1].0, Cause::Close));
}

#[test]
fn stale_progress_and_unusable_size_fall_back_without_rewriting_either() {
    let id = sinopia_core::Publication::open(BOOK).unwrap().book_id();
    let mut store = Store {
        position: Some((
            id,
            ReadingPosition {
                chapter: Some(1),
                byte_offset: u64::MAX,
            },
        )),
        size: Some((id, u16::MAX)),
        ..Store::default()
    };
    let mut panel = Panel::default();
    let mut limits = Limits::embedded();
    limits.epub.spine_items = 1;
    assert!(matches!(
        SMALL.run(BOOK, FONT, &limits, &mut panel, &mut store, []),
        Err(Error::Book(sinopia_core::EpubError::Limit))
    ));
    assert_eq!(panel.count, 0);
    let anchor = SMALL
        .run(BOOK, FONT, &Limits::embedded(), &mut panel, &mut store, [])
        .unwrap();
    assert_eq!(
        anchor,
        ReadingPosition {
            chapter: Some(0),
            byte_offset: 0
        }
    );
    assert_eq!(store.writes, 0);
}
