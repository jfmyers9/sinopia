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
    for value in ["1", "11111111", "a.test", "a", "1", "202612241530"] {
        advance(&mut f, SELECT);
        for c in value.bytes() {
            let rows = ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm.-_"];
            let (row, column) = rows
                .iter()
                .enumerate()
                .find_map(|(i, keys)| keys.find(c as char).map(|j| (i, j)))
                .unwrap();
            for _ in 0..row {
                advance(&mut f, NEXT);
            }
            advance(&mut f, SELECT);
            for _ in 0..column {
                advance(&mut f, NEXT);
            }
            advance(&mut f, SELECT);
        }
        // Previous wraps from digits to the edit controls, then to Done.
        for event in [PREV, SELECT, PREV, SELECT] {
            advance(&mut f, event);
        }
    }
    assert_eq!(f.fields(), ("1", "11111111", "https://a.test", "a", "1"));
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
    type_text(&mut f, 2, "a.testb");
    advance(&mut f, tap(410, 570));
    advance(&mut f, DONE);
    assert_eq!(f.fields().2, "https://a.test");
    type_text(&mut f, 2, "c");
    for event in [tap(240, 640), tap(410, 570), DONE] {
        advance(&mut f, event);
    }
    assert_eq!(f.edit.as_ref().unwrap().draft.text(), PREFIX);
    advance(&mut f, tap(86, 640));
    assert_eq!(f.fields().2, "https://a.test");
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
        "http://a.test",
        "https://",
        "https://a",
        "https://user@a.test",
        "https://a.test/b",
        "https://a.test//",
        "https://a.test?x",
        "https://a.test#b",
        "https://.test",
        "https://a.-b.test",
        "https://a.test:0",
        "https://a.test:0443",
        "https://a.test:65536",
        "https://a.test:+1",
        "https://a.test:1:2",
        "https://192.0.2.1",
        "https://a.2x",
        "https://a.test\r\n",
    ] {
        assert_eq!(parse_origin(invalid), None);
    }
    assert_eq!(
        parse_origin("https://a.test"),
        Some(("a.test", "a.test", 443))
    );
    assert_eq!(
        parse_origin("https://host-1.test:65535/"),
        Some(("host-1.test:65535", "host-1.test", 65535))
    );
    let label = "x".repeat(63);
    let longest = alloc::format!("{label}.{label}.{label}.{}", "t".repeat(61));
    assert!(parse_origin(&alloc::format!("https://{longest}:65535/")).is_some());
    assert!(parse_origin(&alloc::format!("https://{longest}t")).is_none());
    assert!(parse_origin(&alloc::format!("https://{label}x.test")).is_none());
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
                UTC => b"202611111111"[j],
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
        f.edit_key(Key::Add(if i == ORIGIN { b't' } else { b'1' }));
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

#[test]
fn setup_messages_fit_the_portrait_panel() {
    let mut f = Form::default();
    let mut screen = frame();
    f.message = Some(MEMORY_ERROR);
    f.draw(&mut screen).unwrap();
    for (i, text) in [
        "local",
        "12345678",
        "a.test",
        "user",
        "secret",
        "202402291200",
    ]
    .into_iter()
    .enumerate()
    {
        advance(&mut f, tap(366, 704));
        assert_eq!(f.focus, i);
        assert!(f.message.is_some());
        f.draw(&mut screen).unwrap();
        type_text(&mut f, i as u16, text);
        f.draw(&mut screen).unwrap();
        advance(&mut f, DONE);
    }
    for event in [NEXT, NEXT, NEXT] {
        advance(&mut f, event);
        f.draw(&mut screen).unwrap();
    }
}

#[test]
fn correct_invalid_utc_before_losing_the_one_shot_form() {
    for valid in ["202401010000", "202402291230", "209912312359"] {
        assert_eq!(utc_error(valid), None);
    }
    let mut screen = frame();
    let mut f = Form::default();
    for (i, value) in [
        (0, "local"),
        (1, "12345678"),
        (2, "a.test"),
        (3, "user"),
        (4, "secret"),
    ] {
        type_text(&mut f, i, value);
        advance(&mut f, DONE);
    }
    for invalid in [
        "202301010000",
        "210001010000",
        "202413010000",
        "202404310000",
        "202401012400",
        "202401012360",
        "202502290000",
    ] {
        type_text(&mut f, 5, invalid);
        advance(&mut f, DONE);
        assert!(f.message.is_some());
        assert_eq!(f.input(tap(366, 704)), Action::None);
        f.draw(&mut screen).unwrap();
        advance(&mut f, BACK);
        assert_eq!(f.utc(), "");
    }
    type_text(&mut f, 5, "202402291260");
    advance(&mut f, DONE);
    // Select Delete twice, correct the minutes, then choose Done by key.
    for event in [
        NEXT, SELECT, NEXT, SELECT, SELECT, SELECT, SELECT, SELECT, PREV, SELECT, PREV, SELECT,
    ] {
        advance(&mut f, event);
    }
    assert_eq!(f.utc(), "202402291211");
    assert_eq!(f.input(tap(366, 704)), Action::Check);
}

#[test]
fn leaving_setup_clears_both_passwords_and_any_draft() {
    let mut blank = frame();
    Form::default().draw(&mut blank).unwrap();
    for exit in [tap(74, 704), BACK, Event::Sleep] {
        let mut f = Form::default();
        for (i, value) in [(1, "12345678"), (4, "secret"), (5, "202406301205")] {
            type_text(&mut f, i, value);
            advance(&mut f, DONE);
        }
        type_text(&mut f, 4, "draft");
        if exit != Event::Sleep {
            advance(&mut f, if exit == BACK { BACK } else { tap(86, 640) });
            assert_eq!(f.fields().4, "secret");
        }
        assert_eq!(f.input(exit), Action::Close);
        assert!(f.edit.is_none());
        assert_eq!(f.fields(), ("", "", "", "", ""));
        assert_eq!(f.utc(), "");
        let mut cleared = frame();
        f.draw(&mut cleared).unwrap();
        assert!(blank.pixels() == cleared.pixels());
    }
}
