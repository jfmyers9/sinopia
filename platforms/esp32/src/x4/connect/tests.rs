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
    assert_eq!(form.input(tap(190, 138 + 90 * index)), Action::Redraw);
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
    let wifi = tap(184, 710);
    let check = tap(364, 708);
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
        if i != 4 {
            assert_eq!(f.input(check), Action::Redraw);
        }
    }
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
}

fn advance(f: &mut Form, event: Event) {
    assert_eq!(f.input(event), Action::Redraw);
}

#[test]
fn buttons_reach_every_field_and_both_checks_without_touch() {
    let mut f = Form::default();
    assert_eq!(f.input(PREV), Action::None);
    for (i, value) in ["1", "11111111", "a.test", "a", "1"]
        .into_iter()
        .enumerate()
    {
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
        // Password editors also have a Show row above the digits.
        if secret(i) {
            advance(&mut f, PREV);
        }
        // Previous wraps to the edit controls, then to Done.
        for event in [PREV, SELECT, PREV, SELECT] {
            advance(&mut f, event);
        }
    }
    assert_eq!(f.fields(), ("1", "11111111", "https://a.test", "a", "1"));
    advance(&mut f, NEXT);
    advance(&mut f, SELECT);
    assert!(f.remember());
    advance(&mut f, NEXT);
    advance(&mut f, SELECT);
    assert!(!f.bookorbit());
    assert_eq!(f.fields().4, "");
    // Re-enter the password after switching the service.
    for event in [
        PREV, PREV, SELECT, SELECT, SELECT, PREV, PREV, SELECT, PREV, SELECT, NEXT, NEXT,
    ] {
        advance(&mut f, event);
    }
    assert_eq!(f.fields().4, "1");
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
    for (i, value) in [(0, "   "), (1, "short"), (3, " user"), (4, "")] {
        assert!(invalid(i, value, false).is_some());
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
                ORIGIN if j % 50 == 0 => b'.',
                _ => b'W',
            };
            f.edit_key(Key::Add(c));
        }
        f.draw(&mut screen).unwrap();
        if secret(i) {
            advance(&mut f, REVEAL);
            f.draw(&mut screen).unwrap();
            advance(&mut f, REVEAL);
        }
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
    for (i, text) in ["local", "12345678", "a.test", "user", "secret"]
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
    for event in [NEXT, NEXT, NEXT, NEXT, NEXT] {
        advance(&mut f, event);
        f.draw(&mut screen).unwrap();
    }
}

#[test]
fn leaving_setup_clears_both_passwords_and_any_draft() {
    let mut blank = frame();
    Form::default().draw(&mut blank).unwrap();
    for exit in [tap(74, 704), BACK, Event::Sleep] {
        let mut f = Form::default();
        for (i, value) in [(1, "12345678"), (4, "secret")] {
            type_text(&mut f, i, value);
            advance(&mut f, DONE);
        }
        type_text(&mut f, 4, "draft");
        advance(&mut f, REVEAL);
        if exit != Event::Sleep {
            advance(&mut f, if exit == BACK { BACK } else { tap(86, 640) });
            assert_eq!(f.fields().4, "secret");
        }
        assert_eq!(f.input(exit), Action::Close);
        assert!(f.edit.is_none());
        assert_eq!(f.fields(), ("", "", "", "", ""));
        let mut cleared = frame();
        f.draw(&mut cleared).unwrap();
        assert!(blank.pixels() == cleared.pixels());
    }
}

const REVEAL: Event = tap(240, 92);

