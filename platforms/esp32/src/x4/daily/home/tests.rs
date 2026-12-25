use super::*;
use crate::x4::input::Contact;
use sinopia_core::touch::Direction;

fn frame() -> Frame {
    Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap()
}

const NEXT: Event = Event::Button(Button::Page(Input::Next));
const PREV: Event = Event::Button(Button::Page(Input::Previous));
const SELECT: Event = Event::Button(Button::Middle);
const BACK: Event = Event::Button(Button::HoldMiddle);

#[test]
fn touch_replay_uses_one_release_for_each_destination() {
    for current in [false, true] {
        let mut home = Home::new(current);
        let resume = if current {
            Action::Continue
        } else {
            Action::None
        };
        for (x, y, expected) in [
            (240u16, 240u16, resume),
            (240, 526, resume),
            (
                240,
                434,
                if current {
                    Action::Statistics
                } else {
                    Action::None
                },
            ),
            (128, 646, Action::Library),
            (340, 646, Action::Settings),
            (320, 16, Action::None),
            (388, 50, Action::None),
            (455, 83, Action::None),
        ] {
            let mut contact = Contact::default();
            let [xl, xh] = x.to_le_bytes();
            let [yl, yh] = y.to_le_bytes();
            assert_eq!(contact.report(&[0x81, 0, xl, xh, yl, yh, 0, 0, 0], 0), None);
            assert_eq!(home.input(contact.report(&[0x80], 80).unwrap()), expected);
            assert_eq!(contact.report(&[0x80], 90), None);
        }
    }
}

#[test]
fn page_keys_skip_unavailable_continue_and_stop_at_settings() {
    for current in [false, true] {
        let mut home = Home::new(current);
        assert_eq!(
            home.input(SELECT),
            if current {
                Action::Continue
            } else {
                Action::Library
            }
        );
        if current {
            assert_eq!(home.input(PREV), Action::Redraw);
        }
        let sequence = [
            Action::Statistics,
            Action::Continue,
            Action::Library,
            Action::Settings,
        ];
        let actions = &sequence[if current { 0 } else { 2 }..];
        assert_eq!(home.input(PREV), Action::None);
        for (i, &action) in actions.iter().enumerate() {
            if i != 0 {
                assert_eq!(home.input(NEXT), Action::Redraw);
            }
            assert_eq!(home.input(SELECT), action);
        }
        assert_eq!(home.input(NEXT), Action::None);
        assert_eq!(
            home.input(BACK),
            if current {
                Action::Continue
            } else {
                Action::None
            }
        );
        for &action in actions.iter().rev().skip(1) {
            assert_eq!(home.input(PREV), Action::Redraw);
            assert_eq!(home.input(SELECT), action);
        }
    }
}

#[test]
fn edges_are_live_but_gutters_labels_and_unrelated_events_are_inert() {
    let mut home = Home::new(true);
    for (Rect(x, y, w, h), action) in TARGETS.into_iter().chain([(JACKET, Action::Continue)]) {
        let tap = |x: usize, y: usize| Event::Touch(Gesture::Tap(x as u16, y as u16));
        for px in [x, x + w - 1] {
            for py in [y, y + h - 1] {
                assert_eq!(home.input(tap(px, py)), action);
                assert_eq!(home.input(tap(x - 1, py)), Action::None);
                assert_eq!(home.input(tap(x + w, py)), Action::None);
                assert_eq!(home.input(tap(px, y - 1)), Action::None);
                assert_eq!(home.input(tap(px, y + h)), Action::None);
            }
        }
    }
    for event in [
        Event::Touch(Gesture::Tap(128, 386)),
        Event::Touch(Gesture::Tap(240, 750)),
        Event::Touch(Gesture::Tap(u16::MAX, u16::MAX)),
        Event::Touch(Gesture::Hold(388, 50)),
        Event::Touch(Gesture::Swipe(Direction::Left)),
        Event::Button(Button::Tools),
        Event::Sleep,
        Event::Wake,
        Event::Poll,
    ] {
        assert_eq!(home.input(event), Action::None);
    }
    assert_eq!(home.input(SELECT), Action::Continue);
}

#[test]
fn first_use_never_displays_stale_totals_or_a_placeholder_book() {
    let empty = Home::new(false);
    let mut f = frame();
    let pixels = f.pixels().as_ptr();
    empty.draw(&mut f, None, 0, 0, None).unwrap();
    let first = f.pixels().to_vec();
    assert_eq!(first.len(), 48_000);
    assert_eq!(f.gray_at(29, 600), 0); // Library focus
    Home::new(true)
        .draw(
            &mut f,
            Some("The Tide Clock"),
            1_925_000,
            37,
            Some("A. Writer"),
        )
        .unwrap();
    assert!(f.pixels() != first);
    assert_eq!(f.gray_at(29, 600), 255);
    assert_eq!(f.gray_at(29, 500), 0);
    empty
        .draw(
            &mut f,
            Some("The Tide Clock"),
            u64::MAX,
            u64::MAX,
            Some("A. Writer"),
        )
        .unwrap();
    assert!(f.pixels() == first);
    assert_eq!(pixels, f.pixels().as_ptr());
    assert!(core::mem::size_of::<Home>() <= core::mem::size_of::<Frame>() + 16);
}

