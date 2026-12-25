//! Real crengine positions, fixture credentials and a scripted sender only.
use super::{BOOK, DIGEST, Fake, REMOTE, Reply, json, record, response};
use sinopia_core::ReadingPosition;
use sinopia_kosync::{
    Comparison, Error, Request, Service, TransportError, compare_at,
    compare_service_at_cancellable, progress_request,
};
use std::cell::Cell;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

const SEA: ReadingPosition = ReadingPosition {
    chapter: Some(0),
    byte_offset: 54,
};

// No Write implementation. Reject whole-file or oversized reads, and start
// away from offset zero to exercise restoration even on failed transfers.
struct SectorFile<'a>(Cursor<&'static [u8]>, &'a Cell<bool>);

impl Read for SectorFile<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        assert!(buffer.len() <= 512);
        if self.1.get() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        self.0.read(buffer)
    }
}

impl Seek for SectorFile<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

fn check(position: ReadingPosition, reply: Reply) -> Result<Comparison, Error> {
    let removed = Cell::new(false);
    let mut file = SectorFile(Cursor::new(BOOK), &removed);
    file.0.set_position(37);
    let mut fake = Fake::default();
    fake.replies.push_back(reply);
    let result = compare_at(&mut fake, &mut file, position, "fixture", "fixture-pass");
    assert_eq!(file.0.position(), 37);
    assert_eq!(fake.methods(), ["GET"]);
    let request = &fake.sent[0];
    assert_eq!(
        progress_request(request),
        Some((Service::BookOrbit, DIGEST))
    );
    assert_eq!(
        request.url,
        format!("http://127.0.0.1:1/api/v1/koreader/syncs/progress/{DIGEST}")
    );
    assert!(request.body.is_empty());
    for (name, value) in [
        ("accept", "application/json"),
        ("x-auth-user", "fixture"),
        ("x-auth-key", "ca65c9472573cc381b190e5764039326"),
    ] {
        assert!(request.headers.contains(&(name.into(), value.into())));
    }
    result
}

#[test]
fn only_the_selected_progress_route_and_ordered_headers_can_be_forwarded() {
    fn reject(original: &Request, change: impl FnOnce(&mut Request)) {
        let mut request = Request {
            method: original.method,
            url: original.url.clone(),
            headers: original.headers.clone(),
            body: original.body.clone(),
        };
        change(&mut request);
        assert!(progress_request(&request).is_none());
    }

    for service in [Service::KoSync, Service::BookOrbit] {
        let mut fake = Fake::default();
        fake.replies.push_back(record(REMOTE, 0));
        assert_eq!(
            compare_service_at_cancellable(
                &mut fake,
                &mut Cursor::new(BOOK),
                SEA,
                service,
                "fixture",
                "fixture-pass",
                || false,
            ),
            Ok(Comparison::Same)
        );
        let [request] = fake.sent.as_slice() else {
            panic!("expected one GET")
        };
        assert_eq!(progress_request(request), Some((service, DIGEST)));
        let other_media = match service {
            Service::KoSync => "application/json",
            Service::BookOrbit => "application/vnd.koreader.v1+json",
        };
        reject(request, |r| r.headers[0].1 = other_media.into());
        reject(request, |r| r.headers[0].1.push_str("; charset=utf-8"));
        reject(request, |r| r.method = "PUT");
        reject(request, |r| r.body.push(0));
        reject(request, |r| r.headers.swap(1, 2));
        reject(request, |r| r.headers.truncate(2));
        reject(request, |r| r.headers.push(r.headers[1].clone()));
        for index in 0..3 {
            reject(request, |r| r.headers[index].0.make_ascii_uppercase());
        }
        for user in ["", "  ", "a\r\nb", "a\0b", &"é".repeat(129)] {
            reject(request, |r| r.headers[1].1 = user.into());
        }
        for invalid in [
            DIGEST.to_uppercase(),
            "g".repeat(32),
            "0".repeat(31),
            "0".repeat(33),
        ] {
            reject(request, |r| r.url = r.url.replace(DIGEST, &invalid));
            reject(request, |r| r.headers[2].1 = invalid);
        }
        for (part, replacement) in [
            ("http:", "https:"),
            ("127.0.0.1:1", "localhost:1"),
            ("127.0.0.1:1", "127.0.0.1:10"),
            ("127.0.0.1:1", "user@127.0.0.1:1"),
            ("/syncs/", "/other/../syncs/"),
            ("/syncs/", "/%73yncs/"),
            ("/syncs/", "//syncs/"),
        ] {
            reject(request, |r| r.url = r.url.replace(part, replacement));
        }
        for suffix in ["/", "?more", "#fragment"] {
            reject(request, |r| r.url.push_str(suffix));
        }
    }
}

