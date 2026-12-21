use super::*;
use sinopia_core::Publication;
use std::{fs, io::Cursor, time::Duration};
use transport::tests::{fixture, reply};

const EPUB: &[u8] = include_bytes!("../../../tests/fixtures/the-tide-clock.epub");
const DIGEST: &str = "cb7cb42d05988b4a87504f2163a6af36";
const FIRST: ReadingPosition = ReadingPosition {
    chapter: Some(0),
    byte_offset: 54,
};
const NEXT: ReadingPosition = ReadingPosition {
    chapter: Some(1),
    byte_offset: 439,
};
const POINTER: &str = "/body/DocFragment[2]/body/p[1]/em/text().0";
const OTHER: &str = "/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].25";

fn account(origin: &str) -> Account<'_> {
    Account {
        origin,
        user: "test-reader",
        password: "test-secret",
        device: "test-reader-id",
    }
}

struct Book {
    root: tempfile::TempDir,
    path: PathBuf,
    save: PathBuf,
    id: BookId,
}

impl Book {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("clock.epub");
        fs::write(&path, EPUB).unwrap();
        let id = Publication::open(EPUB).unwrap().book_id();
        let save = root.path().join(format!("{id}.position"));
        Self {
            root,
            path,
            save,
            id,
        }
    }

    fn start(&self, a: &Account<'_>, fat: bool) -> Result<Session, String> {
        open(
            a,
            &self.path,
            self.root.path(),
            fat,
            Cancellation::default(),
        )
        .map(|(s, _)| s)
    }

    fn turn(&self, fat: bool) {
        let mut store = if fat {
            FileProgressStore::on_fat(self.root.path())
        } else {
            FileProgressStore::new(self.root.path())
        };
        store.save(self.id, NEXT).unwrap();
    }
}

#[test]
fn local_empty_does_not_create_progress_or_ignore_broken_saves() {
    let book = Book::new();
    let load = || Input::load(&book.path, book.root.path(), true);
    let first = load().unwrap();
    assert_eq!(first.parts().2.position.byte_offset, 0);
    assert!(!book.save.exists());
    for ext in ["new", "bak", "position"] {
        let sidecar = book.save.with_extension(ext);
        fs::write(&sidecar, b"broken").unwrap();
        assert!(!first.unchanged(&book.path, book.root.path()));
        assert!(load().is_err());
        fs::remove_file(sidecar).unwrap();
    }
    let legacy = book.root.path().join("8ba99b939a7053a0.position");
    fs::write(&legacy, b"1:1:0").unwrap();
    assert!(load().is_err());
    fs::rename(&legacy, book.root.path().join("unrelated.position")).unwrap();
    assert!(matches!(load(), Ok(Input::Fresh { .. })));
    assert!(!book.save.exists());
    book.turn(true);
    assert!(!first.unchanged(&book.path, book.root.path()));
    assert!(matches!(load(), Ok(Input::Saved(_))));
}

#[test]
fn local_baseline_is_scoped_exclusive_and_contains_no_login() {
    let book = Book::new();
    let doc = Document::fingerprint(Cursor::new(EPUB)).unwrap();
    let a = account("https://books.example");
    let acquire =
        |a: &Account<'_>, d: &Document| Baseline::acquire(book.root.path(), a, book.id, d);
    let mut mark = acquire(&a, &doc).unwrap();
    let other = Account {
        user: "another",
        ..a
    };
    assert!(acquire(&other, &doc).is_err());
    assert!(!mark.known());
    mark.remember(FIRST).unwrap();
    assert!(mark.matches(FIRST));
    assert!(!mark.matches(NEXT));
    drop(mark);
    assert!(
        acquire(&account("https://BOOKS.example:443/"), &doc)
            .unwrap()
            .matches(FIRST)
    );
    assert!(!acquire(&other, &doc).unwrap().known());
    assert!(
        !acquire(&account("https://elsewhere.example"), &doc)
            .unwrap()
            .known()
    );
    let different = Document::fingerprint(Cursor::new(b"different")).unwrap();
    assert!(!acquire(&a, &different).unwrap().known());
    let mut mark = acquire(&a, &doc).unwrap();
    for entry in fs::read_dir(book.root.path()).unwrap() {
        let path = entry.unwrap().path();
        if path == book.path {
            continue;
        }
        let body = fs::read_to_string(&path).unwrap();
        for private in [a.user, a.password, a.device, a.origin] {
            assert!(!body.contains(private) && !path.to_string_lossy().contains(private));
        }
        if path.extension().unwrap() == "bookorbit" {
            fs::write(path, "corrupt").unwrap();
        }
    }
    assert!(mark.remember(NEXT).is_err());
    drop(mark);
    assert!(acquire(&a, &doc).is_err());
}

