//! Restart and explicit retry do not open a reading view. No reader session,
//! statistics, restore, or user library is involved.
use super::*;
use crate::handoff::{Handoff, Pending};
use crate::services::sync::automatic::{Edit, Edition, Ledger};
use sinopia_core::BookId;
const AT: ReadingPosition = ReadingPosition {
    chapter: Some(0),
    byte_offset: 54,
};
const OTHER: ReadingPosition = ReadingPosition {
    chapter: Some(1),
    byte_offset: 439,
};

struct Fixture {
    _dir: tempfile::TempDir,
    path: PathBuf,
    dirs: ProgressDirs,
    config: SessionConfig,
    ledger: Ledger,
    token: Pending,
    handoff: Handoff,
}

impl Fixture {
    fn new(origin: &str, service: Service) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("Tide.epub");
        fs::write(&path, EPUB).unwrap();
        let book = Publication::open(EPUB).unwrap().book_id();
        let dirs = ProgressDirs {
            current: root.path().join("progress"),
            previous: None,
        };
        let mut config = SessionConfig::default();
        config.set_sync(origin.to_owned(), service, false);
        config.sync_auth = Some(("reader".into(), "fixture".into()));
        config.set_automatic_sync(true).unwrap();
        dirs.open_store().save(book, AT).unwrap();
        let ledger = Ledger::for_account(
            &dirs.current,
            &crate::services::sync::automatic::Account {
                origin: origin.into(),
                service,
                user: "reader".into(),
                password: "fixture".into(),
                device: config.device_id(),
            },
        )
        .unwrap();
        ledger
            .remember(Edit {
                book,
                at: AT,
                edition: Edition::read(&path).unwrap(),
            })
            .unwrap();
        let mut handoff = Handoff::default();
        handoff.resume(&config, Some(&dirs));
        let token = handoff.pending_edit(book).unwrap();
        Self {
            _dir: root,
            path,
            dirs,
            config,
            ledger,
            token,
            handoff,
        }
    }

    fn run(&mut self) {
        self.handoff
            .retry_pending(
                &self.config,
                Some(&self.dirs),
                vec![self.token.clone()],
                vec![(self.token.book, self.path.clone())],
            )
            .unwrap();
    }

    fn settle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.handoff.pending() {
            assert!(Instant::now() < deadline);
            self.handoff.poll(&self.config, None);
            thread::sleep(Duration::from_millis(2));
        }
        assert!(!self.handoff.retrying_pending());
    }
}

