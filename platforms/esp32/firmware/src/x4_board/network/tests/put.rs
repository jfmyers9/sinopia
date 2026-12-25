//! Confirm a real publication through the protocol client and the same
//! encoder used by both firmware transports. Fixed in-memory replies only.
use super::*;
use sinopia_core::{Publication, ReadingPosition};
use sinopia_kosync::{
    Client, Sender, Service,
    manual::{Anchor, Confirmation, Outcome},
};

const BOOK: &[u8] = include_bytes!("../../../../../../../examples/the-tide-clock.epub");
const DIGEST: &str = "cb7cb42d05988b4a87504f2163a6af36";
const POINTER: &str = "/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].25";
const AUTH: &str = "ca65c9472573cc381b190e5764039326";

fn profile(service: Service) -> (&'static str, &'static str) {
    match service {
        Service::KoSync => ("", "application/vnd.koreader.v1+json"),
        Service::BookOrbit => ("/api/v1/koreader", "application/json"),
    }
}

pub(super) fn reply(step: usize) -> String {
    let json = match step {
        0 | 1 => "{}".to_owned(),
        2 => format!(r#"{{"document":"{DIGEST}","timestamp":123}}"#),
        3 => format!(
            r#"{{"document":"{DIGEST}","percentage":0.56,"progress":"{POINTER}","device_id":"local","timestamp":123}}"#
        ),
        _ => panic!("unexpected retry"),
    };
    format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{json}",
        json.len()
    )
}

pub(super) fn check(sent: &[u8], host: &str, service: Service, body: &[u8]) {
    let (prefix, accept) = profile(service);
    let (method, suffix, framing) = if body.is_empty() {
        ("GET", format!("/{DIGEST}"), String::new())
    } else {
        let text = std::str::from_utf8(body).unwrap();
        assert!(text.contains(POINTER));
        assert!(text.contains("liseuse-é"));
        assert_eq!(
            text.contains("\"timestamp\":123"),
            service == Service::BookOrbit
        );
        (
            "PUT",
            String::new(),
            format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            ),
        )
    };
    let header = format!(
        "{method} {prefix}/syncs/progress{suffix} HTTP/1.1\r\nHost: {host}\r\nAccept: {accept}\r\nX-Auth-User: fixture\r\nX-Auth-Key: {AUTH}\r\n{framing}Connection: close\r\n\r\n"
    );
    assert!(sent.strip_prefix(header.as_bytes()) == Some(body));
}

pub(super) fn station(
    target: &mut Target<'_, '_>,
    budget: &Budget<'_>,
    step: usize,
) -> Result<Response> {
    let response = reply(step);
    let mut stream = Fixture::new(response.as_bytes());
    let result = http::exchange(&mut stream, target, budget)?;
    let Payload::Progress(req) = &target.request else {
        panic!()
    };
    let service = if req.path.starts_with("/api/") {
        Service::BookOrbit
    } else {
        Service::KoSync
    };
    check(
        &stream.sent,
        "reader.example:9443",
        service,
        req.put.unwrap_or_default(),
    );
    Ok(result)
}

pub(super) fn publish(service: Service, mut send: impl FnMut(Request, usize) -> Result<Response>) {
    struct Manual<F>(F, usize);
    impl<F: FnMut(Request, usize) -> Result<Response>> Sender for &mut Manual<F> {
        fn send(&mut self, req: Request) -> Result<Response> {
            let step = self.1;
            self.1 += 1;
            assert_eq!(req.method, ["GET", "GET", "PUT", "GET"][step]);
            (self.0)(req, step)
        }
    }
    let anchor = Anchor {
        book: Publication::open(BOOK).unwrap().book_id(),
        position: ReadingPosition {
            chapter: Some(1),
            byte_offset: 439,
        },
        modified: 123,
    };
    let mut server = Manual(&mut send, 0);
    let mut client = Client::loopback(
        &mut server,
        1,
        service,
        "fixture",
        "fixture-pass",
        "liseuse-é",
        "local",
    )
    .unwrap();
    let review = client.manual_at(&BOOK, anchor, || false).unwrap();
    assert_eq!(
        review.confirm(Confirmation::Publish, &BOOK, || Some(anchor), || false),
        Ok(Outcome::Published { timestamp: 123 })
    );
    assert_eq!(server.1, 4);
}

#[test]
fn both_providers_use_one_fresh_wifi_connection_per_request() {
    for service in [Service::KoSync, Service::BookOrbit] {
        TRACE.set((0, 0, 0));
        publish(service, |req, _| {
            fetch(
                "test",
                "password",
                "https://reader.example:9443",
                req,
                &Budget::new(&|| false),
            )
        });
        assert_eq!(TRACE.get(), (4, 4, 4));
    }
}

