use super::*;

const NEXT: Event = Event::Button(Button::Page(Input::Next));
const PREV: Event = Event::Button(Button::Page(Input::Previous));
const SELECT: Event = Event::Button(Button::Middle);
const BACK: Event = Event::Button(Button::HoldMiddle);
const DONE: Event = tap(384, 662);

const fn tap(x: u16, y: u16) -> Event {
    Event::Touch(Gesture::Tap(x, y))
}
fn frame() -> Frame {
    Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap()
}

fn type_text(form: &mut Form, index: u16, text: &str) {
    assert_eq!(form.input(tap(240, 142 + 92 * index)), Action::Redraw);
    let rows = ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm.-_"];
    for c in text.chars() {
        let event = match c {
            ' ' => tap(282, 570),
            '^' => tap(60, 570),  // Caps
            '#' => tap(160, 570), // Symbols
            ':' => tap(355, 446), // Symbols row 2, column 7
            _ => {
                let (r, col) = rows
                    .iter()
                    .enumerate()
                    .find_map(|(r, row)| row.find(c).map(|col| (r, col)))
                    .unwrap();
                tap(33 + 46 * col as u16, 326 + 60 * r as u16)
            }
        };
        assert_eq!(form.input(event), Action::Redraw);
    }
}

#[test]
fn touch_wifi_only_then_full_review_requires_explicit_submit() {
    let mut f = Form::default();
    let wifi = tap(198, 704);
    let check = tap(366, 704);
    assert_eq!(f.input(wifi), Action::Redraw);
    type_text(&mut f, 0, "^d^emo net");
    assert_eq!(f.input(DONE), Action::Redraw);
    assert_eq!(f.input(wifi), Action::Redraw);
    type_text(&mut f, 1, "1234567");
    assert_eq!(f.input(DONE), Action::Redraw);
    assert_eq!(f.input(wifi), Action::None);
    assert_eq!(f.input(tap(355, 326)), Action::Redraw);
    assert_eq!(f.input(DONE), Action::Redraw);
    assert_eq!(f.input(DONE), Action::None);
    assert_eq!(f.input(wifi), Action::Wifi);
    assert_eq!(f.fields(), ("Demo net", "12345678", "", "", ""));
    assert_eq!(f.input(check), Action::Redraw);
    for (i, text) in [(2, "example.test#:443"), (3, "user@test"), (4, "s@mpl3")] {
        type_text(&mut f, i, text);
        assert_eq!(f.input(DONE), Action::Redraw);
        assert_eq!(f.input(check), Action::Redraw);
    }
    assert_eq!(f.input(tap(240, 602)), Action::Redraw);
    assert_eq!(f.input(tap(33, 386)), Action::None);
    for x in [79, 447, 79, 263, 33, 79, 79, 171, 33, 217, 125, 447] {
        assert_eq!(f.input(tap(x, 326)), Action::Redraw);
    }
    assert_eq!(f.input(DONE), Action::Redraw);
    assert_eq!(f.utc(), "202612241530");
    assert_eq!(f.input(check), Action::Check);
    assert_eq!(
        f.fields(),
        (
            "Demo net",
            "12345678",
            "https://example.test:443",
            "user@test",
            "s@mpl3"
        )
    );
    assert_eq!(f.input(tap(74, 704)), Action::Close);
    assert_eq!(f.fields(), ("", "", "", "", ""));
    assert_eq!(f.utc(), "");
}

fn advance(f: &mut Form, event: Event) {
    assert_eq!(f.input(event), Action::Redraw);
}

#[test]
fn buttons_reach_every_field_and_both_checks_without_touch() {
    let mut f = Form::default();
    assert_eq!(f.input(PREV), Action::None);
    for value in ["1", "11111111", "a", "a", "1", "202612241530"] {
        advance(&mut f, SELECT);
        for c in value.bytes() {
            if c == b'a' {
                advance(&mut f, NEXT);
                advance(&mut f, NEXT);
            }
            advance(&mut f, SELECT);
            if c == b'0' {
                advance(&mut f, PREV);
            } else if c.is_ascii_digit() {
                for _ in b'1'..c {
                    advance(&mut f, NEXT);
                }
            }
            advance(&mut f, SELECT);
        }
        // Previous wraps from digits to the edit controls, then to Done.
        for event in [PREV, SELECT, PREV, SELECT] {
            advance(&mut f, event);
        }
    }
    assert_eq!(f.fields(), ("1", "11111111", "https://a", "a", "1"));
    assert_eq!(f.utc(), "202612241530");
    advance(&mut f, NEXT);
    advance(&mut f, NEXT);
    assert_eq!(f.input(SELECT), Action::Wifi);
    advance(&mut f, NEXT);
    assert_eq!(f.input(NEXT), Action::None);
    assert_eq!(f.input(SELECT), Action::Check);
    assert_eq!(f.input(BACK), Action::Close);
    assert!(f.fields().1.is_empty());
}

