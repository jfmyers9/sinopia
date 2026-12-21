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
                // Even a rewritten save at the same anchor (e.g. reflow) is silent.
                let session = book.start(&a, fat).unwrap();
                assert_eq!(fs::read(&book.save).unwrap(), b"2:1:439");
                book.turn(fat);
                close(session, &a, Cancellation::default()).unwrap();
                let session = book.start(&a, fat).unwrap();
                assert_eq!(fs::read(&book.save).unwrap(), b"2:0:54");
                close(session, &a, Cancellation::default()).unwrap();
            },
        );
        assert_eq!(calls, 13);
    }
}