#[test]
fn time_and_turns_are_independent_and_stay_in_their_columns() {
    let home = Home::new(true);
    let mut f = frame();
    home.draw(&mut f, Some("River"), 0, 0, None).unwrap();
    let initial = f.pixels().to_vec();
    for (time, turns, region) in [(u64::MAX, 0, 126..290), (0, u64::MAX, 290..454)] {
        home.draw(&mut f, Some("River"), time, turns, None).unwrap();
        let mut changed = false;
        for (i, (&new, &old)) in f.pixels().iter().zip(&initial).enumerate() {
            let diff = new ^ old;
            if diff == 0 {
                continue;
            }
            changed = true;
            assert!((394..440).contains(&(i / 60)));
            for bit in 0..8 {
                if diff & (0x80 >> bit) != 0 {
                    assert!(region.contains(&(i % 60 * 8 + bit)));
                }
            }
        }
        assert!(changed);
    }
}

#[test]
fn long_unicode_titles_are_bounded_to_the_jacket_and_missing_metadata_is_safe() {
    let home = Home::new(true);
    let mut f = frame();
    home.draw(&mut f, None, 0, 0, None).unwrap();
    let original = f.pixels().to_vec();
    home.draw(&mut f, Some(" \n\t\u{202e}\u{feff}"), 0, 0, None)
        .unwrap();
    assert!(f.pixels() == original);
    for text in [
        "L’été à la mer ".repeat(1000),
        "W".repeat(4000),
        "e\u{301}".repeat(4096),
    ] {
        home.draw(&mut f, Some(&text), 0, 0, None).unwrap();
        assert!(f.pixels() != original);
        for (i, (&new, &old)) in f.pixels().iter().zip(&original).enumerate() {
            if new != old {
                assert!((150..270).contains(&(i / 60)));
                assert!((8..55).contains(&(i % 60)));
            }
        }
    }
}

#[test]
fn incompatible_frames_are_untouched() {
    for mut f in [
        Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap(),
        Frame::new(480, 800, 384_000).unwrap(),
    ] {
        f.set_gray(1, 1, 0);
        assert_eq!(
            Home::new(false)
                .draw(&mut f, None, 0, 0, None)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(f.gray_at(1, 1), 0);
    }
}

#[test]
fn catalog_and_stats_keep_existing_key_order() {
    for has_book in [true, false] {
        let mut home = Home::new(has_book).connected(true);
        let expected = if cfg!(feature = "catalog") {
            Action::Catalog
        } else {
            Action::None
        };
        assert_eq!(home.input(Event::Touch(Gesture::Tap(240, 766))), expected);
        if has_book {
            assert_eq!(home.input(NEXT), Action::Redraw);
        }
        assert_eq!(home.input(SELECT), Action::Library);
        assert_eq!(home.input(NEXT), Action::Redraw);
        assert_eq!(home.input(SELECT), Action::Settings);
        if cfg!(feature = "catalog") {
            assert_eq!(home.input(NEXT), Action::Redraw);
            assert_eq!(home.input(SELECT), Action::Catalog);
        }
        assert_eq!(home.input(NEXT), Action::None);
        assert_eq!(
            home.input(SELECT),
            if home.online {
                Action::Catalog
            } else {
                Action::Settings
            }
        );
        assert_eq!(
            home.input(Event::Touch(Gesture::Tap(388, 50))),
            Action::None
        );
    }
}

fn cover() -> Frame {
    let mut cover = Frame::with_format(144, 224, PixelFormat::Mono1, 4032).unwrap();
    for (y, row) in cover.rows_mut().enumerate() {
        for (x, value) in row.iter_mut().enumerate() {
            *value = (x + y * 13) as u8;
        }
    }
    cover
}

#[test]
fn cover_is_copied_exactly_and_redraws_keep_title_and_author_outside_it() {
    let cover = cover();
    let data = cover.pixels().as_ptr();
    let home = Home::new(true)
        .with_cover(Some(cover.into()))
        .connected(true);
    assert_eq!(home.cover.as_ref().unwrap().pixels().as_ptr(), data);
    let mut f = frame();
    let long = "À la mer, l’été ".repeat(10_000);
    for (title, author) in [("A", "B"), (long.as_str(), "B"), ("A", long.as_str())] {
        home.draw(&mut f, Some(title), 120000, 512, Some(author))
            .unwrap();
        for (src, dst) in home
            .cover
            .as_ref()
            .unwrap()
            .pixels()
            .as_chunks::<18>()
            .0
            .iter()
            .zip(f.pixels().chunks_exact(f.stride()).skip(132))
        {
            assert_eq!(src, &dst[4..22]);
        }
    }
    let old = f.pixels().to_vec();
    home.draw(&mut f, Some("A"), 120000, 512, None).unwrap();
    assert_ne!(old, f.pixels());
    for (i, (&new, &old)) in f.pixels().iter().zip(&old).enumerate() {
        if new != old {
            assert!((176..358).contains(&(i / 60)));
            assert!((25..57).contains(&(i % 60)));
        }
    }
}

#[test]
fn incompatible_art_and_unavailable_metadata_use_jacket_without_generated_filenames() {
    let mut f = frame();
    Home::new(true).draw(&mut f, None, 0, 0, None).unwrap();
    let blank = f.pixels().to_vec();
    for art in [frame(), Frame::new(144, 224, 144 * 224).unwrap()] {
        let home = Home::new(true).with_cover(Some(art.into()));
        assert!(home.cover.is_none());
        for title in ["a23456789abcdeff", "a23456789abcdeff.epub"] {
            home.draw(&mut f, Some(title), 0, 0, None).unwrap();
            assert!(f.pixels() == blank);
        }
        home.draw(&mut f, None, 0, 0, Some("Author")).unwrap();
        assert!(f.pixels() != blank);
    }
    assert!(
        Home::new(false)
            .with_cover(Some(cover().into()))
            .cover
            .is_none()
    );
}
