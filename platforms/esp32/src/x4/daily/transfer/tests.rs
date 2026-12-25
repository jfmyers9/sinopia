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
    Event::Touch(Gesture::Tap(240, y))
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
                let mut menu =
                    Menu::new(result, upload).with_passages("The river", Some("The mountain"));
                show(&mut menu, &mut frame);
                assert_eq!(frame.gray_at(30, y as usize), 255);
                if result == Missing {
                    assert!(menu.server.is_empty());
                    assert_eq!(menu.input(&frame, tap(320)), Action::None);
                }
                if keys {
                    for _ in 0..steps {
                        assert_eq!(menu.input(&frame, NEXT), Action::Redraw);
                        assert_eq!(menu.input(&frame, SELECT), Action::None);
                        show(&mut menu, &mut frame);
                    }
                    assert_eq!(frame.gray_at(30, y as usize), 0);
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
            assert_eq!(menu.input(&frame, tap(y)), Action::None);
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
fn bounded_excerpts_are_sanitized_and_only_the_chosen_passage_is_confirmed() {
    assert_eq!(excerpt(" \r\nÀ la\t\u{202e}mer\u{2069}\0 "), "À la mer");
    assert!(excerpt("\n\t\u{202d}\u{feff}").is_empty());
    let long = alloc::format!("{}{}", "é".repeat(95), "字".repeat(10_000));
    assert_eq!(excerpt(&long), alloc::format!("{}…", "é".repeat(95)));
    let mut frame = frame();
    let mut pixels = |reader: &str, server: Option<&str>, select| {
        let mut menu = Menu::new(Behind, Publish).with_passages(reader, server);
        show(&mut menu, &mut frame);
        let before = crate::checksum(&frame);
        assert_eq!(menu.input(&frame, tap(select)), Action::Redraw);
        show(&mut menu, &mut frame);
        (before, crate::checksum(&frame))
    };
    let a = pixels("Voilà", Some("Simón"), 320);
    let b = pixels("", Some("Simón"), 320);
    assert_ne!(a.0, b.0);
    assert_eq!(a.1, b.1);
    let c = pixels(&long, Some("Château"), 624);
    let d = pixels(&long, None, 624);
    assert_ne!(c.0, d.0);
    assert_eq!(c.1, d.1);
    assert_ne!(d, pixels("", None, 624));
}

#[test]
fn confirmation_shows_direction_without_a_provider_or_time_prompt() {
    let mut frame = frame();
    let mut prompt = |outcome, upload, y| {
        let mut menu = Menu::new(outcome, upload).with_passages("Reader text", Some("Server text"));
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