#[cfg(unix)]
#[test]
fn local_lock_replacement_invalidates_the_session() {
    let book = Book::new();
    let doc = Document::fingerprint(Cursor::new(EPUB)).unwrap();
    let a = account("https://books.example");
    let mut mark = Baseline::acquire(book.root.path(), &a, book.id, &doc).unwrap();
    let path = book.root.path().join(format!("{}.bookorbit.lock", book.id));
    fs::remove_file(&path).unwrap();
    fs::write(&path, b"").unwrap();
    assert!(mark.remember(FIRST).is_err());
}

#[test]
fn local_cancel_and_approximate_never_authorize_a_write() {
    let book = Book::new();
    let cancel = Cancellation::default();
    cancel.cancel();
    assert!(
        open(
            &account("http://127.0.0.1:1"),
            &book.path,
            book.root.path(),
            false,
            cancel
        )
        .is_err()
    );
    for evidence in [Evidence::Approximate, Evidence::Synthetic] {
        let pair = Passage {
            position: FIRST,
            evidence,
            pointer: POINTER.into(),
            text: "sea".into(),
        };
        assert!(exact(Some(&pair)).is_err());
    }
    assert_eq!(fs::read_dir(book.root.path()).unwrap().count(), 1);
}

fn ok(body: &str) -> String {
    reply("200 OK", body)
}

fn record(pointer: &str, timestamp: u64) -> String {
    format!(
        r#"{{"document":"{DIGEST}","percentage":0.02,"progress":"{pointer}","timestamp":{timestamp}}}"#
    )
}

fn sign_in(request: &str) -> bool {
    request.starts_with("GET /api/v1/koreader/users/auth ")
}

const AUTH: &str = r#"{"authorized":"OK"}"#;

#[test]
fn offline_open_and_failed_auth_leave_the_saved_passage_alone() {
    for error in ["", "401 Unauthorized"] {
        let book = Book::new();
        book.turn(false);
        let calls = fixture(
            |_, request| {
                assert!(sign_in(request));
                if error.is_empty() {
                    String::new()
                } else {
                    reply(error, "test-secret")
                }
            },
            |origin| {
                let message = book.start(&account(origin), false).err().unwrap();
                assert!(!message.contains("test-secret"));
            },
        );
        assert_eq!(calls, 1);
        assert_eq!(fs::read(&book.save).unwrap(), b"2:1:439");
        assert_eq!(fs::read_dir(book.root.path()).unwrap().count(), 2);
    }
}

