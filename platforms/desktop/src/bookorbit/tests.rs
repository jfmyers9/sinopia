use super::{
    BookOrbitPanel, Effect, HostContext,
    config::{self, ORIGIN_FILE, SessionConfig},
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
use sinopia_kosync::Document;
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
        "sinopia-bookorbit-{label}-{}-{}",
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

fn poll_panel_until_idle(panel: &mut BookOrbitPanel, config: &mut SessionConfig) -> Vec<Effect> {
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
    F: FnMut(&Path, &Frame, u16) -> crate::Result<Opened<'a>>,
{
    let deadline = Instant::now() + Duration::from_secs(10);
    while browser.pending_work() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for browser BookOrbit worker"
        );
        let changed = browser.advance_with_frame(frame);
        if changed {
            if let Some(panel) = browser.bookorbit_panel_mut() {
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
fn origin_validation_and_persistence_are_strict_and_credential_free() {
    for (input, expected) in [
        (
            "https://Books.example.invalid/",
            "https://Books.example.invalid",
        ),
        ("https://host:8443", "https://host:8443"),
        ("http://127.0.0.1:80/", "http://127.0.0.1:80"),
        ("http://[::1]:8090", "http://[::1]:8090"),
    ] {
        assert_eq!(config::normalize_origin(input).as_deref(), Some(expected));
        assert!(config::opds_endpoint(input).is_some());
    }

    for bad in [
        "",
        "http://example.invalid:80",
        "http://localhost:80",
        "http://127.0.0.1",
        "http://[::1]",
        "http://127.1:80",
        "http://127.0.0.1:0",
        "https://@host",
        "https://user:secret@host",
        "https://host:0",
        "https://host/api/v1/opds",
        "https://host/..",
        "https://host?secret=1",
        "https://host#secret",
        "https://bad..host",
        "https://-host",
        "ftp://host",
        &"x".repeat(MAX_URL + 1),
    ] {
        assert_eq!(config::normalize_origin(bad), None, "accepted {bad:?}");
    }

    let root = temp_dir("config");
    let settings = root.join("settings");
    assert_eq!(config::load_origin(&settings).unwrap(), None);

    config::save_origin(&settings, "https://books.example.invalid/").unwrap();
    assert_eq!(
        fs::read_to_string(settings.join(ORIGIN_FILE)).unwrap(),
        "Sinopia BookOrbit v1\nhttps://books.example.invalid\n"
    );
    assert_eq!(
        config::load_origin(&settings).unwrap().as_deref(),
        Some("https://books.example.invalid")
    );

    // Replacing preserves exact port spelling and atomic persistence.
    config::save_origin(&settings, "http://127.0.0.1:80/").unwrap();
    assert_eq!(
        config::load_origin(&settings).unwrap().as_deref(),
        Some("http://127.0.0.1:80")
    );

    // Invalid writes never clobber the valid saved origin.
    assert!(config::save_origin(&settings, "https://secret@bad.invalid").is_err());
    assert_eq!(
        config::load_origin(&settings).unwrap().as_deref(),
        Some("http://127.0.0.1:80")
    );

    // Forget removes the record cleanly.
    config::forget_origin(&settings).unwrap();
    assert_eq!(config::load_origin(&settings).unwrap(), None);
    assert!(!settings.join(ORIGIN_FILE).exists());

    // Malformed / foreign files are rejected without deleting or overwriting.
    for raw in [
        b"https://books.example.invalid\n".as_slice(),
        b"Sinopia BookOrbit v2\nhttps://books.example.invalid\n",
        b"Sinopia BookOrbit v1\nhttps://secret@books.example.invalid\n",
    ] {
        fs::write(settings.join(ORIGIN_FILE), raw).unwrap();
        assert!(config::load_origin(&settings).is_err());
        assert!(config::save_origin(&settings, "https://books.example.invalid").is_err());
        assert!(config::forget_origin(&settings).is_err());
        assert_eq!(fs::read(settings.join(ORIGIN_FILE)).unwrap(), raw);
    }

    // SessionConfig separates OPDS and KOReader logins and clears both on server change.
    let mut session = SessionConfig::load(Some(settings.clone()));
    assert!(session.opds.is_none() && session.sync.is_none());
    session.set_server("https://a.example.invalid".into(), false);
    session.opds = Some(("opds-user".into(), "opds-pass".into()));
    session.sync = Some(("sync-user".into(), "sync-pass".into()));
    session.sign_out_opds();
    assert!(session.opds.is_none() && session.sync.is_some());
    session.set_server("https://b.example.invalid".into(), false);
    assert!(session.opds.is_none() && session.sync.is_none());

    // Device ID is deterministic and does not contain local directory names.
    let id1 = config::device_id(Some(&settings));
    let id2 = config::device_id(Some(&settings));
    assert_eq!(id1, id2);
    assert!(id1.starts_with("sinopia-"));
    assert!(!id1.contains("settings") && !id1.contains("sinopia-bookorbit"));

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
fn bookorbit_ui_input_routing_touch_and_fluid_resize_work_offline() {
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
        move |path: &Path, frame: &Frame, scale: u16| {
            Options {
                typography: types_ref,
                limits: EpubLimits::default(),
            }
            .open_scaled(
                path,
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

    // Press B to open BookOrbit hub.
    assert_eq!(
        handle_key(&mut browser, &Key::Character("b".into()), &frame),
        Change::Opened
    );
    assert!(browser.menu_open());
    assert!(
        browser
            .bookorbit_title()
            .unwrap()
            .starts_with("BookOrbit  •  Not configured")
    );
    browser.draw(&mut frame);
    assert!(frame.pixels().iter().any(|&p| p != 255));

    // Enter opens "Set up server…" text field; typing 'b', 's', 'a', '=' goes into field, never shortcuts!
    assert_eq!(browser.command(Select, &frame), Change::Redraw);
    assert!(browser.search_focused());
    type_str(&mut browser, "https://books.example.invalid", &frame);
    // Cmd+B / Cmd+= while typing must not trigger shortcuts.
    assert_eq!(
        handle_key_with_modifiers(
            &mut browser,
            &Key::Character("=".into()),
            ModifiersState::SUPER,
            &frame
        ),
        Change::Redraw
    );
    // Remove the '=' we just typed.
    handle_key(&mut browser, &Key::Named(NamedKey::Backspace), &frame);
    assert!(
        browser
            .bookorbit_title()
            .unwrap()
            .contains("https://books.example.invalid")
    );

    // Submit server URL -> Trust confirmation screen -> "Use for this session" (row 1).
    handle_key(&mut browser, &Key::Named(NamedKey::Enter), &frame);
    assert!(!browser.search_focused());
    assert_eq!(browser.command(Down, &frame), Change::Redraw);
    assert_eq!(browser.command(Select, &frame), Change::Redraw);
    assert!(config::load_origin(&settings).unwrap().is_none());
    assert_eq!(
        browser.bookorbit_config_mut().origin.as_deref(),
        Some("https://books.example.invalid")
    );

    // Fluid resize to 200% HiDPI keeps BookOrbit open and redraws cleanly!
    let mut retina = Frame::new(1280, 1720, 1280 * 1720).unwrap();
    assert!(browser.resize(&retina, 200));
    assert!(browser.bookorbit_title().is_some());
    browser.draw(&mut retina);
    assert!(retina.pixels().iter().any(|&p| p != 255));

    // Enter OPDS Sign in -> type user -> type masked password -> verify title never leaks password!
    assert_eq!(browser.command(Select, &retina), Change::Redraw); // OPDS · Sign in
    assert!(browser.search_focused());
    type_str(&mut browser, "alice", &retina);
    handle_key(&mut browser, &Key::Named(NamedKey::Enter), &retina);
    assert!(browser.search_focused());
    type_str(&mut browser, "topsecret99", &retina);
    let pass_title = browser.bookorbit_title().unwrap();
    assert!(pass_title.contains("hidden"));
    assert!(!pass_title.contains("topsecret99"));
    // Esc cancels password entry back to settings.
    handle_key(&mut browser, &Key::Named(NamedKey::Escape), &retina);
    assert!(!browser.search_focused());

    // Remember server from Settings persists bookorbit.origin.
    // Settings rows: 0 OPDS Sign in, 1 KOReader Sign in, 2 Change server, 3 Remember server, 4 Forget, 5 Back.
    for _ in 0..3 {
        assert_eq!(browser.command(Down, &retina), Change::Redraw);
    }
    assert_eq!(browser.command(Select, &retina), Change::Redraw);
    assert_eq!(
        config::load_origin(&settings).unwrap().as_deref(),
        Some("https://books.example.invalid")
    );

    // Dismiss note -> Back to Hub -> Esc closes BookOrbit cleanly.
    assert_eq!(browser.command(Select, &retina), Change::Redraw);
    assert_eq!(browser.command(Back, &retina), Change::Redraw);
    assert_eq!(browser.command(Back, &retina), Change::Closed);
    assert!(browser.bookorbit_title().is_none());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn opds_browse_search_download_to_library_and_download_and_open() {
    let root = temp_dir("opds");
    let books = root.join("books");
    let settings = root.join("settings");
    let state = root.join("state");
    let stats = root.join("stats");
    let progress = root.join("progress");
    fs::create_dir_all(&books).unwrap();
    // Pre-create a colliding filename to verify download never overwrites existing files.
    let existing = books.join("BookOrbit Tide Clock.epub");
    fs::write(&existing, b"do-not-overwrite").unwrap();

    let root_feed = r#"<feed xmlns="http://www.w3.org/2005/Atom">
        <title>Test BookOrbit</title>
        <link rel="search" type="application/atom+xml" href="/api/v1/opds/search?q={searchTerms}"/>
        <entry>
            <title>Fiction</title>
            <link rel="subsection" type="application/atom+xml" href="/api/v1/opds/fiction"/>
        </entry>
    </feed>"#;
    let fiction_feed = r#"<feed xmlns="http://www.w3.org/2005/Atom">
        <title>Fiction</title>
        <link rel="next" href="/api/v1/opds/fiction?page=2"/>
    </feed>"#;
    let search_feed = r#"<feed xmlns="http://www.w3.org/2005/Atom">
        <title>Search Results</title>
        <entry>
            <title>Tide Clock</title>
            <author><name>Sinopia</name></author>
            <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/api/v1/opds/books/tide.epub"/>
        </entry>
    </feed>"#;

    let ((), requests) = with_mock_server(
        move |method, path, headers, _| {
            assert_eq!(method, "GET");
            let auth = headers
                .iter()
                .find(|(k, _)| k == "authorization")
                .map(|(_, v)| v.as_str());
            assert_eq!(auth, Some("Basic b3BkczpzZWNyZXQ=")); // opds:secret
            assert!(headers.iter().all(|(k, _)| !k.starts_with("x-auth-")));
            match path {
                "/api/v1/opds" => http_reply(
                    "200 OK",
                    "Content-Type: application/atom+xml\r\n",
                    root_feed.as_bytes(),
                ),
                "/api/v1/opds/fiction" => http_reply(
                    "200 OK",
                    "Content-Type: application/atom+xml\r\n",
                    fiction_feed.as_bytes(),
                ),
                "/api/v1/opds/search?q=tide" => http_reply(
                    "200 OK",
                    "Content-Type: application/atom+xml\r\n",
                    search_feed.as_bytes(),
                ),
                "/api/v1/opds/books/tide.epub" => {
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
                move |path: &Path, frame: &Frame, scale: u16| {
                    Options {
                        typography: types_ref,
                        limits: EpubLimits::default(),
                    }
                    .open_scaled(
                        path,
                        frame,
                        scale,
                        Some(FileProgressStore::new(&progress_for_open)),
                        || None,
                        Statistics::new(Some(stats_for_open.clone())),
                    )
                },
            );
            browser.set_settings(Some(settings.clone()));
            browser
                .bookorbit_config_mut()
                .set_server(origin.to_owned(), false);
            browser.bookorbit_config_mut().opds = Some(("opds".into(), "secret".into()));
            while browser.advance() {}

            // Open BookOrbit via B -> Row 0 "Browse OPDS catalog".
            assert_eq!(
                browser.shortcut(Shortcut::BookOrbit, &frame),
                Change::Opened
            );
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            poll_browser_until_ready(&mut browser, &frame);
            assert!(
                browser
                    .bookorbit_title()
                    .unwrap()
                    .contains("Test BookOrbit")
            );

            // Row 0: Search catalog…, Row 1: ▸ Fiction -> open Fiction subsection.
            assert_eq!(browser.command(Down, &frame), Change::Redraw);
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            poll_browser_until_ready(&mut browser, &frame);
            assert!(browser.bookorbit_title().unwrap().contains("Fiction"));

            // Esc pops catalog history back to root without a network call.
            assert_eq!(browser.command(Back, &frame), Change::Redraw);
            assert!(
                browser
                    .bookorbit_title()
                    .unwrap()
                    .contains("Test BookOrbit")
            );

            // Row 0: Search catalog… -> type "tide" -> Enter.
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            assert!(browser.search_focused());
            type_str(&mut browser, "tide", &frame);
            handle_key(&mut browser, &Key::Named(NamedKey::Enter), &frame);
            poll_browser_until_ready(&mut browser, &frame);
            assert!(
                browser
                    .bookorbit_title()
                    .unwrap()
                    .contains("Search Results")
            );

            // Row 0: EPUB · Tide Clock — Sinopia -> choose "Download to library" (row 1).
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            assert_eq!(browser.command(Down, &frame), Change::Redraw);
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            poll_browser_until_ready(&mut browser, &frame);
            assert!(
                browser
                    .bookorbit_title()
                    .unwrap()
                    .contains("Downloaded to library")
            );
            let downloaded_1 = books.join("BookOrbit Tide Clock 2.epub");
            assert_eq!(fs::read(&existing).unwrap(), b"do-not-overwrite");
            assert_eq!(fs::read(&downloaded_1).unwrap(), EPUB);

            // Dismiss note back to search results -> select EPUB -> "Download and open" (row 0)!
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            poll_browser_until_ready(&mut browser, &frame);
            // BookOrbit closed and the downloaded EPUB opened directly!
            assert!(browser.bookorbit_title().is_none());
            assert_eq!(browser.content().page_number(), Some(1));
            let downloaded_2 = books.join("BookOrbit Tide Clock 3.epub");
            assert_eq!(fs::read(&downloaded_2).unwrap(), EPUB);
        },
    );

    assert_eq!(
        requests,
        vec![
            ("GET".into(), "/api/v1/opds".into()),
            ("GET".into(), "/api/v1/opds/fiction".into()),
            ("GET".into(), "/api/v1/opds/search?q=tide".into()),
            ("GET".into(), "/api/v1/opds/books/tide.epub".into()),
            ("GET".into(), "/api/v1/opds/books/tide.epub".into()),
        ]
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn koreader_sync_supports_keep_use_undo_estimate_push_and_live_reload() {
    let root = temp_dir("sync");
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

    // Derive a valid KOReader XPointer for chapter 0 byte 54 inside the fixture EPUB
    // (distinct from both chapter 0 byte 0 and chapter 1 byte 0 after one page turn).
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

    // Shared mutable server state for the mock BookOrbit KOReader sync server.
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

    let srv_state = Arc::clone(&server_state);
    let srv_puts = Arc::clone(&put_count);
    let expected_progress_path = format!("/api/v1/koreader/syncs/progress/{digest}");

    let ((), _) = with_mock_server(
        move |method, path, headers, body| {
            assert!(
                headers
                    .iter()
                    .any(|(k, v)| k == "x-auth-user" && v == "reader")
            );
            assert!(headers.iter().any(|(k, _)| k == "x-auth-key"));
            assert!(headers.iter().all(|(k, _)| k != "authorization"));
            if method == "GET" && path == "/api/v1/koreader/users/auth" {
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
            if method == "PUT" && path == "/api/v1/koreader/syncs/progress" {
                srv_puts.fetch_add(1, Ordering::Relaxed);
                let text = std::str::from_utf8(body).unwrap();
                let prog_start = text.find("\"progress\":\"").unwrap() + "\"progress\":\"".len();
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
            panic!("unexpected sync request: {method} {path}");
        },
        |origin| {
            let mut frame = Frame::new(480, 800, 384_000).unwrap();
            let types =
                Typography::load(&frame, 24, Default::default(), Some(settings.clone())).unwrap();

            // 1. Fresh download (no prior local .position file): Use remote + Undo!
            {
                let mut config = SessionConfig::load(Some(settings.clone()));
                config.set_server(origin.to_owned(), false);
                config.sync = Some(("reader".into(), "syncpass".into()));
                let mut panel = BookOrbitPanel::open_sync_for(
                    SyncCandidate {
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
                poll_panel_until_idle(&mut panel, &mut config);
                // Choices for unopened book with exact remote: Keep (0), Use remote (1) — NO upload!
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
                // Undo restores absence of save file for an unopened book!
                assert_eq!(panel.command(Down, &mut config), Effect::Redraw); // Undo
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

            // 2. Active book in Browser: open book, turn a page, open BookOrbit via B,
            //    verify Use remote reloads active ReadingView to chapter 2 WITHOUT adding a turn,
            //    and Undo reloads it back!
            let types_ref = &types;
            let progress_for_open = progress.clone();
            let stats_for_open = stats.clone();
            let mut browser = Browser::with_state(
                books.clone(),
                Some(state.clone()),
                Statistics::new(Some(stats.clone())),
                move |path: &Path, frame: &Frame, scale: u16| {
                    Options {
                        typography: types_ref,
                        limits: EpubLimits::default(),
                    }
                    .open_scaled(
                        path,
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
                .bookorbit_config_mut()
                .set_server(origin.to_owned(), false);
            browser.bookorbit_config_mut().sync = Some(("reader".into(), "syncpass".into()));
            while browser.advance() {}

            // Open the EPUB and turn one page so it has a real local save in chapter 1.
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            assert_eq!(browser.command(Right, &frame), Change::Turned);
            let saved_after_turn = FileProgressStore::new(&progress)
                .load(book_id)
                .unwrap()
                .unwrap();
            let page_before_sync = browser.content().chapter_title().unwrap().to_owned();

            // Press B while reading -> Row 1 is "Sync · The Tide Clock".
            assert_eq!(
                browser.shortcut(Shortcut::BookOrbit, &frame),
                Change::Opened
            );
            assert_eq!(browser.command(Down, &frame), Change::Redraw);
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            poll_browser_until_ready(&mut browser, &frame);

            // Keep (row 0) leaves both local and remote untouched.
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            assert_eq!(
                FileProgressStore::new(&progress).load(book_id).unwrap(),
                Some(saved_after_turn)
            );
            assert_eq!(put_count.load(Ordering::Relaxed), 0);
            // Dismiss note back to Hub.
            assert_eq!(browser.command(Select, &frame), Change::Redraw);

            // Review again -> choose Use remote (row 1) -> live ReadingView jumps to Chapter 2!
            assert_eq!(browser.command(Down, &frame), Change::Redraw);
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            poll_browser_until_ready(&mut browser, &frame);
            assert_eq!(browser.command(Down, &frame), Change::Redraw); // Use remote
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            poll_browser_until_ready(&mut browser, &frame);
            assert_eq!(
                FileProgressStore::new(&progress).load(book_id).unwrap(),
                Some(remote_pos)
            );
            assert_ne!(browser.content().chapter_title().unwrap(), page_before_sync);

            // Undo -> restores saved_after_turn AND reloads active ReadingView back to chapter 1!
            assert_eq!(browser.command(Down, &frame), Change::Redraw); // Undo
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            poll_browser_until_ready(&mut browser, &frame);
            assert_eq!(
                FileProgressStore::new(&progress).load(book_id).unwrap(),
                Some(saved_after_turn)
            );
            assert_eq!(browser.content().chapter_title().unwrap(), page_before_sync);
            // Dismiss note -> close BookOrbit -> close book -> check turns == 1 (no synthetic turns!).
            assert_eq!(browser.command(Select, &frame), Change::Redraw);
            assert_eq!(browser.command(Back, &frame), Change::Closed);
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
                config.set_server(origin.to_owned(), false);
                config.sync = Some(("reader".into(), "syncpass".into()));
                let mut panel = BookOrbitPanel::open_sync_for(
                    SyncCandidate {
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
                // Only 2 choices: Keep (0) and Jump near this % locally (1); no upload!
                assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
                assert_eq!(panel.command(Down, &mut config), Effect::None);
                assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
                poll_panel_until_idle(&mut panel, &mut config);
                assert_eq!(put_count.load(Ordering::Relaxed), 0);
                // Undo so saved_after_turn stays intact for push test below.
                assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
                assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
                poll_panel_until_idle(&mut panel, &mut config);
            }

            // 4. Set BookOrbit to local now -> requires explicit confirmation + recheck + read-back!
            *server_state.lock().unwrap() = Some(ServerRecord {
                progress: remote_pointer.clone(),
                percentage: 0.45,
                timestamp: 2_000_000,
            });
            {
                let mut config = SessionConfig::load(Some(settings.clone()));
                config.set_server(origin.to_owned(), false);
                config.sync = Some(("reader".into(), "syncpass".into()));
                let mut panel = BookOrbitPanel::open_sync_for(
                    SyncCandidate {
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
                // Choices: 0 Keep, 1 Use remote, 2 Set BookOrbit to local now.
                assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
                assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
                assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
                // Confirmation screen focuses Cancel (0) by default; Down selects confirm (1).
                assert!(panel.title(&config).contains("Confirm BookOrbit upload"));
                assert_eq!(put_count.load(Ordering::Relaxed), 0);
                assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
                assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
                poll_panel_until_idle(&mut panel, &mut config);
                assert_eq!(put_count.load(Ordering::Relaxed), 1);
                // Verified via read-back!
                assert!(
                    matches!(&panel.screen, super::Screen::Note { message, .. } if message.contains("verified"))
                );
            }

            browser.draw(&mut frame);
        },
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn opening_and_cancelling_bookorbit_while_reading_pauses_time_and_preserves_passage() {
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
        move |path: &Path, frame: &Frame, _scale: u16| {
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

    // Open BookOrbit via B -> emits Cause::Hidden to pause active reading time!
    assert_eq!(
        browser.shortcut(Shortcut::BookOrbit, &frame),
        Change::Opened
    );
    let causes: Vec<_> = events.borrow().iter().map(|e| e.cause).collect();
    assert_eq!(causes, vec![Cause::Open, Cause::Hidden]);

    // Window occlusion + un-occlusion while BookOrbit is open must NOT unhide reader prematurely!
    browser.lifecycle(Cause::Hidden);
    browser.lifecycle(Cause::Shown);
    let causes: Vec<_> = events.borrow().iter().map(|e| e.cause).collect();
    assert_eq!(causes, vec![Cause::Open, Cause::Hidden]);

    // Cancel BookOrbit via Esc -> emits Cause::Shown, preserves exact passage, zero turns!
    assert_eq!(browser.command(Back, &frame), Change::Closed);
    let causes: Vec<_> = events.borrow().iter().map(|e| e.cause).collect();
    assert_eq!(causes, vec![Cause::Open, Cause::Hidden, Cause::Shown]);
    browser.draw(&mut frame);
    assert_eq!(frame.pixels(), page_before);
    assert_eq!(browser.content().page_number(), anchor_before);

    // Also check Actions::book shows "Sync progress…" for EPUBs and jumps into BookOrbit.
    assert_eq!(browser.command(Back, &frame), Change::Redraw); // back to library
    assert_eq!(
        browser.touch(Gesture::Hold(240, 90), &frame),
        Change::Opened
    );
    // EPUB Actions::book: 0 Open, 1 Favourite, 2 Finished, 3 Sync progress…, 4 Back.
    for _ in 0..3 {
        assert_eq!(browser.command(Down, &frame), Change::Redraw);
    }
    assert_eq!(browser.command(Select, &frame), Change::Opened);
    assert!(browser.bookorbit_title().is_some());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn separate_opds_and_koreader_sign_in_sign_out_cancel_and_single_book_entry() {
    let root = temp_dir("auth-and-single");
    let settings = root.join("settings");
    let epub_path = root.join("solo.epub");
    fs::write(&epub_path, EPUB).unwrap();

    let ((), requests) = with_mock_server(
        |method, path, headers, _| {
            assert_eq!(method, "GET");
            match path {
                "/api/v1/opds" => {
                    assert!(
                        headers
                            .iter()
                            .any(|(k, v)| k == "authorization" && v == "Basic b3BkczpwMQ==")
                    );
                    assert!(headers.iter().all(|(k, _)| !k.starts_with("x-auth-")));
                    http_reply(
                        "200 OK",
                        "Content-Type: application/atom+xml\r\n",
                        br#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Books</title></feed>"#,
                    )
                }
                "/api/v1/koreader/users/auth" => {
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
            config.set_server(origin.to_owned(), false);
            let mut panel = BookOrbitPanel::open(HostContext::default(), &config);

            // Hub without library_dir has: 0 Server & accounts…, 1 Close.
            assert_eq!(panel.command(Select, &mut config), Effect::Redraw);

            // Settings row 0: OPDS · Sign in -> user "opds" -> pass "p1" -> Test and sign in.
            assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
            for ch in "opds".chars() {
                panel.text_key(&Key::Character(ch.to_string().into()), &mut config);
            }
            panel.text_key(&Key::Named(NamedKey::Enter), &mut config);
            for ch in "p1".chars() {
                panel.text_key(&Key::Character(ch.to_string().into()), &mut config);
            }
            panel.text_key(&Key::Named(NamedKey::Enter), &mut config);
            assert_eq!(panel.command(Select, &mut config), Effect::Redraw); // Test and sign in
            poll_panel_until_idle(&mut panel, &mut config);
            assert_eq!(config.opds, Some(("opds".into(), "p1".into())));
            assert!(config.sync.is_none());
            assert_eq!(panel.command(Select, &mut config), Effect::Redraw); // dismiss note

            // Settings row 1: KOReader · Sign in -> user "syncu" -> pass "p2" -> Test and sign in.
            assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
            assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
            for ch in "syncu".chars() {
                panel.text_key(&Key::Character(ch.to_string().into()), &mut config);
            }
            panel.text_key(&Key::Named(NamedKey::Enter), &mut config);
            for ch in "p2".chars() {
                panel.text_key(&Key::Character(ch.to_string().into()), &mut config);
            }
            panel.text_key(&Key::Named(NamedKey::Enter), &mut config);
            assert_eq!(panel.command(Select, &mut config), Effect::Redraw); // Test and sign in
            poll_panel_until_idle(&mut panel, &mut config);
            assert_eq!(config.sync, Some(("syncu".into(), "p2".into())));
            assert_eq!(config.opds, Some(("opds".into(), "p1".into())));
            assert_eq!(panel.command(Select, &mut config), Effect::Redraw); // dismiss note

            // Sign out OPDS (row 0) leaves KOReader signed in.
            assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
            assert!(config.opds.is_none() && config.sync.is_some());
            assert_eq!(panel.command(Select, &mut config), Effect::Redraw);

            // Sign out KOReader (row 1).
            assert_eq!(panel.command(Down, &mut config), Effect::Redraw);
            assert_eq!(panel.command(Select, &mut config), Effect::Redraw);
            assert!(config.sync.is_none());
        },
    );
    assert_eq!(
        requests,
        vec![
            ("GET".into(), "/api/v1/opds".into()),
            ("GET".into(), "/api/v1/koreader/users/auth".into()),
        ]
    );

    // Single-book Launcher opens BookOrbit on B, pauses reading time, and resumes cleanly on Esc.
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
        |_, _, _| Err("unused".into()),
    );
    assert_eq!(
        launcher.shortcut(Shortcut::BookOrbit, &frame),
        Change::Opened
    );
    assert!(launcher.bookorbit_title().is_some());
    assert_eq!(*events.borrow(), vec![Cause::Open, Cause::Hidden]);
    assert_eq!(launcher.command(Back, &frame), Change::Closed);
    assert!(launcher.bookorbit_title().is_none());
    assert_eq!(
        *events.borrow(),
        vec![Cause::Open, Cause::Hidden, Cause::Shown]
    );

    fs::remove_dir_all(root).unwrap();
}