fn check_retry(service: Service, check: impl FnOnce(Fixture, BookId)) {
    let prefix = if service == Service::BookOrbit {
        "/api/v1/koreader"
    } else {
        ""
    };
    let digest = Document::fingerprint(Cursor::new(EPUB))
        .unwrap()
        .digest()
        .to_string();
    let mut sent = Vec::new();
    let (_, seen) = with_mock_server(
        move |method, route, _, body| {
            if route == format!("{prefix}/users/auth") {
                return http_reply("200 OK", "", br#"{"authorized":"OK"}"#);
            }
            if method == "GET" {
                assert_eq!(route, format!("{prefix}/syncs/progress/{digest}"));
                return http_reply("200 OK", "", if sent.is_empty() { b"{}" } else { &sent });
            }
            assert_eq!(route, format!("{prefix}/syncs/progress"));
            assert!(sent.is_empty(), "duplicate send");
            assert_eq!(
                std::str::from_utf8(body).unwrap().contains("\"timestamp\""),
                service == Service::BookOrbit
            );
            sent = body.to_vec();
            http_reply(
                "200 OK",
                "",
                format!(r#"{{"document":"{digest}","timestamp":101}}"#).as_bytes(),
            )
        },
        |origin| {
            let mut f = Fixture::new(origin, service);
            let outside = BookId::for_text("Outside library");
            f.ledger
                .remember(Edit {
                    book: outside,
                    at: OTHER,
                    edition: Edition::read(&f.path).unwrap(),
                })
                .unwrap();
            f.handoff.resume(&f.config, Some(&f.dirs));
            check(f, outside);
        },
    );
    assert_eq!(seen.iter().filter(|(m, _)| m == "PUT").count(), 1);
}

#[test]
fn both_protocols_retry_only_matching_pending_edits_and_preserve_missing_books() {
    for service in [Service::KoSync, Service::BookOrbit] {
        check_retry(service, |mut f, outside| {
            let missing = f.handoff.pending_edit(outside).unwrap();
            let id = f.token.book;
            let sibling = f.path.with_file_name("A-repacked.epub");
            fs::write(&sibling, b"wrong file").unwrap();
            f.handoff
                .retry_pending(
                    &f.config,
                    Some(&f.dirs),
                    vec![missing, f.token.clone()],
                    vec![(id, sibling), (id, f.path.clone())],
                )
                .unwrap();
            assert!(f.handoff.retrying_pending());
            assert!(
                f.handoff
                    .forget_pending(&f.config, Some(&f.dirs), &f.token)
                    .is_err()
            );
            f.settle();
            assert_eq!(
                f.handoff.retry_status().as_deref(),
                Some("1 synced · 1 pending")
            );
            assert_eq!(
                f.handoff.retry_reason(outside),
                Some("Locate original EPUB")
            );
            assert_eq!(f.handoff.pending_books(), &[outside]);
            assert_eq!(f.dirs.open_store().load(id).unwrap(), Some(AT));
            assert!(
                f.handoff
                    .retry_pending(&f.config, Some(&f.dirs), vec![f.token], vec![])
                    .is_err()
            );
        });
    }
}

#[test]
fn bookorbit_pending_menu_retries_without_opening_and_confirms_forget() {
    check_retry(Service::BookOrbit, |f, outside| {
        let frame = Frame::new(640, 800, 512000).unwrap();
        let mut app = Browser::with_state(
            f.path.parent().unwrap().to_owned(),
            None,
            Statistics::new(None),
            |_, _, _, _| panic!("retry must not open a book"),
        );
        f.dirs.open_store().save(outside, OTHER).unwrap();
        app.inherit_services(None, f.config, f.handoff, Some(f.dirs.clone()));
        app.layout_shelf(&frame, 100);
        while app.advance() {}
        settle(&mut app, &frame);
        app.shortcut(Shortcut::Sync, &frame);
        #[cfg(target_os = "macos")]
        assert!(
            app.accessible_page(&frame)
                .items
                .iter()
                .any(|i| i.contains("Pending sync (2)"))
        );
        app.command(Down, &frame);
        app.command(Select, &frame);
        assert!(!app.handoff().unwrap().pending());
        app.command(Select, &frame);
        assert!(app.handoff().unwrap().retrying_pending());
        settle(&mut app, &frame);
        assert_eq!(
            app.handoff().unwrap().retry_status().as_deref(),
            Some("1 synced · 1 pending")
        );
        assert_eq!(app.handoff().unwrap().pending_books(), &[outside]);
        app.command(Select, &frame);
        #[cfg(target_os = "macos")]
        {
            app.shortcut(Shortcut::PendingFile(f.path.clone()), &frame);
            settle(&mut app, &frame);
            assert_eq!(app.handoff().unwrap().pending_books(), &[outside]);
            app.command(Select, &frame);
        }
        for key in [Down, Select, Select] {
            app.command(key, &frame);
        }
        assert_eq!(app.handoff().unwrap().pending_books(), &[outside]);
        for key in [Down, Select, Down, Select] {
            app.command(key, &frame);
        }
        assert!(f.ledger.read().unwrap().is_empty());
        assert!(app.current_book().is_none());
        assert_eq!(f.dirs.open_store().load(outside).unwrap(), Some(OTHER));
        assert_eq!(f.dirs.open_store().load(f.token.book).unwrap(), Some(AT));
    });
}

#[test]
fn a_newer_server_passage_never_restores_or_publishes_on_shelf_retry() {
    let digest = Document::fingerprint(Cursor::new(EPUB))
        .unwrap()
        .digest()
        .to_string();
    let mut gets = 0;
    let (_, seen) = with_mock_server(
        move |method, route, _, _| {
            assert_eq!(method, "GET");
            if route.ends_with("/auth") {
                return http_reply("200 OK", "", br#"{"authorized":"OK"}"#);
            }
            gets += 1;
            if gets == 1 {
                return http_reply("200 OK", "", b"{}");
            }
            let body = format!(
                r#"{{"document":"{digest}","percentage":0.02,"progress":"/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].25","timestamp":105}}"#
            );
            http_reply("200 OK", "", body.as_bytes())
        },
        |origin| {
            let mut f = Fixture::new(origin, Service::BookOrbit);
            f.run();
            f.settle();
            assert_eq!(
                f.handoff.retry_reason(f.token.book),
                Some("Review progress")
            );
            assert_eq!(f.handoff.pending_books(), &[f.token.book]);
            assert_eq!(f.dirs.open_store().load(f.token.book).unwrap(), Some(AT));
        },
    );
    assert_eq!(
        seen.iter()
            .filter(|(_, path)| path.contains("/progress/"))
            .count(),
        2
    );
}

#[test]
fn cancelling_a_blocked_comparison_or_switching_account_stops_the_batch() {
    for switch in [false, true] {
        let (started, start) = mpsc::channel();
        let (finish, wait) = mpsc::channel();
        let (_, seen) = with_mock_server(
            move |method, route, _, _| {
                assert_eq!(method, "GET");
                if route.ends_with("/auth") {
                    return http_reply("200 OK", "", br#"{"authorized":"OK"}"#);
                }
                started.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                http_reply("200 OK", "", b"{}")
            },
            |origin| {
                let mut f = Fixture::new(origin, Service::BookOrbit);
                f.run();
                start.recv_timeout(Duration::from_secs(5)).unwrap();
                if switch {
                    f.config.sync_auth = Some(("different".into(), "user".into()));
                    f.handoff.resume(&f.config, Some(&f.dirs));
                    assert!(f.handoff.pending_books().is_empty());
                } else {
                    f.handoff.cancel_retry();
                }
                finish.send(()).unwrap();
                f.settle();
                assert_eq!(f.ledger.read().unwrap().len(), 1);
                assert_eq!(f.dirs.open_store().load(f.token.book).unwrap(), Some(AT));
            },
        );
        assert!(seen.iter().all(|(m, _)| m == "GET"));
    }
}

#[test]
fn stale_save_copy_or_edit_requires_review_before_network_access() {
    let mut f = Fixture::new("https://example.invalid", Service::BookOrbit);
    let id = f.token.book;
    f.dirs.open_store().save(id, OTHER).unwrap();
    f.run();
    f.settle();
    assert_eq!(f.handoff.retry_reason(id), Some("Review progress"));
    f.dirs.open_store().save(id, AT).unwrap();
    fs::write(&f.path, b"wrong copy").unwrap();
    f.run();
    f.settle();
    assert_eq!(f.handoff.retry_reason(id), Some("Locate original EPUB"));
    f.ledger
        .remember(Edit {
            book: id,
            at: OTHER,
            edition: Edition::read(&f.path).unwrap(),
        })
        .unwrap();
    assert!(
        f.handoff
            .forget_pending(&f.config, Some(&f.dirs), &f.token)
            .is_err()
    );
    assert!(
        f.handoff
            .retry_pending(&f.config, Some(&f.dirs), vec![f.token], vec![])
            .is_err()
    );
    assert_eq!(f.ledger.read().unwrap()[0].at, OTHER);
}

#[test]
fn failed_login_stops_the_batch_and_keeps_every_save_pending() {
    let (_, seen) = with_mock_server(
        |_, _, _, _| http_reply("401 Unauthorized", "", b"{}"),
        |origin| {
            let mut f = Fixture::new(origin, Service::BookOrbit);
            let other = BookId::for_text("Second book");
            f.ledger
                .remember(Edit {
                    book: other,
                    at: OTHER,
                    edition: Edition::read(&f.path).unwrap(),
                })
                .unwrap();
            f.handoff.resume(&f.config, Some(&f.dirs));
            let second = f.handoff.pending_edit(other).unwrap();
            f.handoff
                .retry_pending(
                    &f.config,
                    Some(&f.dirs),
                    vec![f.token.clone(), second],
                    vec![(f.token.book, f.path.clone())],
                )
                .unwrap();
            f.settle();
            assert_eq!(f.handoff.retry_reason(other), Some("Sign in again"));
            assert_eq!(f.ledger.read().unwrap().len(), 2);
        },
    );
    assert_eq!(seen, [("GET".into(), "/api/v1/koreader/users/auth".into())]);
}
