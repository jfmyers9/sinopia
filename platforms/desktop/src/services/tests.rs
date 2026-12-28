use super::{
    Effect, HostContext, ServicesPanel,
    config::{self, LEGACY_BOOKORBIT_FILE, OPDS_FILE, SYNC_FILE, SessionConfig, SyncEndpoint},
    field::TextField,
    sync::{ProgressDirs, SyncCandidate},
};
use crate::{
    library::{Browser, Opened, reader::Options},
    progress::{ReadingView, statistics::Statistics},
    typography::Typography,
    window::{Shortcut, WindowView, handle_key, handle_key_with_modifiers},
};
use sinopia::networking::MAX_URL;
use sinopia_core::{
    EpubLimits, Frame, ProgressStore, Publication, ReadingPosition, TextReader,
    controls::{Cause, Change, Command::*, ReaderScreen, ReadingEvent},
    touch::Gesture,
    xpointer,
};
use sinopia_kosync::{Document, Service};
use sinopia_storage::{FileProgressStore, FileReader};
use std::{
    cell::RefCell,
    fs,
    io::{BufRead, BufReader, Cursor, ErrorKind, Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use winit::keyboard::{Key, ModifiersState, NamedKey};

const EPUB: &[u8] = include_bytes!("../../tests/fixtures/the-tide-clock.epub");

fn temp_dir(label: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "sinopia-services-{label}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn type_str(view: &mut dyn WindowView, text: &str, frame: &Frame) {
    for ch in text.chars() {
        let key = Key::Character(ch.to_string().into());
        handle_key(view, &key, frame);
    }
}

fn type_panel_str(panel: &mut ServicesPanel, config: &mut SessionConfig, text: &str) {
    for ch in text.chars() {
        let key = Key::Character(ch.to_string().into());
        panel.text_key(&key, config);
    }
}

fn poll_panel_until_idle(panel: &mut ServicesPanel, config: &mut SessionConfig) -> Vec<Effect> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut effects = Vec::new();
    while panel.pending_work() {
        assert!(Instant::now() < deadline, "timed out waiting for worker");
        let effect = panel.advance(config);
        if effect != Effect::None {
            effects.push(effect);
            if !panel.pending_work() {
                break;
            }
            // Sync worker remains alive waiting for user decision once Ready/Applied arrives.
            if matches!(
                panel.screen,
                super::Screen::SyncReview { .. } | super::Screen::SyncUndo { .. }
            ) {
                break;
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    effects
}

fn poll_browser_until_ready<'a, F>(browser: &mut Browser<'a, F>, frame: &Frame)
where
    F: FnMut(&Path, &Frame, u16, Option<sinopia_core::BookId>) -> crate::Result<Opened<'a>>,
{
    let deadline = Instant::now() + Duration::from_secs(10);
    while browser.pending_work() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for browser service worker"
        );
        let changed = browser.advance_with_frame(frame);
        if changed {
            if let Some(panel) = browser.services_panel_mut() {
                if !panel.pending_work()
                    || matches!(
                        panel.screen,
                        super::Screen::SyncReview { .. } | super::Screen::SyncUndo { .. }
                    )
                {
                    break;
                }
            } else {
                break;
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn http_reply(status: &str, extra_headers: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n{extra_headers}\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

fn with_mock_server<R>(
    mut handler: impl FnMut(&str, &str, &[(String, String)], &[u8]) -> Vec<u8> + Send,
    run: impl FnOnce(&str) -> R,
) -> (R, Vec<(String, String)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let seen_worker = Arc::clone(&seen);
    let result = thread::scope(|scope| {
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let worker = scope.spawn(move || {
            loop {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        if stop_rx.recv_timeout(Duration::from_millis(2))
                            == Err(mpsc::RecvTimeoutError::Disconnected)
                        {
                            return;
                        }
                        continue;
                    }
                    Err(_) => return,
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&stream);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    if reader.read_line(&mut head).unwrap_or(0) == 0 {
                        break;
                    }
                }
                let mut lines = head.lines();
                let Some(first) = lines.next() else {
                    continue;
                };
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("").to_owned();
                let path = parts.next().unwrap_or("").to_owned();
                let mut headers = Vec::new();
                let mut content_len = 0u64;
                for line in lines {
                    if let Some((name, val)) = line.split_once(':') {
                        let name = name.trim().to_ascii_lowercase();
                        let val = val.trim().to_owned();
                        if name == "content-length" {
                            content_len = val.parse().unwrap_or(0);
                        }
                        headers.push((name, val));
                    }
                }
                let mut body = Vec::new();
                reader.take(content_len).read_to_end(&mut body).unwrap();
                seen_worker
                    .lock()
                    .unwrap()
                    .push((method.clone(), path.clone()));
                let response = handler(&method, &path, &headers, &body);
                let _ = stream.write_all(&response);
            }
        });
        let r = run(&origin);
        drop(stop_tx);
        worker.join().unwrap();
        r
    });
    let log = seen.lock().unwrap().clone();
    (result, log)
}

#[test]
fn opds_url_and_koreader_sync_config_persist_independently_and_support_legacy_fallback() {
    // 1. Arbitrary HTTPS OPDS feed URLs + loopback HTTP with port.
    for valid in [
        "https://standardebooks.org/feeds/opds",
        "https://calibre.example.org/opds",
        "https://books.example.org/api/v1/opds",
        "https://machine.tailnet.ts.net/opds.xml",
        "https://catalog.example.org:8443/feeds/atom?lang=en",
        "http://127.0.0.1:80/calibre/opds",
        "http://[::1]:8090/opds",
    ] {
        assert_eq!(config::normalize_opds_url(valid).as_deref(), Some(valid));
        assert!(config::opds_url(valid).is_some());
    }

    for bad_opds in [
        "",
        "http://example.invalid/opds",
        "http://localhost:80/opds",
        "http://127.0.0.1/opds",
        "http://[::1]/opds",
        "http://127.1:80/opds",
        "http://127.0.0.1:0/opds",
        "https://@host/opds",
        "https://user:secret@host/opds",
        "https://host:0/opds",
        "https://host/opds#frag",
        "https://bad..host/opds",
        "https://-host/opds",
        "https://host/opds café",
        "https://host/opds\n",
        "ftp://host/opds",
        &format!("https://host/{}", "x".repeat(MAX_URL)),
    ] {
        assert_eq!(
            config::normalize_opds_url(bad_opds),
            None,
            "accepted OPDS URL {bad_opds:?}"
        );
    }

    // 2. Bare sync origins (for Standard KOSync and BookOrbit).
    for (input, expected) in [
        (
            "https://sync.koreader.rocks/",
            "https://sync.koreader.rocks",
        ),
        (
            "https://books.example.invalid",
            "https://books.example.invalid",
        ),
        ("https://host:8443", "https://host:8443"),
        ("http://127.0.0.1:80/", "http://127.0.0.1:80"),
        ("http://[::1]:8090", "http://[::1]:8090"),
    ] {
        assert_eq!(config::normalize_origin(input).as_deref(), Some(expected));
    }
    for bad_origin in [
        "",
        "http://example.invalid:80",
        "http://localhost:80",
        "http://127.0.0.1",
        "https://user:secret@host",
        "https://host/api/v1/koreader",
        "https://host?a=1",
        "https://host#frag",
    ] {
        assert_eq!(
            config::normalize_origin(bad_origin),
            None,
            "accepted origin {bad_origin:?}"
        );
    }

    let root = temp_dir("config");
    let settings = root.join("settings");
    assert_eq!(config::load_opds_url(&settings).unwrap(), None);
    assert_eq!(config::load_sync_config(&settings).unwrap(), None);

    // 3. Independent opds.url persistence.
    config::save_opds_url(&settings, "https://standardebooks.org/feeds/opds").unwrap();
    assert_eq!(
        fs::read_to_string(settings.join(OPDS_FILE)).unwrap(),
        "Sinopia OPDS v1\nhttps://standardebooks.org/feeds/opds\n"
    );
    assert_eq!(
        config::load_opds_url(&settings).unwrap().as_deref(),
        Some("https://standardebooks.org/feeds/opds")
    );
    // Invalid write never clobbers valid saved opds.url.
    assert!(config::save_opds_url(&settings, "https://user:pass@bad.invalid/opds").is_err());
    assert_eq!(
        config::load_opds_url(&settings).unwrap().as_deref(),
        Some("https://standardebooks.org/feeds/opds")
    );

    // 4. Independent koreader-sync.conf persistence for both kosync and bookorbit modes.
    config::save_sync_config(&settings, "https://sync.koreader.rocks/", Service::KoSync).unwrap();
    assert_eq!(
        fs::read_to_string(settings.join(SYNC_FILE)).unwrap(),
        "Sinopia KOReader Sync v1\nkosync\nhttps://sync.koreader.rocks\n"
    );
    assert_eq!(
        config::load_sync_config(&settings).unwrap(),
        Some(SyncEndpoint {
            origin: "https://sync.koreader.rocks".into(),
            service: Service::KoSync,
        })
    );

    config::save_sync_config(&settings, "http://127.0.0.1:80/", Service::BookOrbit).unwrap();
    assert_eq!(
        fs::read_to_string(settings.join(SYNC_FILE)).unwrap(),
        "Sinopia KOReader Sync v1\nbookorbit\nhttp://127.0.0.1:80\n"
    );
    assert_eq!(
        config::load_sync_config(&settings).unwrap(),
        Some(SyncEndpoint {
            origin: "http://127.0.0.1:80".into(),
            service: Service::BookOrbit,
        })
    );

    // Foreign / malformed files are rejected without deleting or overwriting.
    config::forget_opds_url(&settings).unwrap();
    config::forget_sync_config(&settings).unwrap();
    assert!(!settings.join(OPDS_FILE).exists());
    assert!(!settings.join(SYNC_FILE).exists());

    for raw in [
        b"https://standardebooks.org/feeds/opds\n".as_slice(),
        b"Sinopia OPDS v2\nhttps://standardebooks.org/feeds/opds\n",
        b"Sinopia OPDS v1\nhttps://secret@example.invalid/opds\n",
    ] {
        fs::write(settings.join(OPDS_FILE), raw).unwrap();
        assert!(config::load_opds_url(&settings).is_err());
        assert!(config::save_opds_url(&settings, "https://standardebooks.org/feeds/opds").is_err());
        assert!(config::forget_opds_url(&settings).is_err());
        assert_eq!(fs::read(settings.join(OPDS_FILE)).unwrap(), raw);
    }
    fs::remove_file(settings.join(OPDS_FILE)).unwrap();

    for raw in [
        b"Sinopia KOReader Sync v1\nunknown\nhttps://sync.koreader.rocks\n".as_slice(),
        b"Sinopia KOReader Sync v2\nkosync\nhttps://sync.koreader.rocks\n",
        b"Sinopia KOReader Sync v1\nkosync\nhttps://secret@sync.koreader.rocks\n",
    ] {
        fs::write(settings.join(SYNC_FILE), raw).unwrap();
        assert!(config::load_sync_config(&settings).is_err());
        assert!(
            config::save_sync_config(&settings, "https://sync.koreader.rocks", Service::KoSync)
                .is_err()
        );
        assert!(config::forget_sync_config(&settings).is_err());
        assert_eq!(fs::read(settings.join(SYNC_FILE)).unwrap(), raw);
    }
    fs::remove_file(settings.join(SYNC_FILE)).unwrap();

    // 5. Legacy `bookorbit.origin` fallback when dedicated files are absent.
    fs::write(
        settings.join(LEGACY_BOOKORBIT_FILE),
        "Sinopia BookOrbit v1\nhttps://books.example.org\n",
    )
    .unwrap();
    let loaded = SessionConfig::load(Some(settings.clone()));
    assert_eq!(
        loaded.opds_url.as_deref(),
        Some("https://books.example.org/api/v1/opds")
    );
    assert!(loaded.opds_remembered && loaded.opds_from_legacy);
    assert_eq!(
        loaded.sync_origin.as_deref(),
        Some("https://books.example.org")
    );
    assert_eq!(loaded.sync_service, Service::BookOrbit);
    assert!(loaded.sync_remembered && loaded.sync_from_legacy);
    assert!(loaded.opds_auth.is_none() && loaded.sync_auth.is_none());

    // Dedicated opds.url overrides only OPDS; KOReader Sync still reads legacy fallback.
    config::save_opds_url(&settings, "https://standardebooks.org/feeds/opds").unwrap();
    let mixed = SessionConfig::load(Some(settings.clone()));
    assert_eq!(
        mixed.opds_url.as_deref(),
        Some("https://standardebooks.org/feeds/opds")
    );
    assert!(!mixed.opds_from_legacy);
    assert_eq!(
        mixed.sync_origin.as_deref(),
        Some("https://books.example.org")
    );
    assert_eq!(mixed.sync_service, Service::BookOrbit);
    assert!(mixed.sync_from_legacy);

    // Forgetting legacy OPDS migrates legacy Sync to koreader-sync.conf and removes bookorbit.origin.
    config::forget_opds_url(&settings).unwrap();
    let mut legacy_session = SessionConfig::load(Some(settings.clone()));
    assert!(legacy_session.opds_from_legacy && legacy_session.sync_from_legacy);
    let mut legacy_panel =
        ServicesPanel::open_opds(HostContext::default(), &SessionConfig::default());
    // Manually place panel on OpdsSettings (rows: 0 Browse, 1 Sign in, 2 Change, 3 Remember, 4 Forget).
    for _ in 0..4 {
        assert_eq!(
            legacy_panel.command(Down, &mut legacy_session),
            Effect::Redraw
        );
    }
    assert_eq!(
        legacy_panel.command(Select, &mut legacy_session),
        Effect::Redraw
    );
    assert!(legacy_session.opds_url.is_none());
    assert!(!settings.join(LEGACY_BOOKORBIT_FILE).exists());
    let reloaded = SessionConfig::load(Some(settings.clone()));
    assert_eq!(reloaded.opds_url, None);
    assert_eq!(
        reloaded.sync_origin.as_deref(),
        Some("https://books.example.org")
    );
    assert_eq!(reloaded.sync_service, Service::BookOrbit);
    assert!(!reloaded.sync_from_legacy);

    // SessionConfig separates OPDS and KOReader credentials strictly.
    let mut session = SessionConfig::load(Some(settings.clone()));
    session.opds_auth = Some(("opds-u".into(), "opds-p".into()));
    session.sync_auth = Some(("sync-u".into(), "sync-p".into()));
    // Changing OPDS URL clears only OPDS auth, leaving KOReader auth untouched.
    session.set_opds("https://calibre.example.org/opds".into(), false);
    assert!(session.opds_auth.is_none() && session.sync_auth.is_some());
    // Changing sync protocol mode clears only KOReader auth, leaving OPDS auth untouched.
    session.opds_auth = Some(("opds-u".into(), "opds-p".into()));
    session.set_sync_service(Service::KoSync);
    assert!(session.sync_auth.is_none() && session.opds_auth.is_some());

    // Device ID is deterministic and does not leak local paths.
    let id1 = config::device_id(Some(&settings));
    let id2 = config::device_id(Some(&settings));
    assert_eq!(id1, id2);
    assert!(id1.starts_with("sinopia-"));
    assert!(!id1.contains("settings") && !id1.contains("sinopia-services"));

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn bookorbit_quick_setup_preset_configures_both_and_keeps_them_independently_editable() {
    let root = temp_dir("preset");
    let settings = root.join("settings");
    let mut config = SessionConfig::load(Some(settings.clone()));
    let mut panel = ServicesPanel::open_opds(HostContext::default(), &config);

    // Unconfigured OpdsSettings rows: 0 Set OPDS feed URL…, 1 Quick setup: BookOrbit…, 2 Close.
    assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
    assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
    assert!(panel.text_input_focused());
    type_panel_str(&mut panel, &mut config, "https://books.example.org/");
    panel.text_key(&Key::Named(NamedKey::Enter), &mut config);
    assert!(!panel.text_input_focused());
    assert!(
        panel
            .title(&config)
            .contains("Quick setup: BookOrbit  •  Save https://books.example.org?")
    );

    // Row 0: Remember both -> writes both opds.url and koreader-sync.conf!
    assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
    assert_eq!(
        config.opds_url.as_deref(),
        Some("https://books.example.org/api/v1/opds")
    );
    assert_eq!(
        config.sync_origin.as_deref(),
        Some("https://books.example.org")
    );
    assert_eq!(config.sync_service, Service::BookOrbit);
    assert_eq!(
        config::load_opds_url(&settings).unwrap().as_deref(),
        Some("https://books.example.org/api/v1/opds")
    );
    assert_eq!(
        config::load_sync_config(&settings).unwrap(),
        Some(SyncEndpoint {
            origin: "https://books.example.org".into(),
            service: Service::BookOrbit,
        })
    );

    // Now forget OPDS URL independently (rows: 0 Browse, 1 Sign in, 2 Change URL, 3 Forget URL).
    for _ in 0..3 {
        assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
    }
    assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
    assert!(config.opds_url.is_none());
    assert_eq!(config::load_opds_url(&settings).unwrap(), None);
    // KOReader Sync remains intact and saved!
    assert_eq!(
        config.sync_origin.as_deref(),
        Some("https://books.example.org")
    );
    assert_eq!(
        config::load_sync_config(&settings).unwrap(),
        Some(SyncEndpoint {
            origin: "https://books.example.org".into(),
            service: Service::BookOrbit,
        })
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn text_field_edits_utf8_and_masks_passwords_completely() {
    let mut plain = TextField::new("", false, 16);
    for ch in ["é", "a", "b", "\n"] {
        plain.edit(&Key::Character(ch.into()));
    }
    assert_eq!(plain.value(), "éab");
    plain.edit(&Key::Named(NamedKey::ArrowLeft));
    plain.edit(&Key::Character("X".into()));
    assert_eq!(plain.value(), "éaXb");
    plain.edit(&Key::Named(NamedKey::Backspace));
    assert_eq!(plain.value(), "éab");
    plain.edit(&Key::Named(NamedKey::Home));
    plain.edit(&Key::Named(NamedKey::Delete));
    assert_eq!(plain.value(), "ab");
    plain.edit(&Key::Named(NamedKey::Clear));
    assert_eq!(plain.value(), "");

    let mut pass = TextField::new("", true, 64);
    for ch in ["s", "3", "c", "r", "e", "t"] {
        pass.edit(&Key::Character(ch.into()));
    }
    assert_eq!(pass.value(), "s3cret");
    assert!(pass.masked());
    let shown = pass.display();
    assert_eq!(shown, "••••••|");
    for forbidden in ["s", "3", "c", "r", "e", "t"] {
        assert!(!shown.contains(forbidden));
    }
    pass.edit(&Key::Named(NamedKey::ArrowLeft));
    pass.edit(&Key::Named(NamedKey::ArrowLeft));
    assert_eq!(pass.display(), "••••|••");
}

#[test]
fn shortcuts_modifier_guards_password_masking_and_fluid_hidpi_resize_work_offline() {
    let root = temp_dir("ui");
    let books = root.join("books");
    let settings = root.join("settings");
    let state = root.join("state");
    let stats = root.join("stats");
    let progress = root.join("progress");
    fs::create_dir_all(&books).unwrap();
    fs::write(books.join("tide.epub"), EPUB).unwrap();

    let mut frame = Frame::new(480, 800, 384_000).unwrap();
    let types = Typography::load(&frame, 24, Default::default(), Some(settings.clone())).unwrap();
    let types_ref = &types;
    let progress_for_open = progress.clone();
    let stats_for_open = stats.clone();
    let mut browser = Browser::with_state(
        books.clone(),
        Some(state),
        Statistics::new(Some(stats.clone())),
        move |path: &Path, frame: &Frame, scale: u16, expected| {
            Options {
                typography: types_ref,
                limits: EpubLimits::default(),
            }
            .open_edition(
                (path, expected),
                frame,
                scale,
                Some(FileProgressStore::new(&progress_for_open)),
                || None,
                Statistics::new(Some(stats_for_open.clone())),
            )
        },
    );
    browser.set_settings(Some(settings.clone()));
    while browser.advance() {}

    // Cmd/Ctrl+O and Cmd/Ctrl+K must NOT open overlays.
    for modifier in [ModifiersState::SUPER, ModifiersState::CONTROL] {
        for key in ["o", "O", "k", "K"] {
            assert_eq!(
                handle_key_with_modifiers(
                    &mut browser,
                    &Key::Character(key.into()),
                    modifier,
                    &frame
                ),
                Change::None
            );
            assert!(browser.service_title().is_none());
        }
    }

    // Press O to open OPDS setup directly.
    assert_eq!(
        handle_key(&mut browser, &Key::Character("o".into()), &frame),
        Change::Opened
    );
    assert!(browser.menu_open());
    assert!(
        browser
            .service_title()
            .unwrap()
            .starts_with("OPDS catalog  •  Not configured")
    );
    browser.draw(&mut frame);
    assert!(frame.pixels().iter().any(|&p| p != 255));

    // Enter opens "Set OPDS feed URL…" text field; typing 'o', 'k', 's', '=' types into field!
    assert_eq!(browser.command(Select, &frame), Change::Redraw);
    assert!(browser.search_focused());
    type_str(
        &mut browser,
        "https://standardebooks.org/feeds/opds",
        &frame,
    );
    // Cmd+= while typing must not trigger zoom shortcut.
    assert_eq!(
        handle_key_with_modifiers(
            &mut browser,
            &Key::Character("=".into()),
            ModifiersState::SUPER,
            &frame
        ),
        Change::Redraw
    );
    handle_key(&mut browser, &Key::Named(NamedKey::Backspace), &frame);
    assert!(
        browser
            .service_title()
            .unwrap()
            .contains("https://standardebooks.org/feeds/opds")
    );

    // Submit OPDS URL -> Trust confirmation -> "Use for this session" (row 1).
    handle_key(&mut browser, &Key::Named(NamedKey::Enter), &frame);
    assert!(!browser.search_focused());
    assert_eq!(browser.command(Down, &frame), Change::Redraw);
    assert_eq!(browser.command(Select, &frame), Change::Redraw);
    assert!(config::load_opds_url(&settings).unwrap().is_none());
    assert_eq!(
        browser.services_config_mut().opds_url.as_deref(),
        Some("https://standardebooks.org/feeds/opds")
    );

    // Fluid resize to 200% HiDPI keeps OPDS overlay open and redraws cleanly!
    let mut retina = Frame::new(1280, 1720, 1280 * 1720).unwrap();
    assert!(browser.resize(&retina, 200));
    assert!(browser.service_title().is_some());
    browser.draw(&mut retina);
    assert!(retina.pixels().iter().any(|&p| p != 255));

    // Enter OPDS Sign in (row 1 after Browse OPDS catalog) -> verify password never leaks to title!
    assert_eq!(browser.command(Down, &retina), Change::Redraw);
    assert_eq!(browser.command(Select, &retina), Change::Redraw);
    assert!(browser.search_focused());
    type_str(&mut browser, "alice", &retina);
    handle_key(&mut browser, &Key::Named(NamedKey::Enter), &retina);
    assert!(browser.search_focused());
    let password = "  sécret  99 ";
    assert_eq!(browser.paste_text(password, &retina), Change::Redraw);
    assert_eq!(browser.paste_text(&"x".repeat(512), &retina), Change::None);
    assert_eq!(browser.paste_text("invalid\nline", &retina), Change::None);
    let panel = browser.services_panel_mut().unwrap();
    let super::Screen::AuthPass { field, .. } = &panel.screen else {
        panic!("expected the password field");
    };
    assert_eq!(field.value(), password);
    assert_eq!(
        field.display(),
        format!("{}|", "•".repeat(password.chars().count()))
    );
    let pass_title = browser.service_title().unwrap();
    assert!(pass_title.contains("hidden"));
    assert!(!pass_title.contains("sécret"));
    handle_key(&mut browser, &Key::Named(NamedKey::Escape), &retina);
    assert!(!browser.search_focused());

    // Remember OPDS URL from OPDS settings (row 3: 0 Browse, 1 Sign in, 2 Change URL, 3 Remember).
    for _ in 0..3 {
        assert_eq!(browser.command(Down, &retina), Change::Redraw);
    }
    assert_eq!(browser.command(Select, &retina), Change::Redraw);
    assert_eq!(
        config::load_opds_url(&settings).unwrap().as_deref(),
        Some("https://standardebooks.org/feeds/opds")
    );
    // Dismiss note -> Esc closes OPDS panel cleanly.
    assert_eq!(browser.command(Select, &retina), Change::Redraw);
    assert_eq!(browser.command(Back, &retina), Change::Closed);
    assert!(browser.service_title().is_none());

    // Now press K to open KOReader Sync setup directly (defaults to Standard KOSync).
    assert_eq!(
        handle_key(&mut browser, &Key::Character("k".into()), &retina),
        Change::Opened
    );
    assert!(
        browser
            .service_title()
            .unwrap()
            .contains("KOReader sync  •  Not configured (Standard KOSync)")
    );
    // Toggle mode (row 1) -> switches to BookOrbit and back to Standard KOSync.
    assert_eq!(browser.command(Down, &retina), Change::Redraw);
    assert_eq!(browser.command(Select, &retina), Change::Redraw);
    assert!(browser.service_title().unwrap().contains("(BookOrbit)"));
    assert_eq!(browser.command(Select, &retina), Change::Redraw);
    assert!(
        browser
            .service_title()
            .unwrap()
            .contains("(Standard KOSync)")
    );
    // Pressing K again toggles the KOReader Sync panel closed.
    assert_eq!(
        handle_key(&mut browser, &Key::Character("K".into()), &retina),
        Change::Closed
    );
    assert!(browser.service_title().is_none());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn generic_opds_feed_path_supports_anonymous_and_basic_auth_browse_search_and_download() {
    let root = temp_dir("opds");
    let books = root.join("books");
    let settings = root.join("settings");
    let state = root.join("state");
    let stats = root.join("stats");
    let progress = root.join("progress");
    fs::create_dir_all(&books).unwrap();
    // Pre-create colliding filename to verify downloads never overwrite existing files.
    let existing = books.join("OPDS Tide Clock.epub");
    fs::write(&existing, b"do-not-overwrite").unwrap();

    let root_feed = r#"<feed xmlns="http://www.w3.org/2005/Atom">
        <title>Calibre Library</title>
        <link rel="search" type="application/atom+xml" href="/calibre/search?q={searchTerms}"/>
        <entry>
            <title>Fiction</title>
            <link rel="subsection" type="application/atom+xml" href="/calibre/fiction"/>
        </entry>
    </feed>"#;
    let fiction_feed = r#"<feed xmlns="http://www.w3.org/2005/Atom">
        <title>Fiction</title>
        <link rel="next" href="/calibre/fiction?page=2"/>
    </feed>"#;
    let search_feed = r#"<feed xmlns="http://www.w3.org/2005/Atom">
        <title>Search Results</title>
        <entry>
            <title>Tide Clock</title>
            <author><name>Sinopia</name></author>
            <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/calibre/books/tide.epub"/>
        </entry>
    </feed>"#;

    let ((), requests) = with_mock_server(
        move |method, path, headers, _| {
            assert_eq!(method, "GET");
            assert!(headers.iter().all(|(k, _)| !k.starts_with("x-auth-")));
            let auth = headers
                .iter()
                .find(|(k, _)| k == "authorization")
                .map(|(_, v)| v.as_str());
            match path {
                "/public/opds" => {
                    assert_eq!(
                        auth, None,
                        "anonymous OPDS feed must not send Authorization"
                    );
                    http_reply(
                        "200 OK",
                        "Content-Type: application/atom+xml\r\n",
                        br#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Public Feed</title></feed>"#,
                    )
                }
                "/calibre/opds" => {
                    assert_eq!(auth, Some("Basic b3BkczpzZWNyZXQ=")); // opds:secret
                    http_reply(
                        "200 OK",
                        "Content-Type: application/atom+xml\r\n",
                        root_feed.as_bytes(),
                    )
                }
                "/calibre/fiction" => {
                    assert_eq!(auth, Some("Basic b3BkczpzZWNyZXQ="));
                    http_reply(
                        "200 OK",
                        "Content-Type: application/atom+xml\r\n",
                        fiction_feed.as_bytes(),
                    )
                }
                "/calibre/search?q=tide" => {
                    assert_eq!(auth, Some("Basic b3BkczpzZWNyZXQ="));
                    http_reply(
                        "200 OK",
                        "Content-Type: application/atom+xml\r\n",
                        search_feed.as_bytes(),
                    )
                }
                "/calibre/books/tide.epub" => {
                    assert_eq!(auth, Some("Basic b3BkczpzZWNyZXQ="));
                    http_reply("200 OK", "Content-Type: application/epub+zip\r\n", EPUB)
                }
                other => panic!("unexpected OPDS request: {other}"),
            }
        },
        |origin| {
            let frame = Frame::new(480, 800, 384_000).unwrap();
            let types =
                Typography::load(&frame, 24, Default::default(), Some(settings.clone())).unwrap();
            let types_ref = &types;
            let progress_for_open = progress.clone();
            let stats_for_open = stats.clone();
            let mut browser = Browser::with_state(
                books.clone(),
                Some(state.clone()),
                Statistics::new(Some(stats.clone())),
                move |path: &Path, frame: &Frame, scale: u16, expected| {
                    Options {
                        typography: types_ref,
                        limits: EpubLimits::default(),
                    }
                    .open_edition(
                        (path, expected),
                        frame,
                        scale,
                        Some(FileProgressStore::new(&progress_for_open)),
                        || None,
                        Statistics::new(Some(stats_for_open.clone())),
                    )
                },
            );
            browser.set_settings(Some(settings.clone()));
            while browser.advance() {}

            // 1. Anonymous public OPDS feed at custom path `/public/opds`.
            browser
                .services_config_mut()
                .set_opds(format!("{origin}/public/opds"), false);
            assert_eq!(browser.shortcut(Shortcut::Opds, &frame), Change::Opened);
            poll_browser_until_ready(&mut browser, &frame);
            assert!(browser.service_title().unwrap().contains("Public Feed"));
            assert_eq!(browser.command(Back, &frame), Change::Closed);

            // 2. Authenticated non-BookOrbit OPDS feed at `/calibre/opds`.
            browser
                .services_config_mut()
                .set_opds(format!("{origin}/calibre/opds"), false);
            browser.services_config_mut().opds_auth = Some(("opds".into(), "secret".into()));

            // Press O -> directly connects and opens the configured OPDS feed!
            assert_eq!(browser.shortcut(Shortcut::Opds, &frame), Change::Opened);
            poll_browser_until_ready(&mut browser, &frame);
            assert!(browser.service_title().unwrap().contains("Calibre Library"));

            // Row 0: Search catalog…, Row 1: ▸ Fiction -> open Fiction subsection.
            assert_eq!(browser.command(Down, &frame), Change::Redraw);
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            poll_browser_until_ready(&mut browser, &frame);
            assert!(browser.service_title().unwrap().contains("Fiction"));

            // Esc pops catalog history back to root without a network call.
            assert_eq!(browser.command(Back, &frame), Change::Redraw);
            assert!(browser.service_title().unwrap().contains("Calibre Library"));

            // Back restores focus to Fiction on row 1.
            assert_eq!(browser.command(Up, &frame), Change::Redraw);
            // Row 0: Search catalog… -> type "tide" -> Enter.
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            assert!(browser.search_focused());
            type_str(&mut browser, "tide", &frame);
            handle_key(&mut browser, &Key::Named(NamedKey::Enter), &frame);
            poll_browser_until_ready(&mut browser, &frame);
            assert!(browser.service_title().unwrap().contains("Search Results"));

            // Row 0: EPUB · Tide Clock — Sinopia -> "Download to library" (row 1).
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            assert_eq!(browser.command(Down, &frame), Change::Redraw);
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            poll_browser_until_ready(&mut browser, &frame);
            assert!(
                browser
                    .service_title()
                    .unwrap()
                    .contains("Downloaded to library")
            );
            let downloaded_1 = books.join("OPDS Tide Clock 2.epub");
            assert_eq!(fs::read(&existing).unwrap(), b"do-not-overwrite");
            assert_eq!(fs::read(&downloaded_1).unwrap(), EPUB);

            // Dismiss note -> select EPUB -> "Download and open" (row 0)!
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            poll_browser_until_ready(&mut browser, &frame);
            assert!(browser.service_title().is_none());
            assert_eq!(browser.content().page_number(), Some(1));
            let downloaded_2 = books.join("OPDS Tide Clock 3.epub");
            assert_eq!(fs::read(&downloaded_2).unwrap(), EPUB);
        },
    );

    assert_eq!(
        requests,
        vec![
            ("GET".into(), "/public/opds".into()),
            ("GET".into(), "/calibre/opds".into()),
            ("GET".into(), "/calibre/fiction".into()),
            ("GET".into(), "/calibre/search?q=tide".into()),
            ("GET".into(), "/calibre/books/tide.epub".into()),
            ("GET".into(), "/calibre/books/tide.epub".into()),
        ]
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn sync_settings_open_offline_and_show_status_even_for_a_new_book() {
    let mut config = SessionConfig::default();
    config.set_sync("https://sync.example.org".into(), Service::KoSync, false);
    config.sync_auth = Some(("reader".into(), "secret".into()));
    let book = SyncCandidate {
        expected_id: None,
        path: "tide.epub".into(),
        title: "The Tide Clock".into(),
        has_save: false,
    };
    for active in [true, false] {
        let context = HostContext {
            active_book: active.then(|| book.clone()),
            library_epubs: vec![book.clone()],
            progress_dirs: None,
            ..Default::default()
        };
        let mut panel = ServicesPanel::open_sync(context, &config);
        panel.set_sync_status("Offline · saved locally");
        let view = panel.build_view(&config);
        assert!(view.info.iter().any(|row| row.contains("Offline")));
        assert!(view.actions[0].starts_with("Review"));
        assert!(!panel.pending_work() && !panel.reviewed_sync());
        if !active {
            assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
            assert!(matches!(panel.screen, super::Screen::SyncPickBook { .. }));
            assert_eq!(panel.command(Back, &mut config), Effect::Redraw);
        }
        assert_eq!(panel.command(Back, &mut config), Effect::Closed);
    }
}

/// Exercise the visible actions using the same geometry as a tap. A short
/// viewport still has to expose every account control without keyboard paging.
fn tap_sync_action(panel: &mut ServicesPanel, config: &mut SessionConfig, label: &str) {
    let mut frame = Frame::new(320, 400, 128_000).unwrap();
    let view = panel.build_view(config);
    assert_eq!(view.page_start, 0);
    assert!(view.actions.len() <= super::PAGE_SIZE);
    let (rows, focus) = view.visible_rows();
    assert!(focus < rows.len());
    // Shared draw_list uses a 12-unit text area with a 1.25-unit font.
    for action in &view.actions {
        let consumed = sinopia_core::controls::labels::draw(
            &mut frame,
            crate::DEFAULT_FONT,
            action,
            0,
            0,
            25,
            240,
        );
        assert_eq!(consumed, action.len(), "clipped action: {action}");
    }
    assert!(!rows.join(" ").contains("private-password"));
    let index = view
        .actions
        .iter()
        .position(|action| action == label)
        .unwrap_or_else(|| panic!("missing {label} in {:?}", view.actions));
    let x = 160;
    let y = (0..400)
        .find(|&y| view.map_tap(&frame, x, y) == Some(index))
        .unwrap();
    panel.draw(&mut frame, config);
    assert_eq!(
        panel.touch(Gesture::Tap(x, y), &frame, config),
        Effect::Redraw
    );
    assert!(!panel.pending_work() && !panel.reviewed_sync());
}

#[test]
fn automatic_sync_requires_consent_and_a_saved_login_to_survive_restart() {
    let temp = tempfile::tempdir().unwrap();
    let settings = temp.path();
    let origin = "https://sync.example.org";
    // SessionConfig's test backend keeps Keychain operations in memory.
    config::save_sync_config(settings, origin, Service::KoSync).unwrap();
    let load = || SessionConfig::load(Some(settings.to_path_buf()));
    let mut config = load();
    config
        .set_sync_auth("reader".into(), "private-password".into())
        .unwrap();
    let mut panel = ServicesPanel::open_sync(HostContext::default(), &config);
    assert!(!config.automatic_sync());
    assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
    assert!(
        panel
            .build_view(&config)
            .info
            .contains(&"Until you quit".into())
    );
    assert!(!config.automatic_sync());
    assert_eq!(panel.command(Back, &mut config), Effect::Redraw);
    assert!(!config.automatic_sync());

    tap_sync_action(&mut panel, &mut config, "Automatic sync · Off");
    tap_sync_action(&mut panel, &mut config, "Turn on");
    assert!(config.automatic_sync());
    let cold = load();
    assert!(cold.sync_auth.is_none() && !cold.automatic_sync());

    tap_sync_action(&mut panel, &mut config, "Save login in Keychain");
    assert!(config.login_remembered());
    assert!(!config.automatic_sync());
    tap_sync_action(&mut panel, &mut config, "Continue");
    tap_sync_action(&mut panel, &mut config, "Automatic sync · Off");
    assert!(
        panel
            .build_view(&config)
            .info
            .contains(&"Also after restart".into())
    );
    tap_sync_action(&mut panel, &mut config, "Turn on");
    let mut cold = load();
    assert!(cold.login_remembered() && cold.automatic_sync());
    let mut panel = ServicesPanel::open_sync(HostContext::default(), &cold);
    tap_sync_action(&mut panel, &mut cold, "Automatic sync · On");
    assert!(!load().automatic_sync());
    tap_sync_action(&mut panel, &mut cold, "Forget Keychain login");
    assert!(cold.sync_auth.is_some() && !cold.login_remembered());
    assert!(load().sync_auth.is_none());
    tap_sync_action(&mut panel, &mut cold, "Save login in Keychain");
    tap_sync_action(&mut panel, &mut cold, "Sign out and forget login");
    assert!(cold.sync_auth.is_none() && load().sync_auth.is_none());
}

#[test]
fn server_menu_and_failed_changes_keep_the_sync_settings_reachable() {
    let temp = tempfile::tempdir().unwrap();
    let mut config = SessionConfig::load(Some(temp.path().to_path_buf()));
    config.set_sync("https://sync.example.org".into(), Service::KoSync, false);
    config
        .set_sync_auth("reader".into(), "private-password".into())
        .unwrap();
    let mut panel = ServicesPanel::open_sync(
        HostContext {
            active_book: Some(SyncCandidate {
                expected_id: None,
                path: "test.epub".into(),
                title: "Test".into(),
                has_save: false,
            }),
            ..Default::default()
        },
        &config,
    );
    assert!(!config.can_remember_login());
    tap_sync_action(&mut panel, &mut config, "Remember sync server");
    tap_sync_action(&mut panel, &mut config, "Continue");
    assert!(config.can_remember_login());
    // A second instance changed the endpoint. The panel must surface the
    // refusal to persist this login, without losing the active session.
    config::save_sync_config(temp.path(), "https://other.example.org", Service::KoSync).unwrap();
    tap_sync_action(&mut panel, &mut config, "Save login in Keychain");
    let view = panel.build_view(&config);
    assert!(view.info.join(" ").contains("Sync settings changed"));
    config::save_sync_config(temp.path(), "https://sync.example.org", Service::KoSync).unwrap();
    tap_sync_action(&mut panel, &mut config, "Continue");
    assert!(!config.login_remembered());
    tap_sync_action(&mut panel, &mut config, "Automatic sync · Off");
    tap_sync_action(&mut panel, &mut config, "Turn on");
    tap_sync_action(&mut panel, &mut config, "Server settings…");
    tap_sync_action(&mut panel, &mut config, "Switch to BookOrbit");
    assert!(config.sync_auth.is_none() && !config.automatic_sync());
    tap_sync_action(&mut panel, &mut config, "Back");
    assert_eq!(panel.command(Back, &mut config), Effect::Closed);
}

#[test]
fn koreader_sync_works_end_to_end_for_both_standard_kosync_and_bookorbit() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let prefix = match service {
            Service::KoSync => "",
            Service::BookOrbit => "/api/v1/koreader",
        };
        let label = match service {
            Service::KoSync => "kosync",
            Service::BookOrbit => "bookorbit",
        };
        let root = temp_dir(&format!("sync-{label}"));
        let books = root.join("books");
        let settings = root.join("settings");
        let state = root.join("state");
        let stats = root.join("stats");
        let progress = root.join("progress");
        fs::create_dir_all(&books).unwrap();
        let epub_path = books.join("tide.epub");
        fs::write(&epub_path, EPUB).unwrap();

        let publication =
            Publication::open(FileReader::from(fs::File::open(&epub_path).unwrap())).unwrap();
        let book_id = publication.book_id();
        let digest = Document::fingerprint(Cursor::new(EPUB))
            .unwrap()
            .digest()
            .to_owned();

        let remote_pos = ReadingPosition {
            chapter: Some(0),
            byte_offset: 54,
        };
        let remote_pointer = xpointer::encode_at(
            &FileReader::from(fs::File::open(&epub_path).unwrap()),
            remote_pos,
            EpubLimits::default(),
            || false,
        )
        .unwrap()
        .unwrap();
        let local_pos = ReadingPosition {
            chapter: Some(0),
            byte_offset: 0,
        };

        #[derive(Clone)]
        struct ServerRecord {
            progress: String,
            percentage: f64,
            timestamp: u64,
        }
        let server_state = Arc::new(Mutex::new(Some(ServerRecord {
            progress: remote_pointer.clone(),
            percentage: 0.45,
            timestamp: 2_000_000,
        })));
        let put_count = Arc::new(AtomicUsize::new(0));
        let saw_timestamp_in_put = Arc::new(Mutex::new(None::<bool>));

        let srv_state = Arc::clone(&server_state);
        let srv_puts = Arc::clone(&put_count);
        let srv_ts = Arc::clone(&saw_timestamp_in_put);
        let expected_auth_path = format!("{prefix}/users/auth");
        let expected_progress_path = format!("{prefix}/syncs/progress/{digest}");
        let expected_put_path = format!("{prefix}/syncs/progress");

        let ((), _) = with_mock_server(
            move |method, path, headers, body| {
                assert!(
                    headers
                        .iter()
                        .any(|(k, v)| k == "x-auth-user" && v == "reader")
                );
                assert!(headers.iter().any(|(k, _)| k == "x-auth-key"));
                assert!(headers.iter().all(|(k, _)| k != "authorization"));
                if method == "GET" && path == expected_auth_path {
                    return http_reply("200 OK", "", br#"{"authorized":"OK"}"#);
                }
                if method == "GET" && path == expected_progress_path {
                    let guard = srv_state.lock().unwrap();
                    let json = match guard.as_ref() {
                        Some(rec) => format!(
                            r#"{{"document":"{digest}","progress":"{}","percentage":{},"device":"KOReader","device_id":"ko-1","timestamp":{}}}"#,
                            rec.progress, rec.percentage, rec.timestamp
                        ),
                        None => "{}".to_owned(),
                    };
                    return http_reply("200 OK", "", json.as_bytes());
                }
                if method == "PUT" && path == expected_put_path {
                    srv_puts.fetch_add(1, Ordering::Relaxed);
                    let text = std::str::from_utf8(body).unwrap();
                    *srv_ts.lock().unwrap() = Some(text.contains("\"timestamp\":"));
                    let prog_start =
                        text.find("\"progress\":\"").unwrap() + "\"progress\":\"".len();
                    let prog_end = prog_start + text[prog_start..].find('"').unwrap();
                    let prog = text[prog_start..prog_end].to_owned();
                    let ts = 3_000_000;
                    *srv_state.lock().unwrap() = Some(ServerRecord {
                        progress: prog,
                        percentage: 0.2,
                        timestamp: ts,
                    });
                    let reply = format!(r#"{{"document":"{digest}","timestamp":{ts}}}"#);
                    return http_reply("200 OK", "", reply.as_bytes());
                }
                panic!("unexpected {label} sync request: {method} {path}");
            },
            |origin| {
                let mut frame = Frame::new(480, 800, 384_000).unwrap();
                let types =
                    Typography::load(&frame, 24, Default::default(), Some(settings.clone()))
                        .unwrap();

                // 1. Fresh download (no prior local .position file): Use remote + Undo!
                {
                    let mut config = SessionConfig::load(Some(settings.clone()));
                    config.set_sync(origin.to_owned(), service, false);
                    config.sync_auth = Some(("reader".into(), "syncpass".into()));
                    let mut panel = ServicesPanel::open_sync_for(
                        SyncCandidate {
                            expected_id: None,
                            path: epub_path.clone(),
                            title: "The Tide Clock".into(),
                            has_save: false,
                        },
                        HostContext {
                            library_dir: Some(books.clone()),
                            active_book: None,
                            library_epubs: vec![],
                            progress_dirs: Some(ProgressDirs {
                                current: progress.clone(),
                                previous: None,
                            }),
                        },
                        &config,
                    );
                    assert!(panel.reviewed_sync());
                    poll_panel_until_idle(&mut panel, &mut config);
                    // Choices for unopened book: Keep (0), Use remote (1) — NO upload!
                    assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
                    assert_eq!(panel.command(Down, &mut config), Effect::None);
                    assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
                    let effects = poll_panel_until_idle(&mut panel, &mut config);
                    assert!(effects.contains(&Effect::Restored {
                        book: book_id,
                        position: remote_pos,
                    }));
                    assert_eq!(
                        FileProgressStore::new(&progress).load(book_id).unwrap(),
                        Some(remote_pos)
                    );
                    // Undo removes stray save file for an unopened book!
                    assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
                    assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
                    let undo_effects = poll_panel_until_idle(&mut panel, &mut config);
                    assert!(undo_effects.contains(&Effect::Restored {
                        book: book_id,
                        position: local_pos,
                    }));
                    assert_eq!(
                        FileProgressStore::new(&progress).load(book_id).unwrap(),
                        None
                    );
                }

                // 2. Active book in Browser: open book, turn one page, press K directly ->
                //    Use remote live-reloads ReadingView, Undo restores it, zero synthetic turns!
                let types_ref = &types;
                let progress_for_open = progress.clone();
                let stats_for_open = stats.clone();
                let mut browser = Browser::with_state(
                    books.clone(),
                    Some(state.clone()),
                    Statistics::new(Some(stats.clone())),
                    move |path: &Path, frame: &Frame, scale: u16, expected| {
                        Options {
                            typography: types_ref,
                            limits: EpubLimits::default(),
                        }
                        .open_edition(
                            (path, expected),
                            frame,
                            scale,
                            Some(FileProgressStore::new(&progress_for_open)),
                            || None,
                            Statistics::new(Some(stats_for_open.clone())),
                        )
                    },
                );
                browser.set_settings(Some(settings.clone()));
                browser.set_progress_dir(progress.clone());
                browser
                    .services_config_mut()
                    .set_sync(origin.to_owned(), service, false);
                browser.services_config_mut().sync_auth =
                    Some(("reader".into(), "syncpass".into()));
                while browser.advance() {}

                // Open the EPUB and turn one page so it has a real local save.
                assert_eq!(browser.command(Select, &frame), Change::Redraw);
                assert_eq!(browser.command(Right, &frame), Change::Turned);
                let saved_after_turn = FileProgressStore::new(&progress)
                    .load(book_id)
                    .unwrap()
                    .unwrap();
                let page_before_sync = browser.content().chapter_title().unwrap().to_owned();

                // Opening K is offline. Select the first action to start manual review.
                assert_eq!(browser.shortcut(Shortcut::Sync, &frame), Change::Opened);
                assert!(!browser.pending_work());
                assert_eq!(browser.command(Select, &frame), Change::Redraw);
                poll_browser_until_ready(&mut browser, &frame);

                // Keep (row 0) leaves both local and remote untouched, then closes on Continue.
                assert_eq!(browser.command(Select, &frame), Change::Redraw);
                assert_eq!(
                    FileProgressStore::new(&progress).load(book_id).unwrap(),
                    Some(saved_after_turn)
                );
                assert_eq!(put_count.load(Ordering::Relaxed), 0);
                assert_eq!(browser.command(Select, &frame), Change::Closed);

                // Open K, review again and choose Use remote (row 1).
                assert_eq!(browser.shortcut(Shortcut::Sync, &frame), Change::Opened);
                assert_eq!(browser.command(Select, &frame), Change::Redraw);
                poll_browser_until_ready(&mut browser, &frame);
                assert_eq!(browser.command(Down, &frame), Change::Redraw);
                assert_eq!(browser.command(Select, &frame), Change::Redraw);
                poll_browser_until_ready(&mut browser, &frame);
                assert_eq!(
                    FileProgressStore::new(&progress).load(book_id).unwrap(),
                    Some(remote_pos)
                );
                assert_ne!(browser.content().chapter_title().unwrap(), page_before_sync);

                // Undo -> restores saved_after_turn AND reloads active ReadingView back!
                assert_eq!(browser.command(Down, &frame), Change::Redraw);
                assert_eq!(browser.command(Select, &frame), Change::Redraw);
                poll_browser_until_ready(&mut browser, &frame);
                assert_eq!(
                    FileProgressStore::new(&progress).load(book_id).unwrap(),
                    Some(saved_after_turn)
                );
                assert_eq!(browser.content().chapter_title().unwrap(), page_before_sync);
                // Dismiss note (closes sync overlay) -> close book -> turns == 1!
                assert_eq!(browser.command(Select, &frame), Change::Closed);
                assert_eq!(browser.command(Back, &frame), Change::Redraw);
                let (records, _) = sinopia_statistics::FileStore::new(&stats)
                    .load(book_id)
                    .unwrap();
                assert_eq!(records.totals(None).turns, 1);

                // 3. Approximate remote pointer -> offers Jump near this % locally, NEVER upload!
                *server_state.lock().unwrap() = Some(ServerRecord {
                    progress: "/body/unsupported/pointer[99]".into(),
                    percentage: 0.60,
                    timestamp: 2_500_000,
                });
                {
                    let mut config = SessionConfig::load(Some(settings.clone()));
                    config.set_sync(origin.to_owned(), service, false);
                    config.sync_auth = Some(("reader".into(), "syncpass".into()));
                    let mut panel = ServicesPanel::open_sync_for(
                        SyncCandidate {
                            expected_id: None,
                            path: epub_path.clone(),
                            title: "The Tide Clock".into(),
                            has_save: true,
                        },
                        HostContext {
                            library_dir: Some(books.clone()),
                            active_book: None,
                            library_epubs: vec![],
                            progress_dirs: Some(ProgressDirs {
                                current: progress.clone(),
                                previous: None,
                            }),
                        },
                        &config,
                    );
                    poll_panel_until_idle(&mut panel, &mut config);
                    assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
                    assert_eq!(panel.command(Down, &mut config), Effect::None);
                    assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
                    poll_panel_until_idle(&mut panel, &mut config);
                    assert_eq!(put_count.load(Ordering::Relaxed), 0);
                    assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
                    assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
                    poll_panel_until_idle(&mut panel, &mut config);
                }

                // 4. Upload local (`Push local` for Standard KOSync, `Set remote to local now`
                //    for BookOrbit) -> explicit confirmation + recheck + read-back!
                *server_state.lock().unwrap() = Some(ServerRecord {
                    progress: remote_pointer.clone(),
                    percentage: 0.45,
                    timestamp: 2_000_000,
                });
                {
                    let mut config = SessionConfig::load(Some(settings.clone()));
                    config.set_sync(origin.to_owned(), service, false);
                    config.sync_auth = Some(("reader".into(), "syncpass".into()));
                    let mut panel = ServicesPanel::open_sync_for(
                        SyncCandidate {
                            expected_id: None,
                            path: epub_path.clone(),
                            title: "The Tide Clock".into(),
                            has_save: true,
                        },
                        HostContext {
                            library_dir: Some(books.clone()),
                            active_book: None,
                            library_epubs: vec![],
                            progress_dirs: Some(ProgressDirs {
                                current: progress.clone(),
                                previous: None,
                            }),
                        },
                        &config,
                    );
                    poll_panel_until_idle(&mut panel, &mut config);
                    assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
                    assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
                    assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
                    assert!(panel.title(&config).contains("Confirm sync upload"));
                    assert_eq!(put_count.load(Ordering::Relaxed), 0);
                    assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
                    assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
                    poll_panel_until_idle(&mut panel, &mut config);
                    assert_eq!(put_count.load(Ordering::Relaxed), 1);
                    assert_eq!(
                        *saw_timestamp_in_put.lock().unwrap(),
                        Some(service == Service::BookOrbit)
                    );
                    assert!(
                        matches!(&panel.screen, super::Screen::Note { message, .. } if message.contains("verified"))
                    );
                }

                browser.draw(&mut frame);
            },
        );

        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn opening_opds_and_sync_while_reading_pauses_time_preserves_passage_and_book_actions_work() {
    let root = temp_dir("overlay-time");
    let books = root.join("books");
    let settings = root.join("settings");
    let state = root.join("state");
    fs::create_dir_all(&books).unwrap();
    let epub_path = books.join("tide.epub");
    fs::write(&epub_path, EPUB).unwrap();

    let mut frame = Frame::new(480, 800, 384_000).unwrap();
    let events: Rc<RefCell<Vec<ReadingEvent>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&events);

    let mut browser = Browser::with_state(
        books.clone(),
        Some(state),
        Statistics::new(None),
        move |path: &Path, frame: &Frame, _scale: u16, _| {
            let pub_book = Publication::open(FileReader::from(fs::File::open(path)?))?;
            let id = pub_book.book_id();
            let reader = TextReader::from_publication(
                pub_book.into(),
                0,
                crate::DEFAULT_FONT,
                frame,
                sinopia_core::TextStyle::new(24),
            )?;
            let screen = ReaderScreen::new(reader, crate::DEFAULT_FONT, 24);
            let sink = Rc::clone(&sink);
            let view = ReadingView::new(
                screen,
                Option::<sinopia_storage::MemoryProgressStore>::None,
                false,
                None,
                move |event| sink.borrow_mut().push(event),
            )?;
            Ok((id, Box::new(view)))
        },
    );
    browser.set_settings(Some(settings));
    while browser.advance() {}

    // Open EPUB and render initial passage.
    assert_eq!(browser.command(Select, &frame), Change::Redraw);
    browser.draw(&mut frame);
    let page_before = frame.pixels().to_vec();
    let anchor_before = browser.content().page_number();

    // Test both O (OPDS) and K (KOReader Sync) while reading: pause time, ignore occlusion, resume!
    for shortcut in [Shortcut::Opds, Shortcut::Sync] {
        events.borrow_mut().clear();
        assert_eq!(browser.shortcut(shortcut, &frame), Change::Opened);
        let causes: Vec<_> = events.borrow().iter().map(|e| e.cause).collect();
        assert_eq!(causes, vec![Cause::Hidden]);

        // Window occlusion + un-occlusion while overlay is open must NOT unhide reader prematurely!
        browser.lifecycle(Cause::Hidden);
        browser.lifecycle(Cause::Shown);
        let causes: Vec<_> = events.borrow().iter().map(|e| e.cause).collect();
        assert_eq!(causes, vec![Cause::Hidden]);

        // Esc closes overlay -> emits Cause::Shown, preserves exact passage, zero turns!
        assert_eq!(browser.command(Back, &frame), Change::Closed);
        let causes: Vec<_> = events.borrow().iter().map(|e| e.cause).collect();
        assert_eq!(causes, vec![Cause::Hidden, Cause::Shown]);
        browser.draw(&mut frame);
        assert_eq!(frame.pixels(), page_before);
        assert_eq!(browser.content().page_number(), anchor_before);
    }

    // Back to library: check Library options ("OPDS catalog…" row 6, "KOReader sync…" row 7).
    assert_eq!(browser.command(Back, &frame), Change::Redraw);
    assert_eq!(
        browser.touch(Gesture::Tap(240, 780), &frame),
        Change::Opened
    );
    for _ in 0..6 {
        assert_eq!(browser.command(Down, &frame), Change::Redraw);
    }
    assert_eq!(browser.command(Select, &frame), Change::Opened);
    assert!(browser.service_title().unwrap().starts_with("OPDS catalog"));
    assert_eq!(browser.command(Back, &frame), Change::Closed);

    assert_eq!(
        browser.touch(Gesture::Tap(240, 780), &frame),
        Change::Opened
    );
    for _ in 0..7 {
        assert_eq!(browser.command(Down, &frame), Change::Redraw);
    }
    assert_eq!(browser.command(Select, &frame), Change::Opened);
    assert!(
        browser
            .service_title()
            .unwrap()
            .starts_with("KOReader sync")
    );
    assert_eq!(browser.command(Back, &frame), Change::Closed);

    // EPUB Actions::book: 0 Open, 1 Favourite, 2 Finished, 3 KOReader sync…, 4 Back.
    assert_eq!(
        browser.touch(Gesture::Hold(240, 90), &frame),
        Change::Opened
    );
    for _ in 0..3 {
        assert_eq!(browser.command(Down, &frame), Change::Redraw);
    }
    assert_eq!(browser.command(Select, &frame), Change::Opened);
    assert!(
        browser
            .service_title()
            .unwrap()
            .starts_with("KOReader sync")
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn separate_opds_and_koreader_sign_in_sign_out_and_single_book_k_shortcut() {
    const OPDS_PASSWORD: &str = " pá  ss ";
    const SYNC_PASSWORD: &str = " sync  clé ";
    let root = temp_dir("auth-and-single");
    let settings = root.join("settings");
    let epub_path = root.join("solo.epub");
    fs::write(&epub_path, EPUB).unwrap();

    // Verify independent servers/paths: OPDS at `/custom/opds` and Standard KOSync at `/users/auth`.
    let ((), requests) = with_mock_server(
        |method, path, headers, _| {
            assert_eq!(method, "GET");
            match path {
                "/custom/opds" => {
                    let auth = "Basic b3BkczogcMOhICBzcyA=";
                    assert!(
                        headers
                            .iter()
                            .any(|(k, v)| k == "authorization" && v == auth)
                    );
                    assert!(headers.iter().all(|(k, _)| !k.starts_with("x-auth-")));
                    http_reply(
                        "200 OK",
                        "Content-Type: application/atom+xml\r\n",
                        br#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Books</title></feed>"#,
                    )
                }
                "/users/auth" => {
                    assert!(
                        headers
                            .iter()
                            .any(|(k, v)| k == "x-auth-user" && v == "syncu")
                    );
                    assert!(headers.iter().any(|(k, _)| k == "x-auth-key"));
                    assert!(headers.iter().all(|(k, _)| k != "authorization"));
                    http_reply("200 OK", "", br#"{"authorized":"OK"}"#)
                }
                other => panic!("unexpected auth request: {other}"),
            }
        },
        |origin| {
            let mut config = SessionConfig::load(Some(settings.clone()));

            // 1. Configure OPDS URL via UI (no network request yet), then sign in to OPDS.
            let mut opds_panel = ServicesPanel::open_opds(HostContext::default(), &config);
            assert_eq!(opds_panel.command(Select, &mut config), Effect::Redraw); // Set OPDS feed URL…
            type_panel_str(
                &mut opds_panel,
                &mut config,
                &format!("{origin}/custom/opds"),
            );
            opds_panel.text_key(&Key::Named(NamedKey::Enter), &mut config);
            assert_eq!(opds_panel.command(Down, &mut config), Effect::Redraw); // Use for this session
            assert_eq!(opds_panel.command(Select, &mut config), Effect::Redraw);
            // OpdsSettings rows: 0 Browse, 1 OPDS · Sign in.
            assert_eq!(opds_panel.command(Down, &mut config), Effect::Redraw);
            assert_eq!(opds_panel.command(Select, &mut config), Effect::Redraw);
            type_panel_str(&mut opds_panel, &mut config, "opds");
            opds_panel.text_key(&Key::Named(NamedKey::Enter), &mut config);
            assert_eq!(opds_panel.paste_text(OPDS_PASSWORD), Effect::Redraw);
            opds_panel.text_key(&Key::Named(NamedKey::Enter), &mut config);
            assert_eq!(opds_panel.command(Select, &mut config), Effect::Redraw); // Test and sign in
            poll_panel_until_idle(&mut opds_panel, &mut config);
            assert_eq!(
                config.opds_auth,
                Some(("opds".into(), OPDS_PASSWORD.into()))
            );
            assert!(config.sync_auth.is_none());

            // 2. Sign in to Standard KOSync via SyncSettings (row 0: KOReader · Sign in).
            config.set_sync(origin.to_owned(), Service::KoSync, false);
            let mut sync_panel = ServicesPanel::open_sync(HostContext::default(), &config);
            assert_eq!(sync_panel.command(Select, &mut config), Effect::Redraw);
            type_panel_str(&mut sync_panel, &mut config, "syncu");
            sync_panel.text_key(&Key::Named(NamedKey::Enter), &mut config);
            assert_eq!(sync_panel.paste_text(SYNC_PASSWORD), Effect::Redraw);
            sync_panel.text_key(&Key::Named(NamedKey::Enter), &mut config);
            assert_eq!(sync_panel.command(Select, &mut config), Effect::Redraw); // Test and sign in
            poll_panel_until_idle(&mut sync_panel, &mut config);
            assert_eq!(
                config.sync_auth,
                Some(("syncu".into(), SYNC_PASSWORD.into()))
            );
            assert_eq!(
                config.opds_auth,
                Some(("opds".into(), OPDS_PASSWORD.into()))
            );

            // 3. Sign out OPDS leaves KOReader signed in.
            assert_eq!(opds_panel.command(Select, &mut config), Effect::Redraw); // dismiss note
            assert_eq!(opds_panel.command(Down, &mut config), Effect::Redraw); // OPDS · Sign out
            assert_eq!(opds_panel.command(Select, &mut config), Effect::Redraw);
            assert!(config.opds_auth.is_none() && config.sync_auth.is_some());

            // 4. Sign out KOReader.
            assert_eq!(sync_panel.command(Select, &mut config), Effect::Redraw); // dismiss note
            assert_eq!(sync_panel.command(Down, &mut config), Effect::Redraw); // past Automatic sync
            assert_eq!(sync_panel.command(Select, &mut config), Effect::Redraw); // KOReader · Sign out
            assert!(config.sync_auth.is_none());
        },
    );
    assert_eq!(
        requests,
        vec![
            ("GET".into(), "/custom/opds".into()),
            ("GET".into(), "/users/auth".into()),
        ]
    );

    // Single-book Launcher opens KOReader Sync directly on K, pauses reading time, and resumes on Esc.
    let frame = Frame::new(480, 800, 384_000).unwrap();
    let events: Rc<RefCell<Vec<Cause>>> = Rc::new(RefCell::new(Vec::new()));
    let pub_book =
        Publication::open(FileReader::from(fs::File::open(&epub_path).unwrap())).unwrap();
    let book_id = pub_book.book_id();
    let reader = TextReader::from_publication(
        pub_book.into(),
        0,
        crate::DEFAULT_FONT,
        &frame,
        sinopia_core::TextStyle::new(24),
    )
    .unwrap();
    let sink = Rc::clone(&events);
    let mut reading = ReadingView::new(
        ReaderScreen::new(reader, crate::DEFAULT_FONT, 24),
        Option::<sinopia_storage::MemoryProgressStore>::None,
        false,
        None,
        move |event: ReadingEvent| sink.borrow_mut().push(event.cause),
    )
    .unwrap();
    reading.lifecycle(Cause::Open);
    let mut launcher = crate::launcher::Launcher::single_book(
        Box::new(reading),
        Some(epub_path),
        Some(book_id),
        Some(settings),
        |_, _, _, _| Err("unused".into()),
    );
    assert_eq!(launcher.shortcut(Shortcut::Sync, &frame), Change::Opened);
    assert!(
        launcher
            .service_title()
            .unwrap()
            .starts_with("KOReader sync")
    );
    assert_eq!(*events.borrow(), vec![Cause::Open, Cause::Hidden]);
    assert_eq!(launcher.command(Back, &frame), Change::Closed);
    assert!(launcher.service_title().is_none());
    assert_eq!(
        *events.borrow(),
        vec![Cause::Open, Cause::Hidden, Cause::Shown]
    );

    fs::remove_dir_all(root).unwrap();
}

mod handoff;

mod copies;

#[test]
fn fluid_catalog_clicks_page_locally_and_back_returns_to_the_selected_section() {
    let mut entries = String::from(
        r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>New arrivals</title>
        <entry><title>Authors</title><link rel="subsection" type="application/atom+xml" href="/authors"/></entry>"#,
    );
    for (n, (title, author)) in [
        ("The Tide Clock", "Mara Vale"),
        ("Night Atlas", "Theo North"),
        ("The Long Way to the Northern Sea", "Lila Moss"),
        ("Paper Moons", "Kai Rowan"),
        ("A Map of Small Islands", "Amelia Chen"),
        ("The Lighthouse Keeper", "Will Marsh"),
    ]
    .into_iter()
    .enumerate()
    {
        entries.push_str(&format!(r#"<entry><title>{title}</title><author><name>{author}</name></author>
            <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/books/{n}"/></entry>"#));
    }
    entries.push_str(r#"<entry><title>Series</title><link rel="subsection" type="application/atom+xml" href="/series"/></entry></feed>"#);
    let ((), requests) = with_mock_server(
        |_, _, _, _| {
            http_reply(
                "200 OK",
                "Content-Type: application/atom+xml\r\n",
                entries.as_bytes(),
            )
        },
        |origin| {
            let mut config = SessionConfig::default();
            config.set_opds(format!("{origin}{}", config::BOOKORBIT_OPDS_PATH), false);
            let mut panel = ServicesPanel::open_opds(HostContext::default(), &config);
            poll_panel_until_idle(&mut panel, &mut config);
            let frame = Frame::new(1100, 730, 1100 * 730).unwrap();
            let mut pixels = vec![0; 1100 * 730];
            panel.command(Down, &mut config);
            panel.paint(&config, &mut pixels, 1100, 100, 0xfaf9f7, 0x22242a);
            let book = Gesture::Tap(190, 205);
            assert_eq!(panel.touch(book, &frame, &mut config), Effect::Redraw);
            panel.paint(&config, &mut pixels, 1100, 100, 0xfaf9f7, 0x22242a);
            assert_eq!(panel.touch(book, &frame, &mut config), Effect::None);
            panel.command(Back, &mut config);
            assert_eq!(panel.current_focus(), 1);
            panel.paint(&config, &mut pixels, 1100, 100, 0xfaf9f7, 0x22242a);
            assert_eq!(
                panel.touch(Gesture::Tap(550, 690), &frame, &mut config),
                Effect::Redraw
            );
            assert_eq!(panel.current_focus(), 7);
            panel.command(Select, &mut config);
            poll_panel_until_idle(&mut panel, &mut config);
            assert_eq!(panel.command(Back, &mut config), Effect::Redraw);
            assert_eq!(panel.current_focus(), 7);
        },
    );
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].1, "/series");
}