#[test]
fn clear_delete_and_cancel_are_local_to_the_draft_and_sleep_discards_all() {
    let mut f = Form::default();
    type_text(&mut f, 2, "ab");
    advance(&mut f, tap(410, 570));
    advance(&mut f, DONE);
    assert_eq!(f.fields().2, "https://a");
    type_text(&mut f, 2, "c");
    for event in [tap(240, 640), tap(410, 570), DONE] {
        advance(&mut f, event);
    }
    assert_eq!(f.edit.as_ref().unwrap().draft.text(), PREFIX);
    advance(&mut f, tap(86, 640));
    assert_eq!(f.fields().2, "https://a");
    type_text(&mut f, 4, "modified");
    for event in [SELECT, BACK, BACK] {
        advance(&mut f, event);
    }
    assert!(f.edit.is_none());
    assert_eq!(f.fields().4, "");
    type_text(&mut f, 1, "uncommitted");
    assert_eq!(f.input(Event::Sleep), Action::Close);
    assert!(f.edit.is_none());
    assert_eq!(f.fields(), ("", "", "", "", ""));
}

#[test]
fn neither_password_affects_pixels_except_length_in_editor() {
    for index in [1, 4] {
        let (mut a, mut b) = (Form::default(), Form::default());
        let (mut x, mut y) = (frame(), frame());
        type_text(&mut a, index, "abcdefgh");
        type_text(&mut b, index, "12345678");
        a.draw(&mut x).unwrap();
        b.draw(&mut y).unwrap();
        assert!(x.pixels() == y.pixels());
        advance(&mut b, tap(33, 326));
        advance(&mut a, DONE);
        advance(&mut b, DONE);
        a.draw(&mut x).unwrap();
        b.draw(&mut y).unwrap();
        assert!(x.pixels() == y.pixels());
    }
}

#[test]
fn reject_unusable_values_and_non_origins() {
    for invalid in [
        "http://host",
        "https://",
        "https://user@host",
        "https://a/b",
        "https://a?x",
        "https://a#b",
        "https://.test",
        "https://a.-b",
        "https://x:0",
        "https://x:65536",
        "https://x:+1",
        "https://x:1:2",
        "https://999.0.0.1",
        "https://x\r\n",
    ] {
        assert!(!valid_origin(invalid));
    }
    for valid in ["https://host-1.test:443", "https://192.0.2.1"] {
        assert!(valid_origin(valid));
    }
    for (i, value) in [
        (0, "   "),
        (1, "short"),
        (3, " user"),
        (4, ""),
        (UTC, "20261224"),
        (UTC, "2026122415xx"),
    ] {
        assert!(invalid(i, value).is_some());
    }
}

#[test]
fn full_fields_render_and_overflow_cannot_silently_submit() {
    let mut f = Form::default();
    let mut screen = frame();
    for (i, limit) in LIMIT.into_iter().enumerate() {
        f.activate(i);
        f.edit_key(Key::Done); // empty field error
        f.draw(&mut screen).unwrap();
        let start = if i == ORIGIN { PREFIX.len() } else { 0 };
        for j in start..limit {
            let c = match i {
                UTC => b'1',
                ORIGIN if j % 50 == 0 => b'.',
                _ => b'W',
            };
            f.edit_key(Key::Add(c));
        }
        f.draw(&mut screen).unwrap();
        f.edit_key(Key::Add(b'1'));
        f.edit_key(Key::Done);
        assert_eq!(f.edit.as_ref().unwrap().draft.0.len(), limit);
        f.draw(&mut screen).unwrap();
        f.edit_key(Key::Delete);
        f.edit_key(Key::Add(b'1'));
        f.edit_key(Key::Done);
        assert_eq!(f.values[i].0.len(), limit);
        f.draw(&mut screen).unwrap();
    }
    assert_eq!(f.input(tap(320, 688)), Action::Check);
}

#[test]
fn all_printable_ascii_available_and_unsupported_geometry_rejected() {
    let mut available = [false; 128];
    let mut f = Form::default();
    advance(&mut f, SELECT);
    let mut frame = frame();
    for mode in [Event::Poll, tap(60, 570), tap(160, 570)] {
        f.input(mode);
        f.draw(&mut frame).unwrap();
        let kb = &f.edit.as_ref().unwrap().keyboard;
        for row in 0..4 {
            for col in 0..10 {
                available[kb.character(row, col) as usize] = true;
            }
        }
    }
    advance(&mut f, tap(282, 570));
    assert_eq!(f.edit.as_ref().unwrap().draft.text(), " ");
    assert!(available[33..=126].iter().all(|v| *v));
    for (w, h, fmt) in [
        (800, 480, PixelFormat::Mono1),
        (480, 800, PixelFormat::Gray8),
    ] {
        let mut bad = Frame::with_format(w, h, fmt, 384000).unwrap();
        assert_eq!(
            f.draw(&mut bad).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}

#[test]
fn blank_input_and_key_focus_keep_the_form_drawable() {
    let mut f = Form::default();
    let mut screen = frame();
    for event in [
        tap(366, 704),
        SELECT,
        tap(282, 570),
        DONE,
        SELECT,
        NEXT,
        BACK,
        BACK,
    ] {
        advance(&mut f, event);
        f.draw(&mut screen).unwrap();
    }
    assert_eq!(f.input(tap(479, 799)), Action::None);
    assert_eq!(f.input(Event::Touch(Gesture::Hold(366, 704))), Action::None);
    assert_eq!(f.input(tap(198, 704)), Action::Redraw);
}
