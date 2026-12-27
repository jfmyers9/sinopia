//! Exercise the actual Browser, worker, HTTP transport and filesystem together.
use super::*;
use crate::handoff::Status;
use std::sync::atomic::AtomicBool;

fn settle(view: &mut dyn WindowView, frame: &Frame) {
    let until = Instant::now() + Duration::from_secs(10);
    while view.pending_work() {
        assert!(Instant::now() < until, "progress worker timed out");
        view.advance_with_frame(frame);
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn automatic_switching_is_opt_in_guarded_and_recovers_offline_turns() {
    for (service, quit) in [
        (Service::KoSync, false),
        (Service::BookOrbit, false),
        (Service::KoSync, true),
    ] {
        let prefix = if service == Service::BookOrbit {
            "/api/v1/koreader"
        } else {
            ""
        };
        let root = tempfile::tempdir().unwrap();
        let books = root.path().join("books");
        let progress = root.path().join("progress");
        fs::create_dir(&books).unwrap();
        let path = books.join("Tide.epub");
        fs::write(&path, EPUB).unwrap();
        let id = Publication::open(EPUB).unwrap().book_id();
        let digest = Document::fingerprint(Cursor::new(EPUB))
            .unwrap()
            .digest()
            .to_string();
        let remote = ReadingPosition {
            chapter: Some(0),
            byte_offset: 54,
        };
        let pointer = xpointer::encode_at(
            &FileReader::from(fs::File::open(&path).unwrap()),
            remote,
            EpubLimits::default(),
            || false,
        )
        .unwrap()
        .unwrap();
        let state = Arc::new(Mutex::new((pointer.clone(), 100)));
        let server = Arc::clone(&state);
        let offline = Arc::new(AtomicBool::new(false));
        let refuse = Arc::clone(&offline);
        let ((), requests) = with_mock_server(
            move |method, route, _, body| {
                if refuse.load(Ordering::SeqCst) {
                    return http_reply("503 Unavailable", "", b"{}");
                }
                if route == format!("{prefix}/users/auth") {
                    return http_reply("200 OK", "", br#"{"authorized":"OK"}"#);
                }
                let mut stored = server.lock().unwrap();
                let data = if method == "GET" {
                    assert_eq!(route, format!("{prefix}/syncs/progress/{digest}"));
                    format!(
                        r#"{{"document":"{digest}","progress":"{}","percentage":0.45,"device":"KOReader","device_id":"reader","timestamp":{}}}"#,
                        stored.0, stored.1
                    )
                } else {
                    assert_eq!(
                        (method, route),
                        ("PUT", format!("{prefix}/syncs/progress").as_str())
                    );
                    stored.0 = std::str::from_utf8(body)
                        .unwrap()
                        .split_once("\"progress\":\"")
                        .unwrap()
                        .1
                        .split('"')
                        .next()
                        .unwrap()
                        .to_owned();
                    stored.1 += 1;
                    format!(r#"{{"document":"{digest}","timestamp":{}}}"#, stored.1)
                };
                http_reply("200 OK", "", data.as_bytes())
            },
            |origin| {
                let frame = Frame::new(480, 800, 384_000).unwrap();
                let types = Typography::load(&frame, 24, Default::default(), None).unwrap();
                let open = Options {
                    typography: &types,
                    limits: EpubLimits::default(),
                };
                let store = FileProgressStore::new(&progress);
                let mut app = Browser::with_state(
                    books,
                    None,
                    Statistics::new(None),
                    |path: &Path, panel: &Frame, scale, expected| {
                        open.open_edition(
                            (path, expected),
                            panel,
                            scale,
                            Some(FileProgressStore::new(&progress)),
                            || None,
                            Statistics::new(None),
                        )
                    },
                );
                app.set_progress_dir(progress.clone());
                app.services_config_mut()
                    .set_sync(origin.to_owned(), service, false);
                app.services_config_mut().sync_auth = Some(("reader".into(), "fixture".into()));
                while app.advance() {}
                app.command(Select, &frame);
                assert_eq!(app.sync_status(), None);
                // A local percentage scan may run even with sync off.
                assert!(!app.handoff().unwrap().pending());
                app.command(Back, &frame);
                app.services_config_mut().set_automatic_sync(true).unwrap();
                app.command(Select, &frame);
                assert_eq!(app.sync_status(), Some(Status::Checking));
                settle(&mut app, &frame);
                assert_eq!(app.sync_status(), Some(Status::Restored));
                assert_eq!(store.load(id).unwrap(), Some(remote));
                assert_eq!(app.command(Right, &frame), Change::Turned);
                let local = store.load(id).unwrap().unwrap();
                assert_ne!(remote, local);
                assert_eq!(app.sync_status(), Some(Status::Pending));
                offline.store(true, Ordering::SeqCst);
                app.command(Back, &frame);
                settle(&mut app, &frame);
                assert_eq!(app.sync_status(), Some(Status::Offline));
                assert_eq!(state.lock().unwrap().0, pointer);
                assert_eq!(store.load(id).unwrap(), Some(local));

                // Replace the coordinator, as on a fresh launch. The shelf
                // recovers the pending book before it starts any request.
                let config = std::mem::take(app.services_config_mut());
                app.inherit_services(
                    None,
                    config,
                    Default::default(),
                    Some(ProgressDirs {
                        current: progress.clone(),
                        previous: None,
                    }),
                );
                assert_eq!(app.sync_status(), Some(Status::NeedsReview));
                // Reopen from the pending shelf. Browsing the list is local.
                assert_eq!(app.handoff().unwrap().pending_books(), &[id]);
                app.layout_shelf(&frame, 100);
                app.shortcut(Shortcut::Devices, &frame);
                for _ in 0..3 {
                    app.command(Down, &frame);
                }
                app.command(Select, &frame);
                assert!(!app.handoff().unwrap().pending());
                app.command(Select, &frame);
                assert!(!app.handoff().unwrap().pending());
                app.command(Down, &frame);
                app.command(Down, &frame);
                app.command(Select, &frame);
                assert_eq!(app.sync_status(), Some(Status::Checking));
                settle(&mut app, &frame);
                assert_eq!(app.sync_status(), Some(Status::Offline));
                if quit {
                    // A further offline turn must supersede the interrupted
                    // edit even when the opening request itself failed.
                    assert_eq!(app.command(Right, &frame), Change::Turned);
                    assert_ne!(store.load(id).unwrap(), Some(local));
                }
                app.command(Back, &frame);
                offline.store(false, Ordering::SeqCst);
                app.command(Select, &frame);
                settle(&mut app, &frame);
                assert_eq!(app.sync_status(), Some(Status::Pending));
                if quit {
                    app.lifecycle(Cause::Close);
                    let handoff = app.handoff().unwrap();
                    assert!(handoff.sending());
                    assert!(!handoff.drain(Duration::from_secs(5)));
                    assert_eq!(app.sync_status(), Some(Status::Sent));
                    assert_ne!(state.lock().unwrap().0, pointer);
                    return;
                }
                app.command(Back, &frame);
                assert_eq!(app.sync_status(), Some(Status::Sending));
                settle(&mut app, &frame);
                assert_eq!(app.sync_status(), Some(Status::Sent));
                assert_ne!(state.lock().unwrap().0, pointer);

                app.command(Select, &frame);
                settle(&mut app, &frame);
                assert_eq!(app.sync_status(), Some(Status::Ready));
                assert_eq!(app.command(Right, &frame), Change::Turned);
                let final_save = store.load(id).unwrap();
                *state.lock().unwrap() = (pointer.clone(), 200);
                app.command(Back, &frame);
                settle(&mut app, &frame);
                assert_eq!(app.sync_status(), Some(Status::Review));
                app.command(Select, &frame);
                settle(&mut app, &frame);
                assert_eq!(app.sync_status(), Some(Status::Review));
                assert_eq!(store.load(id).unwrap(), final_save);
                assert_eq!(state.lock().unwrap().0, pointer);
                assert_eq!(app.shortcut(Shortcut::Sync, &frame), Change::Opened);
                assert!(!app.pending_work());
                app.lifecycle(Cause::Close);
            },
        );
        assert_eq!(
            requests
                .iter()
                .filter(|(method, _)| method == "PUT")
                .count(),
            1
        );
    }
}

#[test]
fn late_checks_only_send_a_saved_turn_when_the_opening_agrees() {
    use crate::launcher::Launcher;
    #[derive(Clone, Copy, PartialEq)]
    enum Scenario {
        Switch,
        LateRestore,
        Turn,
        RapidClose,
        Retry,
    }
    use Scenario::*;
    for scenario in [Switch, LateRestore, Turn, RapidClose, Retry] {
        let agreed = matches!(scenario, Turn | RapidClose | Retry);
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("progress");
        let settings = root.path().join("settings");
        let epub = root.path().join("story.epub");
        let text = root.path().join("other.txt");
        fs::write(&epub, EPUB).unwrap();
        fs::write(&text, "A different book.").unwrap();
        let digest = Document::fingerprint(Cursor::new(EPUB))
            .unwrap()
            .digest()
            .to_owned();
        let initial = ReadingPosition {
            chapter: Some(0),
            byte_offset: 54,
        };
        if agreed {
            FileProgressStore::new(&dir)
                .save(Publication::open(EPUB).unwrap().book_id(), initial)
                .unwrap();
        }
        let pointer = xpointer::encode_at(
            &FileReader::from(fs::File::open(&epub).unwrap()),
            initial,
            EpubLimits::default(),
            || false,
        )
        .unwrap()
        .unwrap();
        let (entered, waiting) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        let mut block = true;
        let mut published = None;
        let ((), log) = with_mock_server(
            move |method, path, _, body| {
                if method == "PUT" {
                    assert!(agreed);
                    published = Some(body.to_owned());
                    if scenario == Retry {
                        // The update was applied, but its acknowledgement was lost.
                        return http_reply("503 Unavailable", "", b"{}");
                    }
                    let ack = format!(r#"{{"document":"{digest}","timestamp":101}}"#);
                    return http_reply("200 OK", "", ack.as_bytes());
                }
                assert_eq!(method, "GET");
                if path == "/users/auth" {
                    return http_reply("200 OK", "", br#"{"authorized":"OK"}"#);
                }
                if block {
                    block = false;
                    entered.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(5)).unwrap();
                    if scenario == Retry {
                        return http_reply("503 Unavailable", "", b"{}");
                    }
                }
                if let Some(data) = &published {
                    return http_reply("200 OK", "", data);
                }
                let data = format!(
                    r#"{{"document":"{digest}","progress":"{pointer}","percentage":0.45,"device":"KOReader","device_id":"reader","timestamp":100}}"#
                );
                http_reply("200 OK", "", data.as_bytes())
            },
            |origin| {
                config::save_sync_config(&settings, origin, Service::KoSync).unwrap();
                let mut account = SessionConfig::load(Some(settings.clone()));
                account
                    .set_sync_auth("reader".into(), "fixture".into())
                    .unwrap();
                account.remember_login().unwrap();
                account.set_automatic_sync(true).unwrap();
                drop(account);
                let frame = Frame::new(480, 800, 384_000).unwrap();
                let types = Typography::load(&frame, 24, Default::default(), None).unwrap();
                let options = Options {
                    typography: &types,
                    limits: EpubLimits::default(),
                };
                let open = |path: &Path, panel: &Frame, scale, expected| {
                    options.open_edition(
                        (path, expected),
                        panel,
                        scale,
                        Some(FileProgressStore::new(&dir)),
                        || None,
                        Statistics::new(None),
                    )
                };
                let (id, view) = open(&epub, &frame, 100, None).unwrap();
                let mut app = Launcher::single_book(
                    view,
                    Some(epub.clone()),
                    Some(id),
                    Some(settings.clone()),
                    open,
                );
                app.set_progress_dir(dir.clone());
                app.lifecycle(Cause::Open);
                assert_eq!(app.sync_status(), Some(Status::Checking));
                waiting.recv_timeout(Duration::from_secs(5)).unwrap();
                if scenario == Switch {
                    assert_eq!(app.open_path(text.clone(), &frame), Change::Redraw);
                } else {
                    assert_eq!(app.command(Right, &frame), Change::Turned);
                }
                let store = FileProgressStore::new(&dir);
                let expected = store.load(id).unwrap();
                assert_eq!(expected.is_none(), scenario == Switch);
                assert_ne!(expected, Some(initial));
                if scenario == RapidClose {
                    app.lifecycle(Cause::Close);
                    assert!(app.handoff().unwrap().sending());
                }
                resume.send(()).unwrap();
                if scenario != RapidClose {
                    settle(&mut app, &frame);
                    assert_eq!(app.sync_status() == Some(Status::Pending), agreed);
                    assert_ne!(app.sync_status(), Some(Status::Restored));
                    app.lifecycle(Cause::Close);
                }
                let handoff = app.handoff().unwrap();
                assert_eq!(handoff.sending(), agreed);
                if agreed {
                    assert!(!handoff.drain(Duration::from_secs(5)));
                    assert_eq!(app.sync_status(), Some(Status::Sent));
                }
                assert_eq!(store.load(id).unwrap(), expected);
            },
        );
        assert_eq!(
            log.iter().filter(|(method, _)| method == "PUT").count(),
            usize::from(agreed)
        );
    }
}

#[test]
fn a_slow_upload_does_not_hide_or_drop_the_next_book_on_quit() {
    const SECOND: &[u8] = include_bytes!("../../../../../examples/northern-reach.epub");
    let root = tempfile::tempdir().unwrap();
    let books = root.path().join("books");
    let progress = root.path().join("progress");
    fs::create_dir(&books).unwrap();
    let paths = [books.join("A.epub"), books.join("B.epub")];
    let data = [EPUB, SECOND];
    for (path, bytes) in paths.iter().zip(data) {
        fs::write(path, bytes).unwrap();
    }
    let ids = data.map(|bytes| Publication::open(bytes).unwrap().book_id());
    let docs = data.map(|bytes| {
        Document::fingerprint(Cursor::new(bytes))
            .unwrap()
            .digest()
            .to_string()
    });
    assert_ne!(ids[0], ids[1]);
    assert_ne!(docs[0], docs[1]);
    let (started, started_rx) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    let mut sent = [Vec::new(), Vec::new()];
    let (_, requests) = with_mock_server(
        move |method, route, _, body| {
            if route == "/users/auth" {
                return http_reply("200 OK", "", br#"{"authorized":"OK"}"#);
            }
            if method == "GET" {
                let i = docs.iter().position(|d| route.ends_with(d)).unwrap();
                return http_reply(
                    "200 OK",
                    "",
                    if sent[i].is_empty() { b"{}" } else { &sent[i] },
                );
            }
            assert_eq!((method, route), ("PUT", "/syncs/progress"));
            let json = std::str::from_utf8(body).unwrap();
            let i = docs.iter().position(|d| json.contains(d)).unwrap();
            assert!(sent[i].is_empty(), "duplicate upload");
            if i == 0 {
                started.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            } else {
                assert!(!sent[0].is_empty());
            }
            sent[i] = body.to_vec();
            let ack = format!(r#"{{"document":"{}","timestamp":101}}"#, docs[i]);
            http_reply("200 OK", "", ack.as_bytes())
        },
        |origin| {
            let frame = Frame::new(480, 800, 384_000).unwrap();
            let types = Typography::load(&frame, 24, Default::default(), None).unwrap();
            let open = Options {
                typography: &types,
                limits: EpubLimits::default(),
            };
            let store = FileProgressStore::new(&progress);
            let mut app = Browser::with_state(
                books,
                None,
                Statistics::new(None),
                |path: &Path, panel: &Frame, scale, expected| {
                    open.open_edition(
                        (path, expected),
                        panel,
                        scale,
                        Some(FileProgressStore::new(&progress)),
                        || None,
                        Statistics::new(None),
                    )
                },
            );
            app.set_progress_dir(progress.clone());
            let config = app.services_config_mut();
            config.set_sync(origin.to_owned(), Service::KoSync, false);
            config.sync_auth = Some(("reader".into(), "fixture".into()));
            config.set_automatic_sync(true).unwrap();
            while app.advance() {}
            app.open_path(paths[0].clone(), &frame);
            settle(&mut app, &frame);
            assert_eq!(app.sync_status(), Some(Status::Ready));
            assert_eq!(app.command(Right, &frame), Change::Turned);
            app.open_path(paths[1].clone(), &frame);
            started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(app.command(Right, &frame), Change::Turned);
            let saved = store.load(ids[1]).unwrap().unwrap();
            app.lifecycle(Cause::Close);
            assert_eq!(app.sync_status(), Some(Status::Queued));
            let handoff = app.handoff().unwrap();
            assert!(handoff.pending_books().contains(&ids[1]));
            release.send(()).unwrap();
            let until = Instant::now() + Duration::from_secs(10);
            while handoff.drain(Duration::from_millis(100)) {
                assert!(Instant::now() < until);
            }
            assert!(handoff.pending_books().is_empty());
            assert_eq!(app.sync_status(), Some(Status::Sent));
            assert_eq!(store.load(ids[1]).unwrap(), Some(saved));
        },
    );
    assert_eq!(requests.iter().filter(|(m, _)| m == "PUT").count(), 2);
}

mod retries;
