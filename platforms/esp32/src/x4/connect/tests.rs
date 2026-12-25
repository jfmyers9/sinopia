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
    let y = if form.tailnet {
        144 + 76 * index
    } else {
        142 + 92 * index
    };
    assert_eq!(form.input(tap(240, y)), Action::Redraw);
    let rows = ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm.-_"];
    for c in text.chars() {
        let event = match c {
            '.' if index == 6 => tap(116, 570),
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
        assert!(invalid(i, value, false).is_some());
    }
}

#[test]
fn full_fields_render_and_overflow_cannot_silently_submit() {
    let mut f = Form::default();
    let mut screen = frame();
    for (i, limit) in LIMIT.into_iter().take(f.field_count()).enumerate() {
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

#[test]
fn tailnet_review_requires_a_separate_peer_and_preserves_https_identity() {
    let mut form = Form::tailnet();
    let mut screen = frame();
    form.draw(&mut screen).unwrap();
    assert_eq!(form.peer(), None);
    for (i, field) in [
        "local",
        "12345678",
        "books.fixture.ts.net#:8443",
        "reader",
        "secret",
        "202402291205",
    ]
    .into_iter()
    .enumerate()
    {
        type_text(&mut form, i as u16, field);
        form.draw(&mut screen).unwrap();
        advance(&mut form, DONE);
    }
    let check = tap(366, 704);
    advance(&mut form, check);
    assert_eq!(form.focus, PEER);
    form.draw(&mut screen).unwrap();
    type_text(&mut form, 6, "100.63.0.1");
    advance(&mut form, DONE);
    assert_eq!(form.peer(), None);
    form.draw(&mut screen).unwrap();
    advance(&mut form, BACK);
    type_text(&mut form, 6, "100.64.12.34");
    assert_eq!(form.peer(), None);
    assert_eq!(form.input(tap(33, 386)), Action::None);
    advance(&mut form, DONE);
    assert_eq!(form.peer(), Some(Ipv4Addr::new(100, 64, 12, 34)));
    assert_eq!(form.fields().2, "https://books.fixture.ts.net:8443");
    assert_eq!(form.input(check), Action::Check);
    assert_eq!(form.input(BACK), Action::Close);
    assert_eq!(form.peer(), None);
    assert!(form.tailnet);
    assert_eq!(form.fields(), ("", "", "", "", ""));
}

#[test]
fn peer_keyboard_and_form_boundaries_are_reachable_by_keys() {
    let mut f = Form::tailnet();
    for _ in 0..7 {
        advance(&mut f, NEXT);
    }
    assert_eq!(f.focus, CANCEL);
    advance(&mut f, PREV);
    assert_eq!(f.focus, PEER);
    advance(&mut f, SELECT);
    for c in b"100.64.0.1" {
        if *c == b'.' {
            advance(&mut f, NEXT);
        }
        advance(&mut f, SELECT);
        if *c == b'0' {
            advance(&mut f, PREV);
        } else if c.is_ascii_digit() {
            for _ in b'1'..*c {
                advance(&mut f, NEXT);
            }
        }
        advance(&mut f, SELECT);
    }
    for e in [PREV, SELECT, PREV, SELECT] {
        advance(&mut f, e);
    }
    assert_eq!(f.peer(), Some(Ipv4Addr::new(100, 64, 0, 1)));
    advance(&mut f, NEXT);
    assert_eq!(f.input(SELECT), Action::Close);
    assert_eq!(f.peer(), None);
}

#[test]
fn only_tailnet_mode_requires_pinned_device_name_and_address() {
    for ip in ["100.64.0.0", "100.127.255.255"] {
        assert!(peer_address(ip).is_some());
    }
    for ip in [
        "",
        "100.63.255.255",
        "100.128.0.0",
        "10.64.0.1",
        "100.064.0.1",
        "100.64.0.1:443",
        "100.64.0.1/32",
        "::1",
        "100.64.1.256",
    ] {
        assert!(peer_address(ip).is_none());
    }
    assert!(tailnet_origin("https://Books.fixture.TS.NET:443/"));
    for host in [
        "ts.net",
        "a.ts.net",
        "a.b.c.ts.net",
        "xn--a.b.ts.net",
        "a.XN--b.ts.net",
        "a.b.ts.net.test",
        "a.b.ts.net/path",
        "a.b.ts.net:0443",
        "a.test",
    ] {
        assert!(!tailnet_origin(&alloc::format!("https://{host}")));
    }
    for mut form in [Form::default(), Form::tailnet()] {
        type_text(&mut form, 0, "local");
        advance(&mut form, DONE);
        type_text(&mut form, 1, "12345678");
        advance(&mut form, DONE);
        assert_eq!(form.input(tap(198, 704)), Action::Wifi);
        type_text(&mut form, 2, "a.test");
        advance(&mut form, DONE);
        assert_eq!(form.peer(), None);
        if form.tailnet {
            assert!(form.edit.is_some());
            assert_eq!(form.fields().2, "");
            form.draw(&mut frame()).unwrap();
        } else {
            assert!(form.edit.is_none());
            assert_eq!(form.fields().2, "https://a.test");
            assert_eq!(form.input(tap(240, 650)), Action::None);
        }
    }
}

#[test]
fn private_login_is_complete_or_fails_closed_with_the_daily_cancel_target() {
    let mut screen = frame();
    let mut failure = frame();
    draw_login(&mut failure, "").unwrap();
    let prefix = "https://login.tailscale.com/a/";
    for token in ["example-A_b21", &"W".repeat(80)] {
        draw_login(&mut screen, &alloc::format!("{prefix}{token}")).unwrap();
        assert!(screen.pixels() != failure.pixels());
    }
    // Last glyph must remain visible at the bound.
    let mut other = frame();
    draw_login(&mut other, &alloc::format!("{prefix}{}X", "W".repeat(79))).unwrap();
    assert!(screen.pixels() != other.pixels());
    for panel in [&screen, &failure] {
        for x in 0..480 {
            for y in [423, 424, 471, 472] {
                assert_eq!(
                    panel.gray_at(x, y) == 0,
                    sinopia_core::touch::list_row(panel, 2, x as u16, y as u16) == Some(1)
                );
            }
        }
    }
    // Repaint the same panel and verify no stale or partial token survives.
    for unsafe_link in [
        "https://login.tailscale.com.evil.test/a/abc",
        "http://login.tailscale.com/a/abc",
        "https://login.tailscale.com/a/abc\nxyz",
        "https://login.tailscale.com/a/ab?token=x",
        "https://login.tailscale.com/a/a\u{202e}B",
        prefix,
        &alloc::format!("{prefix}{}", "W".repeat(81)),
    ] {
        draw_login(&mut screen, unsafe_link).unwrap();
        assert!(screen.pixels() == failure.pixels());
    }
}

#[test]
fn discovery_paginates_exact_names_and_forgets_old_wifi_passwords() {
    let mut f = Form::tailnet();
    f.enable_discovery();
    let mut screen = frame();
    f.draw(&mut screen).unwrap();
    assert_eq!(f.input(SELECT), Action::Scan);
    assert!(f.scanning());
    f.draw(&mut screen).unwrap();
    let mut networks = Networks::default();
    for name in [
        &b""[..],
        b" ",
        b"wrong\nname",
        b"bad\xff",
        &[b'a'; 33],
        b"Home Network",
        b"Home Network",
        &[b'W'; 32],
    ] {
        networks.add(name).unwrap();
    }
    for i in 2..25 {
        networks
            .add(alloc::format!("Wi-Fi {i}").as_bytes())
            .unwrap();
    }
    f.finish_scan(Some(networks));
    let list = f.picker.as_ref().unwrap();
    assert_eq!(list.pages(), 3);
    assert_eq!(list.visible()[0].text(), "Home Network");
    assert_eq!(list.visible()[1].text(), "W".repeat(32));
    f.draw(&mut screen).unwrap();
    assert_eq!(f.input(tap(390, 570)), Action::Redraw);
    assert_eq!(f.input(tap(390, 570)), Action::Redraw);
    f.draw(&mut screen).unwrap();
    assert_eq!(f.input(tap(100, 495)), Action::Redraw);
    assert_eq!(f.fields().0, "Wi-Fi 17");
    type_text(&mut f, 1, "password");
    assert_eq!(f.input(DONE), Action::Redraw);
    type_text(&mut f, 3, "reader");
    assert_eq!(f.input(DONE), Action::Redraw);
    for (name, pass) in [(b"Wi-Fi 17".as_slice(), "password"), (b"New Home", "")] {
        assert_eq!(f.input(tap(190, 133)), Action::Scan);
        let mut results = Networks::default();
        results.add(name).unwrap();
        f.finish_scan(Some(results));
        assert_eq!(f.input(SELECT), Action::Redraw);
        assert_eq!(f.fields().0.as_bytes(), name);
        assert_eq!(f.fields().1, pass);
        assert_eq!(f.fields().3, "reader");
    }
}

#[test]
fn empty_failed_cancelled_and_manual_scan_paths() {
    let mut f = Form::default();
    f.enable_discovery();
    let mut screen = frame();
    assert_eq!(f.input(SELECT), Action::Scan);
    assert_eq!(f.input(BACK), Action::Redraw);
    assert!(!f.scanning());
    f.finish_scan(Some(Networks::default()));
    assert!(f.picker.is_none());
    assert_eq!(f.input(SELECT), Action::Scan);
    f.finish_scan(None);
    f.draw(&mut screen).unwrap();
    assert_eq!(f.input(tap(80, 735)), Action::Scan);
    f.finish_scan(Some(Networks::default()));
    f.draw(&mut screen).unwrap();
    assert_eq!(f.input(NEXT), Action::Redraw);
    assert_eq!(f.input(SELECT), Action::Scan);
    assert_eq!(f.input(tap(210, 655)), Action::Redraw);
    assert!(!f.scanning());
    assert_eq!(f.input(tap(33, 386)), Action::Redraw);
    assert_eq!(f.input(DONE), Action::Redraw);
    assert_eq!(f.fields().0, "q");
}
