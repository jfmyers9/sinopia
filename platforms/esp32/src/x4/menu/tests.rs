use super::*;
use crate::x4::input::Contact;
use sinopia_core::touch::Direction;

const NEXT: Event = Event::Button(Button::Page(Input::Next));
const PREVIOUS: Event = Event::Button(Button::Page(Input::Previous));
const SELECT: Event = Event::Button(Button::Middle);
const BACK: Event = Event::Button(Button::HoldMiddle);

// Independent of layout constants so board and simulator replay points stay valid.
const CENTERS: [(u16, u16, Action); 9] = [
    (92, 475, Action::Contents),
    (240, 475, Action::Marks),
    (388, 475, Action::Typography),
    (92, 595, Action::Light),
    (240, 595, Action::Stats),
    (388, 595, Action::Tools),
    (92, 726, Action::Library),
    (240, 726, Action::Sleep),
    (388, 726, Action::Close),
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
fn page_keys_reach_every_target_and_wrap_without_selecting() {
    let mut menu = Menu::default();

    for (i, (_, _, action)) in CENTERS.into_iter().enumerate() {
        if i > 0 {
            assert_eq!(menu.input(NEXT), Action::Redraw);
        }
        assert_eq!(menu.input(SELECT), action);
        assert_eq!(menu.input(BACK), Action::Close);
    }
    assert_eq!(menu.input(NEXT), Action::Redraw);
    for (_, _, action) in CENTERS.into_iter().rev() {
        assert_eq!(menu.input(PREVIOUS), Action::Redraw);
        assert_eq!(menu.input(SELECT), action);
    }
}

#[test]
fn controls_include_visible_edges_and_leave_clear_gutters() {
    let mut menu = Menu {
        chapter: 1,
        count: 3,
        ..Menu::default()
    };
    for i in 0..11 {
        let (Rect(l, t, w, h), action) = menu.target(i).unwrap();
        let (left, top) = (l as u16, t as u16);
        let (right, bottom) = (left + w as u16 - 1, top + h as u16 - 1);
        for x in [left, right] {
            for y in [top, bottom] {
                assert_eq!(menu.input(tap(x, y)), action);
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
    for _ in 0..7 {
        menu.input(NEXT);
    }
    for event in [
        tap(0, 280),
        tap(240, 665),
        tap(20, 719),
        tap(462, 719),
        tap(240, 773),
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
    for i in 1..9 {
        assert_eq!(menu.input(NEXT), Action::Redraw);
        menu.draw(&mut screen).unwrap();
        assert_eq!(screen.pixels().as_ptr(), ptr);
        let (Rect(x, y, w, h), _) = menu.target(i).unwrap();
        assert_eq!(screen.gray_at(x - 4, y - 4), 0);
        assert_ne!(screen.pixels(), original);
        let visible =
            |y0, y1| (y0..y1).any(|r| (x + 5..x + w - 5).any(|c| screen.gray_at(c, r) == 255));
        if i < 6 {
            assert!(visible(y + 6, y + 57));
        }
        assert!(visible(y + h - 56, y + h - 6));
    }
    // No stale pixels from the previous overlay or the host's page.
    screen.rows_mut().for_each(|row| row.fill(0));
    Menu::default().draw(&mut screen).unwrap();
    assert!(screen.pixels() == original);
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
fn sync_replaces_statistics_when_connected_and_chapter_arrows_stop_at_bounds() {
    let mut menu = Menu::new(true);
    assert_eq!(menu.input(tap(240, 595)), Action::Sync);
    for _ in 0..4 {
        menu.input(NEXT);
    }
    assert_eq!(menu.input(SELECT), Action::Sync);
    menu.count = 2;
    assert_eq!(menu.input(tap(60, 340)), Action::None);
    assert_eq!(menu.input(tap(420, 340)), Action::Chapter(1));
    menu.chapter = 1;
    assert_eq!(menu.input(tap(60, 340)), Action::Chapter(0));
    assert_eq!(menu.input(tap(420, 340)), Action::None);
    menu.input(PREVIOUS);
    menu = Menu {
        chapter: 1,
        count: 2,
        ..Menu::new(true)
    };
    menu.input(PREVIOUS);
    assert_eq!(menu.input(SELECT), Action::Chapter(0));
}

#[test]
fn optional_note_and_return_buttons_match_keys_and_leave_room_to_dismiss() {
    let mut menu = Menu::new(false).links(true, false);
    assert_eq!(menu.input(tap(240, 250)), Action::Notes);
    assert_eq!(menu.input(PREVIOUS), Action::Redraw);
    assert_eq!(menu.input(SELECT), Action::Notes);
    let mut menu = Menu::new(true).links(true, true);
    let mut screen = frame();
    menu.draw(&mut screen).unwrap();
    assert_eq!(screen.gray_at(24, 218), 0);
    assert_eq!(screen.gray_at(246, 218), 0);
    assert_eq!(menu.input(tap(175, 250)), Action::Notes);
    assert_eq!(menu.input(tap(240, 250)), Action::None);
    assert_eq!(menu.input(tap(350, 250)), Action::JumpBack);
    assert_eq!(menu.input(PREVIOUS), Action::Redraw);
    assert_eq!(menu.input(SELECT), Action::JumpBack);
    assert_eq!(menu.input(tap(240, 145)), Action::Close);
    let mut menu = Menu::new(false).links(false, true);
    assert_eq!(menu.input(tap(240, 250)), Action::JumpBack);
    assert_eq!(menu.input(tap(92, 475)), Action::Contents);
}
