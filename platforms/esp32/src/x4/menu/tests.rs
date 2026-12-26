use super::*;
use crate::x4::input::Contact;
use sinopia_core::touch::Direction;

const NEXT: Event = Event::Button(Button::Page(Input::Next));
const PREVIOUS: Event = Event::Button(Button::Page(Input::Previous));
const SELECT: Event = Event::Button(Button::Middle);
const BACK: Event = Event::Button(Button::HoldMiddle);

// Independent of layout constants so board and simulator replay points stay valid.
const CENTERS: [(u16, u16, Action); 9] = [
    (96, 48, Action::Marks),
    (280, 48, Action::Contents),
    (240, 160, Action::Library),
    (240, 276, Action::Typography),
    (240, 392, Action::Tools),
    (240, 508, Action::Light),
    (128, 628, Action::Sleep),
    (352, 628, Action::Close),
    (240, 720, Action::Home),
];

fn frame() -> Frame {
    Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap()
}

fn tap(x: u16, y: u16) -> Event {
    Event::Touch(Gesture::Tap(x, y))
}

#[test]
fn one_release_selects_each_destination_directly() {
    let mut contact = Contact::default();
    for (x, y, expected) in CENTERS.into_iter().chain([(420, 54, Action::Close)]) {
        let mut menu = Menu::default();
        let [xl, xh] = x.to_le_bytes();
        let [yl, yh] = y.to_le_bytes();
        assert_eq!(contact.report(&[0x81, 0, xl, xh, yl, yh, 0, 0, 0], 0), None);
        assert_eq!(menu.input(contact.report(&[0x80], 100).unwrap()), expected);
        assert_eq!(contact.report(&[0x80], 110), None);
    }
}

#[test]
fn page_keys_reach_every_target_and_stop_at_the_ends() {
    let mut menu = Menu::default();
    assert_eq!(menu.input(PREVIOUS), Action::Redraw);
    assert_eq!(menu.input(PREVIOUS), Action::Redraw);
    assert_eq!(menu.input(PREVIOUS), Action::None);
    for (i, (_, _, action)) in CENTERS.into_iter().enumerate() {
        if i > 0 {
            assert_eq!(menu.input(NEXT), Action::Redraw);
        }
        assert_eq!(menu.input(SELECT), action);
        assert_eq!(menu.input(BACK), Action::Close);
    }
    assert_eq!(menu.input(NEXT), Action::None);
    for (_, _, action) in CENTERS.into_iter().rev().skip(1) {
        assert_eq!(menu.input(PREVIOUS), Action::Redraw);
        assert_eq!(menu.input(SELECT), action);
    }
}

#[test]
fn controls_include_visible_edges_and_leave_clear_gutters() {
    let mut menu = Menu::default();
    for t in TARGETS.into_iter().chain([DISMISS]) {
        let (left, top) = (t.x as u16, t.y as u16);
        let (right, bottom) = (left + t.width as u16 - 1, top + t.height as u16 - 1);
        for x in [left, right] {
            for y in [top, bottom] {
                assert_eq!(menu.input(tap(x, y)), t.action);
                assert_eq!(menu.input(tap(x, top - 1)), Action::None);
                assert_eq!(menu.input(tap(x, bottom + 1)), Action::None);
                assert_eq!(menu.input(tap(left - 1, y)), Action::None);
                assert_eq!(menu.input(tap(right + 1, y)), Action::None);
            }
        }
    }
}

#[test]
fn hints_and_unrelated_events_never_activate_the_focused_sleep_control() {
    let mut menu = Menu::default();
    for _ in 0..4 {
        menu.input(NEXT);
    }
    for event in [
        tap(0, 0),
        tap(240, 628),
        tap(20, 719),
        tap(462, 719),
        tap(240, 763),
        tap(480, 400),
        tap(240, 800),
        tap(u16::MAX, u16::MAX),
        Event::Touch(Gesture::Hold(128, 628)),
        Event::Touch(Gesture::Swipe(Direction::Left)),
        Event::Button(Button::Tools),
        Event::Sleep,
        Event::Wake,
        Event::Poll,
    ] {
        assert_eq!(menu.input(event), Action::None);
    }
    assert_eq!(menu.input(SELECT), Action::Sleep);
}

