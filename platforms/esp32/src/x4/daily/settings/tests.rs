use super::*;
use sinopia_core::{Frame, PixelFormat};
use std::io;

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
    assert_eq!(panel.input(SELECT), Action::Light(35, 0));
    assert_eq!(panel.input(SELECT), Action::Light(0, 0));

    let mut contact = crate::x4::input::Contact::default();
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
        (tap(72, 510), Action::Light(95, 100)),
        (tap(408, 510), Action::Light(100, 100)),
        (tap(408, 510), Action::None),
        (tap(108, 510), Action::Light(0, 100)),
        (tap(372, 510), Action::Light(100, 100)),
        (tap(239, 510), Action::Light(50, 100)),
        (tap(180, 646), Action::Light(50, 25)),
        (tap(72, 646), Action::Light(50, 20)),
        (tap(408, 646), Action::Light(50, 25)),
        (tap(360, 646), Action::Light(50, 100)),
        (tap(120, 646), Action::Light(50, 0)),
        (tap(120, 510), Action::Light(0, 0)),
        (tap(72, 646), Action::Redraw), // focus changed at limit
        (tap(72, 646), Action::None),
        (tap(240, 442), Action::Redraw), // enter brightness adjustment
        (NEXT, Action::Light(5, 0)),
        (tap(240, 442), Action::Redraw),
        (tap(232, 738), Action::None),
        (tap(247, 738), Action::None),
        (tap(231, 740), Action::Light(0, 0)),
        (tap(120, 740), Action::Light(5, 0)),
        (tap(248, 740), Action::Close),
    ] {
        assert_eq!(panel.input(event), action, "{event:?}");
    }
}

#[test]
fn status_line_gutters_and_unrelated_events_are_inert() {
    let mut panel = Settings::new(40, 40);
    let before = panel;
    for event in [
        tap(200, 362),
        tap(400, 362),
        tap(240, 325),
        tap(240, 695),
        tap(456, 740),
        tap(24, 700),
        tap(23, 740),
        tap(300, 789),
        tap(u16::MAX, u16::MAX),
        Event::Touch(Gesture::Hold(105, 738)),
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
    panel.draw_on(&mut screen, None, None).unwrap();
    let original = screen.pixels().to_vec();
    panel.draw_on(&mut screen, Some((255, true)), None).unwrap();
    assert!(screen.pixels() == original);
    panel.draw_on(&mut screen, Some((100, true)), None).unwrap();
    let charging = screen.pixels().to_vec();
    assert_eq!(screen.gray_at(425, 367), 0);
    panel
        .draw_on(&mut screen, Some((100, false)), None)
        .unwrap();
    assert_ne!(
        &screen.pixels()[330 * 60..400 * 60],
        &charging[330 * 60..400 * 60]
    );
    assert_eq!(&screen.pixels()[410 * 60..], &original[410 * 60..]);
    panel.draw_on(&mut screen, Some((0, false)), None).unwrap();
    assert_eq!(screen.gray_at(425, 367), 255);
    assert_eq!(screen.gray_at(150, 507), 255);
    assert_eq!(screen.gray_at(150, 643), 0);
    for (event, x, y) in [
        (SELECT, 30, 440),
        (BACK, 10, 442),
        (NEXT, 10, 578),
        (NEXT, 19, 699),
        (NEXT, 243, 699),
    ] {
        assert_eq!(panel.input(event), Action::Redraw);
        panel.draw_on(&mut screen, None, None).unwrap();
        assert_eq!(screen.gray_at(x, y), 0);
    }
    Settings::new(0, 100)
        .draw_on(&mut screen, None, None)
        .unwrap();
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
            panel.draw_on(&mut screen, None, None).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(screen.gray_at(0, 0), 0);
    }
}
