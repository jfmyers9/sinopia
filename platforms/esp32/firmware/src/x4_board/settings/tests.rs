use super::*;
use sinopia_core::{Frame, PixelFormat};

fn frame() -> Frame {
    Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap()
}

const NEXT: Event = Event::Button(Button::Page(Input::Next));
const PREV: Event = Event::Button(Button::Page(Input::Previous));
const SELECT: Event = Event::Button(Button::Middle);
const BACK: Event = Event::Button(Button::HoldMiddle);

fn tap(x: u16, y: u16) -> Event {
    Event::Touch(Gesture::Tap(x, y))
}

#[test]
fn page_keys_edit_live_then_leave_without_repeating_or_undoing_light() {
    let mut panel = Settings::new(97, 3);
    for (event, action) in [
        (PREV, Action::None),
        (SELECT, Action::Redraw),
        (NEXT, Action::Light(100, 3)),
        (NEXT, Action::None),
        (PREV, Action::Light(95, 3)),
        (SELECT, Action::Redraw),
        (NEXT, Action::Redraw),
        (SELECT, Action::Redraw),
        (PREV, Action::Light(95, 0)),
        (PREV, Action::None),
        (BACK, Action::Redraw),
        (BACK, Action::Close),
    ] {
        assert_eq!(panel.input(event), action, "{event:?}");
    }
}

#[test]
fn actions_require_select_and_home_backs_out() {
    let mut panel = Settings::new(0, 0);
    for _ in 0..3 {
        assert_eq!(panel.input(NEXT), Action::Redraw);
    }
    assert_eq!(panel.input(NEXT), Action::None);
    assert_eq!(panel.input(SELECT), Action::Close);
    assert_eq!(panel.input(PREV), Action::Redraw);
    assert_eq!(panel.input(SELECT), Action::Sleep);

    let mut contact = sinopia_esp32::x4::input::Contact::default();
    assert_eq!(contact.report(&[0x90], 100), None);
    assert_eq!(
        panel.input(contact.report(&[0x80], 120).unwrap()),
        Action::Close
    );
}

#[test]
fn touch_targets_cover_both_tracks_and_buttons_without_selecting_on_a_miss() {
    let mut panel = Settings::new(255, 250);
    for (event, action) in [
        (tap(72, 268), Action::Light(95, 100)),
        (tap(408, 268), Action::Light(100, 100)),
        (tap(408, 268), Action::None),
        (tap(108, 268), Action::Light(0, 100)),
        (tap(372, 268), Action::Light(100, 100)),
        (tap(239, 268), Action::Light(50, 100)),
        (tap(180, 444), Action::Light(50, 25)),
        (tap(72, 444), Action::Light(50, 20)),
        (tap(408, 444), Action::Light(50, 25)),
        (tap(360, 444), Action::Light(50, 100)),
        (tap(120, 444), Action::Light(50, 0)),
        (tap(120, 268), Action::Light(0, 0)),
        (tap(72, 444), Action::Redraw), // focus changed at limit
        (tap(72, 444), Action::None),
        (tap(240, 190), Action::Redraw), // enter brightness adjustment
        (NEXT, Action::Light(5, 0)),
        (tap(240, 190), Action::Redraw),
        (tap(232, 562), Action::None),
        (tap(247, 562), Action::None),
        (tap(231, 603), Action::Sleep),
        (tap(248, 520), Action::Close),
    ] {
        assert_eq!(panel.input(event), action, "{event:?}");
    }
}

#[test]
fn status_line_gutters_and_unrelated_events_are_inert() {
    let mut panel = Settings::new(40, 40);
    let before = panel;
    for event in [
        tap(200, 107),
        tap(400, 107),
        tap(240, 325),
        tap(240, 560),
        tap(456, 520),
        tap(24, 604),
        tap(23, 520),
        tap(300, 758),
        tap(u16::MAX, u16::MAX),
        Event::Touch(Gesture::Hold(105, 562)),
        Event::Button(Button::Tools),
        Event::Poll,
        Event::Sleep,
        Event::Wake,
    ] {
        assert_eq!(panel.input(event), Action::None);
        assert!(panel == before);
    }
}

#[test]
fn swipes_move_focus_or_adjust_without_triggering_actions() {
    let mut panel = Settings::new(5, 95);
    for (direction, expected) in [
        (Direction::Left, Action::Light(0, 95)),
        (Direction::Up, Action::Redraw),
        (Direction::Right, Action::Light(0, 100)),
        (Direction::Up, Action::Redraw),
        (Direction::Right, Action::None),
        (Direction::Down, Action::Redraw),
        (Direction::Left, Action::Light(0, 95)),
    ] {
        assert_eq!(
            panel.input(Event::Touch(Gesture::Swipe(direction))),
            expected
        );
    }
}

#[test]
fn render_reuses_the_panel_and_only_battery_changes_in_the_status_area() {
    let mut screen = frame();
    let pixels = screen.pixels().as_ptr();
    assert_eq!(screen.pixels().len(), 48_000);
    let mut panel = Settings::new(0, 100);
    panel.draw(&mut screen, None).unwrap();
    let original = screen.pixels().to_vec();
    panel.draw(&mut screen, Some((255, true))).unwrap();
    assert!(screen.pixels() == original);
    panel.draw(&mut screen, Some((100, true))).unwrap();
    let charging = screen.pixels().to_vec();
    assert_eq!(screen.gray_at(70, 106), 0);
    panel.draw(&mut screen, Some((100, false))).unwrap();
    assert_ne!(
        &screen.pixels()[80 * 60..140 * 60],
        &charging[80 * 60..140 * 60]
    );
    assert_eq!(&screen.pixels()[140 * 60..], &original[140 * 60..]);
    panel.draw(&mut screen, Some((0, false))).unwrap();
    assert_eq!(screen.gray_at(70, 106), 255);

    // Check the focus band, slider fills and the full-row adjustment highlight.
    assert_eq!(screen.gray_at(30, 190), 0);
    assert_eq!(screen.gray_at(30, 268), 255);
    assert_eq!(screen.gray_at(150, 265), 255);
    assert_eq!(screen.gray_at(150, 441), 0);
    for (event, x, y) in [
        (SELECT, 30, 268),
        (BACK, 30, 190),
        (NEXT, 30, 366),
        (NEXT, 30, 562),
        (NEXT, 254, 562),
    ] {
        assert_eq!(panel.input(event), Action::Redraw);
        panel.draw(&mut screen, None).unwrap();
        assert_eq!(screen.gray_at(x, y), 0);
    }
    Settings::new(0, 100).draw(&mut screen, None).unwrap();
    assert_eq!(screen.pixels().as_ptr(), pixels);
    assert!(screen.pixels() == original);
}

#[test]
fn incompatible_geometry_or_format_is_rejected_before_drawing() {
    let panel = Settings::new(50, 50);
    for mut screen in [
        Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap(),
        Frame::new(480, 800, 384_000).unwrap(),
    ] {
        screen.set_gray(0, 0, 0);
        assert_eq!(
            panel.draw(&mut screen, None).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(screen.gray_at(0, 0), 0);
    }
}