#[test]
fn recorded_pointers_compare_by_linear_chapter_and_normalized_byte() {
    // All responses report the same percentage, independent of their passage.
    let mut exact = 0;
    for row in include_str!("../../../interop/crengine.tsv")
        .lines()
        .skip(1)
    {
        let fields: Vec<_> = row.split('\t').collect();
        let expected = if fields[4] == "-" {
            Comparison::Unmapped
        } else {
            let chapter = fields[4].parse::<u32>().unwrap();
            let byte_offset = fields[5].parse::<u64>().unwrap();
            let local = ReadingPosition {
                chapter: Some(chapter),
                byte_offset,
            };
            assert_eq!(
                check(local, record(fields[6], 0)),
                Ok(Comparison::Same),
                "{row}"
            );
            exact += 1;
            if chapter > 0 || byte_offset > 54 {
                Comparison::Ahead
            } else if byte_offset < 54 {
                Comparison::Behind
            } else {
                Comparison::Same
            }
        };
        assert_eq!(check(SEA, record(fields[6], 1)), Ok(expected), "{row}");
    }
    assert_eq!(exact, 49);
    // An older timestamp can still point to a later chapter.
    assert_eq!(
        check(SEA, record("/body/DocFragment[4]/body/h1/text().0", 0)),
        Ok(Comparison::Ahead)
    );
    assert_eq!(
        check(
            ReadingPosition {
                chapter: Some(1),
                byte_offset: 0
            },
            record(REMOTE, u64::MAX)
        ),
        Ok(Comparison::Behind)
    );
}

#[test]
fn missing_is_distinct_from_unsupported_ambiguous_or_percentage_only() {
    assert_eq!(
        check(SEA, response(200, json!({}))),
        Ok(Comparison::Missing)
    );
    for pointer in [
        None,
        Some("unsupported"),
        Some("/body/DocFragment[2]/body/p/text().0"),
        Some("/body/DocFragment[2]/body/p[1]/em/text().999"),
    ] {
        let reply = response(
            200,
            json!({"document":DIGEST,"percentage":54.0/1880.0,"progress":pointer}),
        );
        assert_eq!(check(SEA, reply), Ok(Comparison::Unmapped));
    }
}

#[test]
fn failed_or_mismatched_lookup_never_becomes_a_comparison() {
    for (reply, expected) in [
        (
            response(
                200,
                json!({"document":"other","progress":REMOTE,"percentage":0.0}),
            ),
            Error::WrongDocument,
        ),
        (response(401, json!({})), Error::Credentials),
        (response(404, json!({})), Error::Http(404)),
        (
            response(200, json!({"progress":REMOTE})),
            Error::InvalidResponse,
        ),
        (
            Err(TransportError::Cancelled),
            Error::Transport(TransportError::Cancelled),
        ),
        (
            Err(TransportError::Offline),
            Error::Transport(TransportError::Offline),
        ),
        (
            Err(TransportError::Timeout),
            Error::Transport(TransportError::Timeout),
        ),
    ] {
        assert_eq!(check(SEA, reply), Err(expected));
    }
}

