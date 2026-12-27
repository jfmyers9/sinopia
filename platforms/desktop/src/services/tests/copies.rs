//! A single Sinopia book ID can refer to several KOReader documents.
use super::*;
use crate::services::Screen;

fn variants(dir: &Path) -> (PathBuf, PathBuf) {
    fs::create_dir_all(dir).unwrap();
    let first = dir.join("A-repack.epub");
    let original = dir.join("Z-original.epub");
    // Change the ZIP timestamp in the mimetype entry and its directory
    // record. The package, manifest and chapter bytes remain identical.
    let mut repack = EPUB.to_vec();
    assert_eq!(&repack[..4], b"PK\x03\x04");
    let directory = repack.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    repack[10] ^= 1;
    repack[directory + 12] ^= 1;
    let id = |bytes: &[u8]| Publication::open(bytes).unwrap().book_id();
    assert_eq!(id(EPUB), id(&repack));
    assert_ne!(digest(EPUB), digest(&repack));
    fs::write(&first, &repack).unwrap();
    fs::write(&original, EPUB).unwrap();
    (first, original)
}

fn digest(bytes: &[u8]) -> String {
    Document::fingerprint(Cursor::new(bytes))
        .unwrap()
        .digest()
        .to_owned()
}

#[test]
fn picker_and_book_actions_use_the_selected_koreader_document() {
    let temp = tempfile::tempdir().unwrap();
    let books = temp.path().join("books");
    let (first, original) = variants(&books);
    let progress = temp.path().join("progress");
    let frame = Frame::new(480, 800, 384000).unwrap();
    let ((), requests) = with_mock_server(
        |method, path, _, _| {
            assert_eq!(method, "GET");
            match path {
                "/users/auth" => http_reply("200 OK", "", br#"{"authorized":"OK"}"#),
                _ => http_reply("200 OK", "", b"{}"),
            }
        },
        |origin| {
            let mut browser =
                Browser::with_state(books.clone(), None, Statistics::new(None), |_, _, _, _| {
                    panic!("Manual sync must not start a reading session")
                });
            browser.set_progress_dir(progress.clone());
            browser
                .services_config_mut()
                .set_sync(origin.to_owned(), Service::KoSync, false);
            browser.services_config_mut().sync_auth = Some(("reader".into(), "syncpass".into()));
            while browser.advance() {}
            for details in [false, true] {
                if details {
                    assert_eq!(
                        browser.touch(Gesture::Hold(240, 90), &frame),
                        Change::Opened
                    );
                    for _ in 0..3 {
                        browser.command(Down, &frame);
                    }
                    browser.command(Select, &frame);
                } else {
                    assert_eq!(browser.shortcut(Shortcut::Sync, &frame), Change::Opened);
                    browser.command(Select, &frame);
                }
                let panel = browser.services_panel_mut().unwrap();
                assert!(!panel.reviewed_sync() && !panel.pending_work());
                let Screen::SyncPickBook { books, .. } = &panel.screen else {
                    panic!("Expected a copy picker")
                };
                assert_eq!(books.len(), 2);
                assert_eq!(books[0].path, first);
                assert_eq!(books[1].path, original);
                let config = SessionConfig::default();
                let rows = panel.build_view(&config).actions;
                assert!(
                    rows[0].starts_with("1/2 · A-repack")
                        && rows[1].starts_with("2/2 · Z-original")
                );
                assert!(panel.title(&config).contains("Choose a copy"));
                #[cfg(target_os = "macos")]
                assert!(panel.accessible(&config).items[1].contains("Z-original"));
                if details {
                    browser.command(Down, &frame);
                }
                browser.command(Select, &frame);
                poll_browser_until_ready(&mut browser, &frame);
                assert!(matches!(
                    browser.services_panel_mut().unwrap().screen,
                    Screen::SyncReview { .. }
                ));
                assert_eq!(browser.shortcut(Shortcut::Sync, &frame), Change::Closed);
            }
            assert!(!progress.exists());
        },
    );
    let routes: Vec<_> = requests
        .into_iter()
        .filter_map(|(_, route)| route.strip_prefix("/syncs/progress/").map(str::to_owned))
        .collect();
    assert_eq!(routes, [digest(&fs::read(first).unwrap()), digest(EPUB)]);
}

#[test]
fn stale_and_missing_copy_do_not_contact_the_server_or_open_a_sibling() {
    let tmp = tempfile::tempdir().unwrap();
    let books = tmp.path().join("books");
    let (_, original) = variants(&books);
    let frame = Frame::new(480, 800, 384000).unwrap();
    let ((), requests) = with_mock_server(
        |_, _, _, _| panic!("Invalid copy should fail locally"),
        |origin| {
            let mut browser =
                Browser::with_state(books, None, Statistics::new(None), |_, _, _, _| panic!());
            browser.set_progress_dir(tmp.path().join("progress"));
            browser
                .services_config_mut()
                .set_sync(origin.to_owned(), Service::KoSync, false);
            browser.services_config_mut().sync_auth = Some(("reader".into(), "syncpass".into()));
            while browser.advance() {}
            for missing in [true, false] {
                fs::write(&original, EPUB).unwrap();
                browser.shortcut(Shortcut::Sync, &frame);
                browser.command(Select, &frame);
                browser.command(Down, &frame);
                if missing {
                    fs::remove_file(&original).unwrap();
                } else {
                    fs::write(
                        &original,
                        include_bytes!("../../../tests/fixtures/navigation.epub"),
                    )
                    .unwrap();
                }
                browser.command(Select, &frame);
                poll_browser_until_ready(&mut browser, &frame);
                let Screen::Note { message, .. } = &browser.services_panel_mut().unwrap().screen
                else {
                    panic!("Expected failure notice")
                };
                assert!(
                    message.contains(if missing { "missing" } else { "changed" }),
                    "{message}"
                );
                browser.shortcut(Shortcut::Sync, &frame);
            }
        },
    );
    assert!(requests.is_empty());
}

#[test]
fn automatic_sync_requires_a_choice_before_opening_a_grouped_epub() {
    let temp = tempfile::tempdir().unwrap();
    let (_, original) = variants(temp.path());
    let frame = Frame::new(640, 800, 512000).unwrap();
    let selected = RefCell::new(Vec::new());
    let mut app = Browser::with_state(
        temp.path().to_owned(),
        None,
        Statistics::new(None),
        |path, _, _, id| {
            selected.borrow_mut().push((path.to_owned(), id));
            Err("simulated open failure".into())
        },
    );
    let config = app.services_config_mut();
    config.set_sync("https://example.org".into(), Service::BookOrbit, false);
    config.sync_auth = Some(("reader".into(), "fixture".into()));
    config.set_automatic_sync(true).unwrap();
    app.layout_shelf(&frame, 100);
    while app.advance() {}
    for key in [Select, Back, Select, Down] {
        app.command(key, &frame);
        assert!(selected.borrow().is_empty());
    }
    app.command(Select, &frame);
    assert_eq!(
        *selected.borrow(),
        [(original, Some(Publication::open(EPUB).unwrap().book_id()))]
    );
}