#[test]
fn moving_focus_inverts_only_the_old_and_new_targets_in_the_same_frame() {
    let mut menu = Menu::default();
    let mut screen = frame();
    assert_eq!(screen.pixels().len(), 48_000);
    let ptr = screen.pixels().as_ptr();
    menu.draw(&mut screen).unwrap();
    let original = screen.pixels().to_vec();
    for target in &TARGETS[3..] {
        assert_eq!(menu.input(NEXT), Action::Redraw);
        menu.draw(&mut screen).unwrap();
        assert_eq!(screen.pixels().as_ptr(), ptr);
        for (offset, (&before, &after)) in original.iter().zip(screen.pixels()).enumerate() {
            let (x, y) = (offset % 60 * 8, offset / 60);
            let changed = TARGETS[2].contains(x, y) || target.contains(x, y);
            assert_eq!(after, if changed { !before } else { before }, "at {x},{y}");
        }
    }
    // No stale pixels from the previous overlay or the host's page.
    screen.rows_mut().for_each(|row| row.fill(0));
    Menu::default().draw(&mut screen).unwrap();
    assert!(screen.pixels() == original);
}

#[test]
fn every_destination_has_visible_ink_and_the_labels_clear_the_chevrons() {
    let mut screen = frame();
    Menu::default().draw(&mut screen).unwrap();
    for (i, row) in TARGETS.iter().enumerate() {
        let background = if i == 2 { 0 } else { 255 };
        let ink = |x, y| screen.gray_at(x, y) != background;
        let visible =
            |left, right, top, bottom| (top..bottom).any(|y| (left..right).any(|x| ink(x, y)));
        if i == 0 {
            assert!(visible(30, 172, 28, 75));
        } else if i == 1 {
            assert!(visible(210, 350, 28, 75));
        } else if i <= 5 {
            assert!(visible(36, 104, row.y, row.y + 104));
            assert!(visible(118, 400, row.y + 24, row.y + 80));
            assert!(!visible(118, 400, row.y + 4, row.y + 20));
            assert!(!visible(118, 400, row.y + 84, row.y + 100));
            assert!(!visible(400, 418, row.y, row.y + 104));
            assert!(visible(420, 440, row.y, row.y + 104));
        } else if i == 8 {
            assert!(visible(64, 168, 698, 742));
        } else {
            assert!(visible(row.x + 56, row.x + 152, row.y + 20, row.y + 68));
        }
    }
}

#[test]
fn incompatible_frames_are_rejected_without_painting() {
    for mut screen in [
        Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap(),
        Frame::new(480, 800, 384_000).unwrap(),
    ] {
        screen.set_gray(0, 0, 0);
        let err = Menu::default().draw(&mut screen).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(screen.gray_at(0, 0), 0);
    }
}

#[test]
fn sync_and_home_have_separate_visible_button_bounds_when_connected() {
    let mut menu = Menu::new(true);
    let mut screen = frame();
    menu.draw(&mut screen).unwrap();
    for button in &CONNECTED[8..] {
        for x in button.x..button.x + button.width {
            assert_eq!(screen.gray_at(x, button.y), 0);
            assert_eq!(screen.gray_at(x, button.y + button.height - 1), 0);
        }
    }
    assert_eq!(screen.gray_at(256, 720), 255);
    assert_eq!(menu.input(tap(240, 720)), Action::Home);
    assert_eq!(menu.input(tap(256, 720)), Action::None);
    assert_eq!(menu.input(tap(360, 720)), Action::Sync);
    assert_eq!(Menu::default().input(tap(360, 720)), Action::Home);
    for _ in 3..CONNECTED.len() {
        assert_eq!(menu.input(NEXT), Action::Redraw);
    }
    menu.draw(&mut screen).unwrap();
    assert_eq!(menu.input(SELECT), Action::Sync);
}
