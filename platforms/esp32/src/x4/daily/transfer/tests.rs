use super::*;
use Outcome::{Ahead, Behind, Missing};
use Transfer::{Publish, Restore, SetNow};
use sinopia_core::PixelFormat;

const SELECT: Event = Event::Button(Button::Middle);
const BACK: Event = Event::Button(Button::HoldMiddle);
const PREV: Event = Event::Button(Button::Page(Input::Previous));
const NEXT: Event = Event::Button(Button::Page(Input::Next));

fn frame() -> Frame {
    Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap()
}

fn tap(y: u16) -> Event {
    Event::Touch(match y {
        320 => Gesture::Tap(355, 364),
        624 => Gesture::Tap(125, 364),
        _ => Gesture::Tap(240, y),
    })
}

fn show(menu: &mut Menu, frame: &mut Frame) {
    menu.present(frame, |_| Ok(())).unwrap();
}

#[test]
fn cancel_is_focused_on_both_screens_and_held_select_cannot_confirm() {
    let mut frame = frame();
    for result in [Ahead, Behind, Missing] {
        for exit in [SELECT, BACK, tap(724)] {
            for confirmation in [false, true] {
                let mut menu = Menu::new(result, Publish);
                show(&mut menu, &mut frame);
                if confirmation {
                    assert_eq!(menu.input(&frame, NEXT), Action::Redraw);
                    show(&mut menu, &mut frame);
                    assert_eq!(menu.input(&frame, SELECT), Action::Redraw);
                    assert_eq!(menu.input(&frame, SELECT), Action::None);
                    show(&mut menu, &mut frame);
                }
                assert_eq!(frame.gray_at(30, 724), 0);
                assert_eq!(menu.input(&frame, PREV), Action::None);
                assert_eq!(menu.input(&frame, exit), Action::Keep);
            }
        }
    }
}

#[test]
fn touch_and_keys_agree_on_both_directions_and_first_upload() {
    let mut frame = frame();
    for upload in [Publish, SetNow] {
        for (result, y, steps, expected) in [
            (Ahead, 320, 1, Restore),
            (Behind, 320, 1, Restore),
            (Ahead, 624, 2, upload),
            (Behind, 624, 2, upload),
            (Missing, 624, 1, upload),
        ] {
            for keys in [false, true] {
                let mut menu = Menu::new(result, upload);
                show(&mut menu, &mut frame);
                assert_eq!(
                    frame.gray_at(
                        if y == 320 { 256 } else { 30 },
                        if result == Missing { 364 } else { 300 }
                    ),
                    255
                );
                if result == Missing {
                    assert!(menu.server.is_none());
                    assert_eq!(
                        menu.input(&frame, Event::Touch(Gesture::Tap(355, 295))),
                        Action::None
                    );
                }
                if keys {
                    for _ in 0..steps {
                        assert_eq!(menu.input(&frame, NEXT), Action::Redraw);
                        assert_eq!(menu.input(&frame, SELECT), Action::None);
                        show(&mut menu, &mut frame);
                    }
                    assert_eq!(
                        frame.gray_at(
                            if y == 320 { 256 } else { 30 },
                            if result == Missing { 364 } else { 300 }
                        ),
                        0
                    );
                    if expected != Restore {
                        assert_eq!(menu.input(&frame, NEXT), Action::None);
                    }
                }
                assert_eq!(
                    menu.input(&frame, if keys { SELECT } else { tap(y) }),
                    Action::Redraw
                );
                assert_eq!(menu.input(&frame, tap(544)), Action::None);
                show(&mut menu, &mut frame);
                assert_eq!(menu.input(&frame, tap(y)), Action::None);
                if keys {
                    assert_eq!(menu.input(&frame, NEXT), Action::Redraw);
                    show(&mut menu, &mut frame);
                    assert_eq!(menu.input(&frame, NEXT), Action::None);
                }
                let confirm = if keys { SELECT } else { tap(544) };
                assert_eq!(menu.input(&frame, confirm), Action::Confirm(expected));
                assert_eq!(menu.input(&frame, confirm), Action::None);
                assert!(menu.present(&mut frame, |_| Ok(())).is_err());
                assert_eq!(menu.input(&frame, SELECT), Action::None);
            }
        }
    }
}