#[test]
fn invalid_local_input_fails_before_get() {
    let mut fake = Fake::default();
    for (book, chapter, byte_offset) in [
        (BOOK, None, 0),
        (BOOK, Some(3), 0),
        (BOOK, Some(0), u64::MAX),
        (BOOK, Some(1), 17), // Inside a Unicode quotation mark.
        (b"broken".as_slice(), Some(0), 0),
    ] {
        let mut file = Cursor::new(book);
        let position = ReadingPosition {
            chapter,
            byte_offset,
        };
        assert_eq!(
            compare_at(&mut fake, &mut file, position, "fixture", "fixture-pass"),
            Err(Error::InvalidLocal)
        );
        assert_eq!(file.position(), 0);
    }
    assert_eq!(
        compare_at(&mut fake, &mut Cursor::new(BOOK), SEA, "", "fixture-pass"),
        Err(Error::Credentials)
    );
    assert!(fake.sent.is_empty());
}

#[test]
fn storage_loss_after_get_is_an_error_even_if_percentage_matches() {
    struct RemoveCard<'a>(&'a Cell<bool>);
    impl sinopia_kosync::Sender for RemoveCard<'_> {
        fn send(&mut self, request: sinopia_kosync::Request) -> Reply {
            assert_eq!(request.method, "GET");
            assert!(!self.0.replace(true));
            response(
                200,
                json!({"document":DIGEST,"percentage":54.0/1880.0,"progress":REMOTE}),
            )
        }
    }
    let removed = Cell::new(false);
    let mut file = SectorFile(Cursor::new(BOOK), &removed);
    file.0.set_position(42);
    assert_eq!(
        compare_at(
            RemoveCard(&removed),
            &mut file,
            SEA,
            "fixture",
            "fixture-pass"
        ),
        Err(Error::InvalidLocal)
    );
    assert!(removed.get());
    assert_eq!(file.0.position(), 42);
}

#[test]
fn cancellation_on_either_side_of_get_preserves_the_cursor_and_stops_reads() {
    use sinopia_kosync::{Sender, compare_at_cancellable};

    #[derive(Clone, Copy)]
    enum Stop {
        Never,
        AfterReads(usize),
        Response,
    }
    #[derive(Default)]
    struct Trace {
        reads: Cell<usize>,
        sent_at: Cell<Option<usize>>,
    }
    struct Input<'a>(Cursor<&'static [u8]>, &'a Trace);
    impl Seek for Input<'_> {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
        }
    }
    impl Read for Input<'_> {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            assert!(bytes.len() <= 512);
            self.1.reads.set(self.1.reads.get() + 1);
            self.0.read(bytes)
        }
    }
    impl Sender for &Trace {
        fn send(&mut self, request: Request) -> Reply {
            assert_eq!(request.method, "GET");
            assert_eq!(self.sent_at.replace(Some(self.reads.get())), None);
            record(REMOTE, 12)
        }
    }

    let run = |stop: Stop, expected| {
        let trace = Trace::default();
        let mut file = Input(Cursor::new(BOOK), &trace);
        file.0.set_position(42);
        let fired = Cell::new(false);
        let result =
            compare_at_cancellable(&trace, &mut file, SEA, "fixture", "fixture-pass", || {
                let stop_now = match stop {
                    Stop::Never => false,
                    Stop::AfterReads(count) => trace.reads.get() >= count,
                    Stop::Response => trace.sent_at.get().is_some(),
                };
                // Model a single button event rather than a persistent flag.
                stop_now && !fired.replace(true)
            });
        assert_eq!(result, expected);
        assert_eq!(file.0.position(), 42);
        (trace.reads.get(), trace.sent_at.get())
    };
    // Find the request boundary independently of the ZIP reader's metadata
    // access pattern. The last pre-GET reads are sparse digest samples.
    let (total, sent) = run(Stop::Never, Ok(Comparison::Same));
    let boundary = sent.unwrap();
    assert!(total > boundary + 1 && boundary > 2);
    let cancelled = || Err(Error::Transport(TransportError::Cancelled));
    for count in [0, 1, boundary - 1, boundary] {
        assert_eq!(run(Stop::AfterReads(count), cancelled()), (count, None));
    }
    assert_eq!(run(Stop::Response, cancelled()), (boundary, sent));
    assert_eq!(
        run(Stop::AfterReads(boundary + 1), cancelled()),
        (boundary + 1, sent)
    );
}