// A synthetic instance of the same canonical BookOrbit payload, for
// mutating individual fields and simulating partial transfers.
pub(super) fn put() -> Request {
    let mut req = request();
    req.method = "PUT";
    req.url.truncate(req.url.len() - DOC.len() - 1);
    req.headers
        .push(("content-type".into(), "application/json".into()));
    req.body = format!(r#"{{"device":"fixture","device_id":"local","document":"{DOC}","percentage":0.5,"progress":"{POINTER}","timestamp":123}}"#).into_bytes();
    req
}

#[test]
fn reject_unscoped_or_malformed_writes_before_association() {
    TRACE.set((0, 0, 0));
    assert!(target(ORIGIN, &put()).is_some());
    for n in 0..15 {
        let bad = || {
            let mut req = put();
            match n {
                0 => req.method = "PATCH",
                1 => req.method = "GET",
                2 => req.url.push_str("/extra"),
                3 => req.url = req.url.replace(":1/", ":2/"),
                4 => req.url = req.url.replace("127.0.0.1", "evil.test"),
                5 => req.headers[1].1.push_str("\r\nHost: evil.test"),
                6 => req.headers.push(("host".into(), "evil.test".into())),
                7 => req.headers.push(("content-length".into(), "0".into())),
                8 => req
                    .headers
                    .push(("transfer-encoding".into(), "chunked".into())),
                9 => req.headers[3].1 = "text/plain".into(),
                10 => req.headers[0].1 = profile(Service::KoSync).1.into(),
                11 => req.body.clear(),
                12 => req.body.extend_from_slice(b"{}"),
                13 => req.body.resize(sinopia_kosync::BODY_LIMIT + 1, 0),
                _ => req.url.push_str("?x"),
            }
            req
        };
        let budget = Budget::new(&|| false);
        assert!(fetch("test", "password", ORIGIN, bad(), &budget).is_err());
        #[cfg(feature = "x4-tailnet")]
        assert!(
            fetch_tailnet(
                "test",
                "password",
                "https://Books",
                bad(),
                &budget,
                &|_| panic!()
            )
            .is_err()
        );
    }
    for origin in [
        "https://Books.fixture.ts.net",
        "https://user@reader.example",
        "https://reader.example\r\nHost: evil.test",
    ] {
        assert!(fetch("test", "password", origin, put(), &Budget::new(&|| false)).is_err());
    }
    assert_eq!(TRACE.get(), (0, 0, 0));
}

#[test]
fn ambiguous_delivery_never_restarts_the_write() {
    let req = put();
    let mut target = target(ORIGIN, &req).unwrap();
    for reply in [
        b"HTTP/1.1 307 Redirect\r\nLocation: https://evil.test\r\nContent-Length: 0\r\n\r\n"
            .as_slice(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\n\r\n{}",
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n{}",
        b"",
    ] {
        let mut stream = Fixture::new(reply);
        assert_eq!(
            http::exchange(&mut stream, &mut target, &Budget::new(&|| false)).err(),
            Some(Error::Offline)
        );
        assert!(stream.sent.ends_with(&req.body));
        assert_eq!(stream.sent.windows(4).filter(|w| *w == b"PUT ").count(), 1);
    }
}

#[test]
fn bounded_put_uses_borrowed_chunks_and_stops_on_interrupted_tls() {
    struct Partial {
        sent: Vec<u8>,
        fail: bool,
    }
    impl http::Stream for Partial {
        fn write(&mut self, bytes: &[u8]) -> Result<usize> {
            assert!(bytes.len() <= 1024);
            if self.fail && self.sent.len() > 1024 {
                return Err(Error::Timeout);
            }
            self.sent.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn read(&mut self, _: &mut [u8]) -> Result<usize> {
            assert!(!self.fail);
            Err(Error::Offline)
        }
    }
    let mut req = put();
    req.body.resize(4096, b' ');
    let mut target = target(ORIGIN, &req).unwrap();
    let Payload::Progress(progress) = &target.request else {
        panic!()
    };
    assert_eq!(progress.put.unwrap().as_ptr(), req.body.as_ptr());
    for fail in [true, false] {
        let mut stream = Partial { sent: vec![], fail };
        assert_eq!(
            http::exchange(&mut stream, &mut target, &Budget::new(&|| false)).err(),
            Some(if fail { Error::Timeout } else { Error::Offline })
        );
        let start = stream
            .sent
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .unwrap()
            + 4;
        assert_eq!(
            &stream.sent[start..],
            &req.body[..if fail { 1024 } else { 4096 }]
        );
    }
    req.body.push(b' ');
    assert!(preflight(&req, &Budget::new(&|| false)).is_err());
}

#[test]
fn preflight_before_association_and_no_replay_after_rejection() {
    TRACE.set((0, 0, 0));
    let budget = Budget::new(&|| false);
    let run = |f: fn(&mut dyn Sender)| {
        with_operation(
            "test",
            "password",
            ORIGIN,
            &budget,
            #[cfg(feature = "x4-tailnet")]
            None,
            |op| f(op),
        )
        .unwrap();
    };
    run(|op| {
        assert!(op.send(put()).is_err());
        assert!(op.send(request()).is_err());
    });
    run(|op| {
        let mut bad = request();
        bad.url.push('?');
        assert!(op.send(bad).is_err());
    });
    assert_eq!(TRACE.get(), (0, 0, 0));
    run(|op| {
        op.send(request()).unwrap();
        let mut other = put();
        other.body = String::from_utf8(other.body)
            .unwrap()
            .replace(DOC, DIGEST)
            .into_bytes();
        assert!(sinopia_kosync::progress_put(&other).is_some());
        assert!(op.send(other).is_err());
        assert!(op.send(put()).is_err());
    });
    assert_eq!(TRACE.get(), (1, 1, 1));
    assert_eq!(SOCKETS_CLOSED.get(), 1);
}

#[test]
fn first_send_starts_the_deadline_and_later_steps_never_extend_it() {
    TRACE.set((0, 0, 0));
    let budget = Budget::new(&|| false);
    budget.deadline.set(Instant::now()); // simulate a long EPUB recheck
    let result = with_operation(
        "test",
        "password",
        ORIGIN,
        &budget,
        #[cfg(feature = "x4-tailnet")]
        None,
        |op| {
            op.send(request()).unwrap();
            budget.deadline.set(Instant::now());
            assert_eq!(op.send(put()).err(), Some(Error::Timeout));
        },
    );
    assert_eq!(result, Err(Error::Timeout));
    assert_eq!(TRACE.get(), (1, 1, 1));
    assert_eq!(SOCKETS_CLOSED.get(), 1);
}