#[test]
fn first_restore_turn_verify_restart_then_receive_without_another_upload() {
    for fat in [false, true] {
        let book = Book::new();
        let mut remote = record(POINTER, 10);
        let calls = fixture(
            |i, request| {
                if sign_in(request) {
                    return ok(AUTH);
                }
                if request.starts_with("PUT ") {
                    // Open GET + confirmation, close GET + confirmation.
                    assert_eq!(i, 6);
                    let (_, body) = request.split_once("\r\n\r\n").unwrap();
                    assert!(body.contains(r#""timestamp":75"#));
                    assert!(!body.contains("test-secret"));
                    remote = body.into();
                    return ok(&format!(r#"{{"document":"{DIGEST}","timestamp":75}}"#));
                }
                if i >= 11 {
                    remote = record(POINTER, 80);
                }
                assert!(request.starts_with("GET /api/v1/koreader/syncs/progress/"));
                ok(&remote)
            },
            |origin| {
                let a = account(origin);
                let session = book.start(&a, fat).unwrap();
                assert_eq!(fs::read(&book.save).unwrap(), b"2:0:54");
                book.turn(fat);
                finish(
                    session,
                    &a,
                    Cancellation::default(),
                    UNIX_EPOCH + Duration::from_secs(75),
                )
                .unwrap();
                let baseline = fs::read_dir(book.root.path())
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .find(|p| p.extension().is_some_and(|ext| ext == "bookorbit"))
                    .unwrap();
                let old = UNIX_EPOCH + Duration::from_secs(946_684_800);
                for path in [&book.save, &baseline] {
                    fs::File::options()
                        .write(true)
                        .open(path)
                        .unwrap()
                        .set_modified(old)
                        .unwrap();
                }
                // Even a rewritten save at the same anchor (e.g. reflow) is silent.
                let session = book.start(&a, fat).unwrap();
                assert_eq!(fs::read(&book.save).unwrap(), b"2:1:439");
                assert_eq!(book.save.metadata().unwrap().modified().unwrap(), old);
                book.turn(fat);
                close(session, &a, Cancellation::default()).unwrap();
                assert_eq!(baseline.metadata().unwrap().modified().unwrap(), old);
                let session = book.start(&a, fat).unwrap();
                assert_eq!(fs::read(&book.save).unwrap(), b"2:0:54");
                close(session, &a, Cancellation::default()).unwrap();
            },
        );
        assert_eq!(calls, 13);
    }
}

#[test]
fn unpaired_saves_and_estimates_always_require_review() {
    for (saved, pointer) in [(true, POINTER), (false, "/unmapped")] {
        let book = Book::new();
        if saved {
            book.turn(false);
        }
        let calls = fixture(
            |_, request| {
                assert!(request.starts_with("GET "));
                if sign_in(request) {
                    ok(AUTH)
                } else {
                    ok(&record(pointer, 123))
                }
            },
            |origin| {
                let reason = book.start(&account(origin), false).err().unwrap();
                assert_eq!(reason, if saved { CHANGED } else { REVIEW });
            },
        );
        assert_eq!(calls, 2);
        if saved {
            assert_eq!(fs::read(book.save).unwrap(), b"2:1:439");
        } else {
            assert!(!book.save.exists());
        }
    }
}

#[test]
fn first_restore_rechecks_both_sides_even_at_byte_zero() {
    for local in [false, true] {
        let book = Book::new();
        let calls = fixture(
            |i, request| {
                if sign_in(request) {
                    return ok(AUTH);
                }
                assert!(request.starts_with("GET "));
                if local && i == 2 {
                    book.turn(true);
                }
                let revision = if local || i == 1 { 10 } else { 11 };
                ok(&record("/body/DocFragment[2]/body/h1/text().0", revision))
            },
            |origin| assert!(book.start(&account(origin), true).is_err()),
        );
        assert_eq!(calls, 3);
        if local {
            assert_eq!(fs::read(book.save).unwrap(), b"2:1:439");
        } else {
            assert!(!book.save.exists());
        }
    }
}

#[test]
fn empty_server_only_gets_a_new_event_and_verification_is_mandatory() {
    for acknowledged in [false, true] {
        let book = Book::new();
        let calls = fixture(
            |i, request| {
                if sign_in(request) {
                    return ok(AUTH);
                }
                if request.starts_with("PUT ") {
                    assert_eq!(i, 7);
                    // A dropped response must not trigger any automatic retry.
                    if !acknowledged {
                        return String::new();
                    }
                    return ok(&format!(r#"{{"document":"{DIGEST}","timestamp":99}}"#));
                }
                ok("{}") // a server may acknowledge a PUT without applying it
            },
            |origin| {
                let a = account(origin);
                let first = book.start(&a, false).unwrap();
                close(first, &a, Cancellation::default()).unwrap();
                assert!(!book.save.exists());
                let second = book.start(&a, false).unwrap();
                book.turn(false);
                assert!(close(second, &a, Cancellation::default()).is_err());
                assert_eq!(fs::read(&book.save).unwrap(), b"2:1:439");
                assert!(
                    fs::read_dir(book.root.path()).unwrap().all(|entry| entry
                        .unwrap()
                        .path()
                        .extension()
                        .unwrap()
                        != "bookorbit")
                );
            },
        );
        assert_eq!(calls, 8 + usize::from(acknowledged));
    }
}

#[test]
fn close_blocks_remote_revisions_and_late_local_changes_before_put() {
    for (interrupt, local) in [(3, false), (4, false), (4, true)] {
        let book = Book::new();
        fs::write(&book.save, "2:0:54").unwrap();
        let calls = fixture(
            |i, request| {
                if sign_in(request) {
                    return ok(AUTH);
                }
                assert!(request.starts_with("GET "));
                if i == interrupt {
                    if local {
                        fs::write(&book.save, "2:0:55").unwrap();
                    } else {
                        return ok(&record(POINTER, 101));
                    }
                }
                ok(&record(POINTER, 100))
            },
            |origin| {
                let a = account(origin);
                let session = book.start(&a, false).unwrap();
                book.turn(false);
                assert!(close(session, &a, Cancellation::default()).is_err());
            },
        );
        assert_eq!(calls, interrupt + 1);
        assert_eq!(
            fs::read_to_string(book.save).unwrap(),
            if local { "2:0:55" } else { "2:1:439" }
        );
    }
}

#[test]
fn durable_agreement_does_not_cross_accounts_or_override_offline_reading() {
    let book = Book::new();
    fs::write(&book.save, "2:0:54").unwrap();
    let calls = fixture(
        |i, request| {
            assert!(request.starts_with("GET "));
            if sign_in(request) {
                return ok(AUTH);
            }
            ok(&record(if i == 1 { POINTER } else { OTHER }, 10))
        },
        |origin| {
            let a = account(origin);
            let session = book.start(&a, false).unwrap();
            drop(session); // failed reader exit
            let b = Account {
                user: "other-reader",
                ..a
            };
            assert!(book.start(&b, false).is_err());
            assert_eq!(fs::read(&book.save).unwrap(), b"2:0:54");
            fs::write(&book.save, "2:0:55").unwrap();
            assert!(book.start(&a, false).is_err());
            assert_eq!(fs::read(&book.save).unwrap(), b"2:0:55");
        },
    );
    assert_eq!(calls, 6);
}

#[test]
fn a_changed_epub_outside_the_document_sample_stops_close_before_sign_in() {
    let book = Book::new();
    // A legal ZIP comment changes neither normalized position nor local book ID.
    let mut bytes = EPUB.to_vec();
    bytes.truncate(bytes.len() - 2);
    bytes.extend_from_slice(&12_000u16.to_le_bytes());
    bytes.resize(bytes.len() + 12_000, b'a');
    fs::write(&book.path, &bytes).unwrap();
    let calls = fixture(
        |_, request| if sign_in(request) { ok(AUTH) } else { ok("{}") },
        |origin| {
            let a = account(origin);
            let session = book.start(&a, false).unwrap();
            book.turn(false);
            *bytes.last_mut().unwrap() = b'b';
            fs::write(&book.path, bytes).unwrap();
            let changed = local::load(&book.path, book.root.path(), false, 0).unwrap();
            assert_eq!(changed.local.document, session.document);
            assert_eq!(changed.book, session.book);
            assert_eq!(
                close(session, &a, Cancellation::default()).unwrap_err(),
                CHANGED
            );
        },
    );
    assert_eq!(calls, 2);
}