#[test]
fn choices_do_not_overlap_confirmation_and_body_text_is_inert() {
    let mut frame = frame();
    let mut menu = Menu::new(Ahead, Publish);
    show(&mut menu, &mut frame);
    for y in 0..800 {
        if [Target::Reader, Target::Server, Target::Cancel]
            .iter()
            .any(|t| t.contains(240, y))
        {
            assert!(!Target::Confirm.contains(240, y));
        } else {
            assert_eq!(
                menu.input(&frame, Event::Touch(Gesture::Tap(240, y))),
                Action::None
            );
        }
    }
    assert_eq!(menu.input(&frame, tap(624)), Action::Redraw);
    show(&mut menu, &mut frame);
    for x in [0, 23, 456, 479, u16::MAX] {
        assert_eq!(
            menu.input(&frame, Event::Touch(Gesture::Tap(x, 544))),
            Action::None
        );
    }
    for y in [320, 511, 576, 624, u16::MAX] {
        assert_eq!(menu.input(&frame, tap(y)), Action::None);
    }
    assert_eq!(
        menu.input(&frame, Event::Touch(Gesture::Hold(240, 544))),
        Action::None
    );
    assert_eq!(menu.input(&frame, Event::Poll), Action::None);
    assert_eq!(menu.input(&frame, NEXT), Action::Redraw);
    assert_eq!(menu.input(&frame, BACK), Action::Keep);
}

#[test]
fn rejected_panel_refresh_cannot_arm_a_send() {
    let mut frame = frame();
    let mut menu = Menu::new(Ahead, SetNow);
    show(&mut menu, &mut frame);
    assert_eq!(menu.input(&frame, tap(624)), Action::Redraw);
    assert!(
        menu.present(&mut frame, |_| Err(std::io::Error::other("panel")))
            .is_err()
    );
    for e in [tap(544), NEXT, SELECT] {
        assert_eq!(menu.input(&frame, e), Action::None);
    }
    assert_eq!(menu.input(&frame, BACK), Action::Keep);
}

#[test]
fn failed_draw_or_ineligible_review_cannot_authorize_a_transfer() {
    let mut frame = frame();
    for (result, upload) in [
        (Outcome::Unmapped, Publish),
        (Outcome::Same, SetNow),
        (Ahead, Restore),
    ] {
        let mut menu = Menu::new(result, upload);
        show(&mut menu, &mut frame);
        assert_eq!(menu.input(&frame, tap(624)), Action::None);
        assert_eq!(menu.input(&frame, NEXT), Action::None);
        assert_eq!(menu.input(&frame, SELECT), Action::Keep);
    }
    let mut menu = Menu::new(Ahead, Publish);
    show(&mut menu, &mut frame);
    assert_eq!(menu.input(&frame, tap(624)), Action::Redraw);
    show(&mut menu, &mut frame);
    assert_eq!(menu.input(&frame, NEXT), Action::Redraw);
    let mut wrong = Frame::with_format(800, 480, PixelFormat::Mono1, 48000).unwrap();
    assert!(menu.present(&mut wrong, |_| Ok(())).is_err());
    assert_eq!(menu.input(&frame, tap(544)), Action::None);
    assert_eq!(menu.input(&frame, SELECT), Action::None);
    assert_eq!(menu.input(&frame, BACK), Action::Keep);
}

#[test]
fn chapters_are_shown_only_when_percentages_tie() {
    let mut frame = frame();
    let mut pixels = |percent, chapter| {
        let mut menu = Menu::new(Ahead, Publish);
        menu.reader = Some(Point {
            percent: 40,
            chapter: 3,
        });
        menu.server = Some(Point { percent, chapter });
        show(&mut menu, &mut frame);
        let before = crate::checksum(&frame);
        assert_eq!(menu.input(&frame, tap(320)), Action::Redraw);
        show(&mut menu, &mut frame);
        (before, crate::checksum(&frame))
    };
    assert_eq!(pixels(41, 4), pixels(41, 5));
    assert_ne!(pixels(40, 4), pixels(40, 5));
}

#[test]
fn confirmation_shows_direction_without_a_provider_or_time_prompt() {
    let mut frame = frame();
    let mut prompt = |outcome, upload, y| {
        let mut menu = Menu::new(outcome, upload);
        show(&mut menu, &mut frame);
        assert_eq!(menu.input(&frame, tap(y)), Action::Redraw);
        show(&mut menu, &mut frame);
        crate::checksum(&frame)
    };
    for y in [320, 624] {
        assert_ne!(prompt(Ahead, Publish, y), prompt(Behind, Publish, y));
        for result in [Ahead, Behind] {
            assert_eq!(prompt(result, Publish, y), prompt(result, SetNow, y));
        }
    }
    assert_eq!(prompt(Missing, Publish, 624), prompt(Missing, SetNow, 624));
}