#[test]
fn tailnet_accepts_private_short_or_full_names_without_relaxing_transport() {
    for host in ["reader", "book-1:8443", "Books.fixture.TS.NET:443/"] {
        let origin = alloc::format!("https://{host}");
        assert!(parse_tailnet(&origin).is_some());
    }
    for host in [
        "ts.net",
        "a.ts.net",
        "a.b.c.ts.net",
        "xn--abc.b.ts.net",
        "a.XN--xyz.ts.net",
        "a.b.ts.net.test",
        "a.b.ts.net/path",
        "a.b.ts.net:0443",
        "a.test",
        "123",
        "127.0.0.1",
        "-abc",
        "reader-",
        "xn--abc",
        "reader:0",
        "reader/path",
        "a@reader",
        "a b",
    ] {
        assert!(parse_tailnet(&alloc::format!("https://{host}")).is_none());
    }
    assert!(parse_origin("https://reader").is_none());
    assert!(parse_origin("https://reader:8443").is_none());
    let mut f = Form::tailnet();
    type_text(&mut f, 2, "a.ts.net");
    advance(&mut f, DONE);
    assert!(f.edit.is_some());
    f.draw(&mut frame()).unwrap();
    advance(&mut f, BACK);
    for (i, text) in ["network", "12345678", "reader", "username", "password"]
        .into_iter()
        .enumerate()
    {
        type_text(&mut f, i as u16, text);
        f.draw(&mut frame()).unwrap();
        advance(&mut f, DONE);
    }
    assert_eq!(f.fields().2, "https://reader");
    assert_eq!(f.input(tap(364, 708)), Action::Check);
}

#[test]
fn provider_and_consent_are_independent_and_restore_is_atomic() {
    for mut f in [Form::default(), Form::tailnet()] {
        f.enable_discovery();
        assert!(f.bookorbit());
        assert!(!f.remember());
        advance(&mut f, tap(350, 590));
        assert!(!f.bookorbit());
        assert!(!f.remember());
        advance(&mut f, tap(70, 590));
        assert!(f.remember());
        f.draw(&mut frame()).unwrap();
        type_text(&mut f, 1, "12345678");
        advance(&mut f, DONE);
        type_text(&mut f, 4, "secret");
        advance(&mut f, DONE);
        let origin = if f.supports_tailnet {
            "https://reader"
        } else {
            "https://reader.test"
        };
        assert!(f.restore("name", origin, "account", false));
        assert!(!f.bookorbit());
        assert!(f.remember());
        assert_eq!(f.fields(), ("name", "", origin, "account", ""));
        for (ssid, host, user) in [
            ("", origin, "abc"),
            ("ssid", "http://bad.test", "user"),
            ("ssid", origin, " user"),
            ("a\nb", origin, "user"),
            ("ssid", origin, "é"),
            (&"s".repeat(33), origin, "user"),
            ("ssid", origin, &"x".repeat(257)),
        ] {
            assert!(!f.restore(ssid, host, user, true));
            assert_eq!(f.fields(), ("name", "", origin, "account", ""));
            assert!(!f.bookorbit());
        }
        advance(&mut f, tap(70, 590));
        assert!(!f.remember());
        assert_eq!(f.input(tap(190, 138)), Action::Scan);
        assert!(!f.fast_key(SELECT));
        advance(&mut f, BACK);
        assert_eq!(f.input(BACK), Action::Close);
        assert!(f.bookorbit());
        assert!(!f.remember());
    }
}

#[test]
fn revealed_password_is_local_to_the_editor_and_always_refreshes_fully() {
    for i in [1, 4] {
        let mut f = Form::default();
        let mut masked = frame();
        let mut visible = frame();
        assert!(!f.fast_key(tap(190, 138 + 90 * i)));
        type_text(&mut f, i, "sample 123");
        if i == 1 {
            // A second tap on the field must not activate Show.
            assert_eq!(f.input(tap(190, 228)), Action::None);
            assert!(!f.edit.as_ref().unwrap().revealed);
        }
        f.draw(&mut masked).unwrap();
        for event in [REVEAL, DONE, BACK, tap(86, 640), Event::Sleep, Event::Poll] {
            assert!(!f.fast_key(event));
        }
        for event in [tap(33, 326), tap(410, 570), NEXT, SELECT] {
            assert!(f.fast_key(event));
        }
        advance(&mut f, REVEAL);
        f.draw(&mut visible).unwrap();
        assert!(visible.pixels() != masked.pixels());
        assert!(!f.fast_key(tap(33, 326)));
        assert!(!f.fast_key(REVEAL));
        advance(&mut f, REVEAL);
        f.draw(&mut visible).unwrap();
        assert!(visible.pixels() == masked.pixels());
        advance(&mut f, PREV);
        assert!(!f.fast_key(SELECT));
        advance(&mut f, SELECT);
        assert!(f.edit.as_ref().unwrap().revealed);
        advance(&mut f, DONE);
        type_text(&mut f, i, "");
        f.draw(&mut visible).unwrap();
        assert!(visible.pixels() == masked.pixels());
        // The key-only path to Done also requires a full refresh.
        for e in [PREV, PREV, SELECT, PREV] {
            advance(&mut f, e);
        }
        assert!(!f.fast_key(SELECT));
        advance(&mut f, SELECT);
        assert!(f.edit.is_none());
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
        // Check the three outer finder corners and the quiet zone.
        let first = (85..411)
            .find_map(|y| {
                (50..430)
                    .find(|&x| screen.gray_at(x, y) == 0)
                    .map(|x| (x, y))
            })
            .unwrap();
        let (x, y) = first;
        assert!(x >= 87 && y >= 94);
        assert_eq!(screen.gray_at(479 - x, y), 0);
        assert_eq!(screen.gray_at(x, 493 - y), 0);
        assert!(screen.gray_at(x + 8, y + 8) > 0);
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

#[test]
fn a_changed_server_or_account_requires_a_new_sync_password() {
    for index in [2, 3] {
        let mut f = Form::default();
        assert!(f.restore("local", "https://reader.test", "user", true));
        for (i, value) in [(1, "12345678"), (4, "pass")] {
            type_text(&mut f, i, value);
            advance(&mut f, DONE);
        }
        type_text(&mut f, index, "b");
        advance(&mut f, BACK);
        assert_eq!(f.fields().4, "pass");
        type_text(&mut f, index, "b");
        advance(&mut f, DONE);
        assert_eq!(f.fields().4, "");
        assert_eq!(f.fields().1, "12345678");
        advance(&mut f, tap(364, 708));
        assert_eq!(f.focus, 4);
    }
}

#[test]
fn recalled_passwords_are_replace_only_and_bound_to_the_original_destination() {
    let mut f = Form::tailnet();
    f.can_save_passwords = true;
    let fields = ["demo", "password", "https://reader", "user", "fixture"];
    assert!(f.recall(fields, true));
    f.draw(&mut frame()).unwrap();
    assert_eq!(f.input(SELECT), Action::Check);
    for i in [1, 4] {
        advance(&mut f, tap(190, 138 + 90 * i));
        assert!(f.edit.as_ref().unwrap().draft.0.is_empty());
        advance(&mut f, BACK);
    }
    assert_eq!(f.fields().1, "password");
    assert_eq!(f.fields().4, "fixture");
    for field in [0, 2, 3] {
        assert!(f.recall(fields, true));
        advance(&mut f, tap(240, 590));
        type_text(&mut f, field, "x");
        advance(&mut f, DONE);
        assert_eq!(f.fields().1.is_empty(), field == 0);
        assert_eq!(f.fields().4.is_empty(), field != 0);
    }
    assert!(f.recall(fields, true));
    advance(&mut f, tap(240, 590));
    advance(&mut f, tap(350, 590));
    assert!(f.fields().4.is_empty());
    assert_eq!(f.fields().1, "password");
    type_text(&mut f, 4, "new");
    advance(&mut f, DONE);
    assert_eq!(f.fields().4, "new");
    assert!(!f.recalled[4]);
}

#[test]
fn tailnet_sign_out_requires_confirmation_and_keeps_saved_settings() {
    let menu = tap(370, 34);
    let forget = tap(240, 580);
    assert_eq!(Form::default().input(menu), Action::None);
    let sign_out = tap(240, 480);
    let mut f = Form::tailnet();
    f.persistent_tailnet = true;
    f.can_save_passwords = true;
    assert!(f.recall(
        ["demo", "password", "https://reader", "user", "fixture"],
        true
    ));
    advance(&mut f, NEXT); // Edit setup
    advance(&mut f, SELECT);
    for _ in 0..CONNECTION {
        advance(&mut f, NEXT);
    }
    advance(&mut f, SELECT);
    advance(&mut f, NEXT); // Tailscale -> sign out
    f.draw(&mut frame()).unwrap();
    advance(&mut f, SELECT);
    f.draw(&mut frame()).unwrap();
    advance(&mut f, SELECT); // Keep
    assert!(f.signing_out.is_none());
    advance(&mut f, SELECT);
    advance(&mut f, NEXT);
    advance(&mut f, SELECT);
    advance(&mut f, NEXT);
    assert_eq!(f.input(SELECT), Action::ForgetTailnet);
    assert!(f.signing_out.is_none());
    advance(&mut f, menu);
    advance(&mut f, sign_out);
    assert_eq!(f.input(forget), Action::ForgetTailnet);
    assert!(f.save_passwords && f.recalled[1] && f.recalled[4]);
    assert_eq!(f.fields().1, "password");
    assert_eq!(f.fields().4, "fixture");
    advance(&mut f, menu);
    assert_eq!(f.input(Event::Sleep), Action::Close);
    assert!(f.signing_out.is_none());
}

#[test]
fn server_entry_chooses_the_route_and_rejects_reserved_names_on_direct_only() {
    for (host, private) in [
        ("books.example", false),
        ("books.ts.net.example", false),
        ("books", true),
        ("books.tail.ts.net", true),
    ] {
        for mut f in [Form::default(), Form::tailnet()] {
            type_text(&mut f, 2, host);
            advance(&mut f, DONE);
            if private && !f.supports_tailnet {
                assert!(f.edit.is_some() && f.message.is_some());
                assert!(f.fields().2.is_empty() && !f.uses_tailnet());
                f.draw(&mut frame()).unwrap();
                continue;
            }
            assert!(f.edit.is_none());
            assert_eq!(f.uses_tailnet(), private);
            assert_eq!(f.fields().2, alloc::format!("https://{host}"));
            advance(&mut f, tap(350, 590));
            assert!(!f.bookorbit());
            assert_eq!(f.uses_tailnet(), private);
        }
    }
    for host in [
        "ts.net",
        "reader.TS.nEt:443",
        "x.y.z.ts.net",
        "xn--a.b.ts.net",
        "0x12",
    ] {
        let origin = alloc::format!("https://{host}");
        for mut f in [Form::default(), Form::tailnet()] {
            assert!(!f.restore("demo", &origin, "user", true));
        }
    }
}

#[test]
fn choosing_a_different_route_requires_a_new_address_and_password() {
    let mut f = Form::tailnet();
    f.can_save_passwords = true;
    let menu = tap(374, 34);
    assert!(f.recall(
        ["demo", "password", "https://books.test", "user", "fixture"],
        false
    ));
    advance(&mut f, tap(240, 590));
    for exit in [tap(240, 704), BACK, tap(240, 260)] {
        advance(&mut f, menu);
        assert_eq!(f.input(tap(240, 480)), Action::None); // no persistent sign-in
        advance(&mut f, exit);
        assert_eq!(f.fields().4, "fixture");
        assert!(!f.uses_tailnet());
    }
    advance(&mut f, menu);
    advance(&mut f, tap(240, 360));
    assert!(f.uses_tailnet() && !f.bookorbit());
    assert_eq!(f.fields(), ("demo", "password", "", "user", ""));
    advance(&mut f, tap(364, 708));
    assert_eq!(f.focus, ORIGIN);
    type_text(&mut f, 2, "books");
    advance(&mut f, DONE);
    advance(&mut f, tap(364, 708));
    assert_eq!(f.focus, 4);
    type_text(&mut f, 4, "new");
    advance(&mut f, DONE);
    assert_eq!(f.input(tap(364, 708)), Action::Check);
    advance(&mut f, menu);
    advance(&mut f, PREV);
    advance(&mut f, SELECT);
    assert!(!f.uses_tailnet() && !f.bookorbit());
    assert_eq!(f.fields(), ("demo", "password", "", "user", ""));
}

#[test]
fn invalid_or_cancelled_edits_never_retarget_a_saved_password() {
    let mut f = Form::tailnet();
    f.can_save_passwords = true;
    assert!(f.recall(
        ["demo", "password", "https://books", "user", "fixture"],
        true
    ));
    advance(&mut f, tap(240, 590));
    type_text(&mut f, 2, ".ts.net");
    advance(&mut f, DONE);
    assert!(f.edit.is_some());
    assert_eq!(f.input(tap(364, 708)), Action::None);
    advance(&mut f, BACK);
    assert!(f.uses_tailnet());
    assert_eq!(f.fields().2, "https://books");
    assert_eq!(f.fields().4, "fixture");
    type_text(&mut f, 2, ".example");
    advance(&mut f, DONE);
    assert!(!f.uses_tailnet());
    assert_eq!(f.fields().2, "https://books.example");
    assert_eq!(f.fields().4, "");
    advance(&mut f, tap(364, 708));
    assert_eq!(f.focus, 4);
}

#[test]
fn compact_check_has_no_hidden_setup_targets_or_credential_pixels() {
    let mut f = Form {
        can_save_passwords: true,
        ..Form::default()
    };
    let mut a = frame();
    let mut b = frame();
    let fields = [
        "demo",
        "password",
        "https://books.example",
        "user",
        "fixture",
    ];
    assert!(f.recall(fields, true));
    f.draw(&mut a).unwrap();
    for tap in [tap(190, 228), tap(190, 498), tap(374, 34), tap(190, 708)] {
        assert_eq!(f.input(tap), Action::None);
    }
    assert_eq!(f.input(tap(364, 708)), Action::Check);
    assert!(f.recall(["other", "1234567890", fields[2], "another", "x"], false));
    f.draw(&mut b).unwrap();
    assert!(a.pixels() == b.pixels());
    assert_eq!(f.input(SELECT), Action::Check);
    for exit in [tap(74, 704), BACK, Event::Sleep, SELECT] {
        let mut saved = Form {
            can_save_passwords: true,
            ..Form::default()
        };
        assert!(saved.recall(fields, true));
        if exit == SELECT {
            advance(&mut saved, PREV);
        }
        assert_eq!(saved.input(exit), Action::Close);
        assert_eq!(saved.fields(), ("", "", "", "", ""));
    }
    let long = alloc::format!(
        "https://{}.{}.{}",
        "W".repeat(63),
        "W".repeat(63),
        "W".repeat(24)
    );
    assert_eq!(long.len(), LIMIT[ORIGIN]);
    assert!(f.recall(["demo", "password", &long, "user", "fixture"], true));
    f.draw(&mut b).unwrap();
    assert!(a.pixels() != b.pixels());
}

#[test]
fn global_route_and_saved_summary_do_not_send_a_password_to_a_new_origin() {
    for (endpoint, private) in [("https://books.test", false), ("https://books", true)] {
        let mut f = Form::tailnet();
        f.can_save_passwords = true;
        assert!(f.recall(["", "", endpoint, "user", "secret"], false));
        f.configure(Mode::Account, !private);
        assert_eq!(f.uses_tailnet(), !private);
        assert!(f.route_error().is_some());
        assert_eq!(f.input(tap(240, 570)), Action::Redraw);
        assert_ne!(f.message, None);
        f.configure(Mode::Account, private);
        assert_eq!(f.input(tap(240, 570)), Action::TestService);
        f.draw(&mut frame()).unwrap();
        assert_eq!(f.input(tap(350, 704)), Action::Redraw);
        assert!(!f.summary);
        assert_eq!(f.input(tap(112, 704)), Action::TestService);
        type_text(&mut f, 0, "x");
        assert_eq!(f.input(DONE), Action::Redraw);
        assert!(f.fields().4.is_empty());
        assert_eq!(f.input(tap(112, 704)), Action::Redraw);
        assert_eq!(f.input(tap(76, 42)), Action::Close);
    }
}

#[test]
fn explicit_public_access_clears_both_catalog_credentials_and_keeps_keys_available() {
    let mut f = Form {
        can_save_passwords: true,
        catalog: true,
        ..Form::default()
    };
    assert!(f.recall(["", "", "https://catalog.test", "user", "password"], true));
    f.configure(Mode::Account, false);
    assert_eq!(f.input(SELECT), Action::Redraw); // Edit
    assert_eq!(f.input(tap(125, 416)), Action::Redraw);
    assert!(f.public_catalog());
    assert_eq!(f.fields(), ("", "", "https://catalog.test", "", ""));
    assert_eq!(f.input(tap(190, 228)), Action::None);
    f.draw(&mut frame()).unwrap();
    assert_eq!(f.input(NEXT), Action::Redraw);
    assert_eq!(f.input(SELECT), Action::TestService);
    assert_eq!(f.input(tap(350, 704)), Action::Check);
    assert_eq!(f.input(tap(350, 416)), Action::Redraw);
    assert!(!f.public_catalog());
    assert_eq!(f.input(tap(112, 704)), Action::Redraw);
    assert_eq!(f.input(tap(350, 704)), Action::Redraw);
}

#[test]
fn wifi_fields_scan_test_and_save_are_distinct_from_forgetting() {
    let mut form = Form::default();
    form.configure(Mode::Network, false);
    form.enable_discovery();
    assert_eq!(form.input(tap(112, 138)), Action::Scan);
    assert_eq!(form.input(BACK), Action::Redraw);
    form.saved_network("Demo", "password").unwrap();
    form.draw(&mut frame()).unwrap();
    assert_eq!(form.input(tap(112, 704)), Action::Wifi);
    assert_eq!(form.input(tap(350, 704)), Action::Check);
    assert_eq!(form.input(tap(240, 580)), Action::ForgetAccount);
    assert_eq!(form.input(tap(112, 138)), Action::None);
    assert_eq!(form.input(tap(112, 228)), Action::Redraw);
    assert!(form.edit.as_ref().unwrap().draft.0.is_empty());
    assert_eq!(form.input(BACK), Action::Redraw);
    assert_eq!(form.fields().1, "password");
    assert_eq!(form.input(tap(76, 42)), Action::Close);
}

#[test]
fn nearby_password_header_never_overlaps_reveal_or_key_count() {
    let mut reference = Form::default();
    reference.configure(Mode::Network, false);
    reference.join_network("Cafe").unwrap();
    let mut short = frame();
    reference.draw(&mut short).unwrap();
    let mut other = Form::default();
    other.configure(Mode::Network, false);
    other.join_network(&"W".repeat(32)).unwrap();
    let mut long = frame();
    other.draw(&mut long).unwrap();
    let row = short.stride();
    assert_ne!(&short.pixels()[..64 * row], &long.pixels()[..64 * row]);
    assert_eq!(&short.pixels()[64 * row..], &long.pixels()[64 * row..]);
    for y in 0..64 {
        assert_eq!(
            &short.pixels()[y * row + 42..(y + 1) * row],
            &long.pixels()[y * row + 42..(y + 1) * row]
        );
    }
}
