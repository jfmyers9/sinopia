//! No radio or sockets. Exercise the same preflight, lifetime and HTTP code
//! with a station trace and a deliberately fragmented byte stream.
use super::*;
use std::cell::Cell;

mod catalog;
#[path = "idf/clock.rs"]
mod clock;
#[cfg(feature = "x4-tailnet")]
#[allow(unsafe_code)]
mod native;
mod put;
mod server;
mod tailnet;

#[test]
fn only_exact_login_get_passes_the_single_request_guard() {
    let mut auth = request();
    auth.url = "http://127.0.0.1:1/api/v1/koreader/users/auth".into();
    assert!(target(ORIGIN, &auth).is_some());
    assert!(sinopia_kosync::progress_request(&auth).is_none());
    auth.method = "PUT";
    assert!(target(ORIGIN, &auth).is_none());
    auth.method = "GET";
    auth.body.push(0);
    assert!(target(ORIGIN, &auth).is_none());
    auth.body.clear();
    auth.url.push_str("?redirect=1");
    assert!(target(ORIGIN, &auth).is_none());
}

thread_local! {
    static CLOCKS: Cell<usize> = const { Cell::new(0) };
    static ADDRESSES: Cell<usize> = const { Cell::new(0) };
    static SOCKETS_CLOSED: Cell<usize> = const { Cell::new(0) };
    static STOP_FAILURE: Cell<bool> = const { Cell::new(false) };
    static BAD_TIME: Cell<bool> = const {Cell::new(false)};
}

// A review or confirmation gets a fresh worker thread. Count actual
// resource boundaries independently of request count and connect polls.
pub(crate) fn assert_released(exchanges: usize, tailnet: bool) {
    assert_eq!(CLOCKS.get(), 1);
    #[cfg(feature = "x4-tailnet")]
    if tailnet {
        assert_eq!(TRACE.get(), (1, 0, 1));
        assert_eq!(ADDRESSES.get(), 0);
        native::assert_demo_released(exchanges);
        return;
    }
    assert!(!tailnet);
    #[cfg(feature = "x4-tailnet")]
    native::assert_unused();
    assert_eq!(TRACE.get(), (1, exchanges, 1));
    assert_eq!(ADDRESSES.get(), 1);
    assert_eq!(SOCKETS_CLOSED.get(), exchanges);
}

pub(crate) fn fail_release() {
    STOP_FAILURE.set(true);
}

pub(super) fn ensure_clock(budget: &Budget<'_>) -> Result<()> {
    budget.check()?;
    CLOCKS.set(CLOCKS.get() + 1);
    let (start, _, end) = TRACE.get();
    assert_eq!(start, end + 1);
    if BAD_TIME.get() {
        Err(Error::Timeout)
    } else {
        Ok(())
    }
}

#[test]
fn clock_failure_stops_before_tls_or_enrollment() {
    TRACE.set((0, 0, 0));
    BAD_TIME.set(true);
    let budget = Budget::new(&|| false);
    assert_eq!(
        fetch("test", "password", ORIGIN, request(), &budget).err(),
        Some(Error::Timeout)
    );
    assert!(budget.stage.get() == Stage::Clock);
    assert_eq!(TRACE.get(), (1, 0, 1));
    #[cfg(feature = "x4-tailnet")]
    {
        assert_eq!(
            fetch_tailnet(
                "test",
                "password",
                "https://books",
                request(),
                &budget,
                &|_| panic!()
            )
            .err(),
            Some(Error::Timeout)
        );
        assert_eq!(TRACE.get(), (2, 0, 2));
    }
    BAD_TIME.set(false);
}

#[test]
fn standard_wire_is_separate_from_bookorbit() {
    let mut req = request();
    req.url = req.url.replace("/api/v1/koreader/", "/");
    assert!(target(ORIGIN, &req).is_none());
    req.headers[0].1 = "application/vnd.koreader.v1+json".into();
    let mut stream = Fixture::new(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
    http::exchange(
        &mut stream,
        &mut target(ORIGIN, &req).unwrap(),
        &Budget::new(&|| false),
    )
    .unwrap();
    assert!(stream.sent.starts_with(format!("GET /syncs/progress/{DOC} HTTP/1.1\r\nHost: reader.example:8443\r\nAccept: application/vnd.koreader.v1+json\r\n").as_bytes()));
}

const ORIGIN: &str = "https://reader.example:8443";
const DOC: &str = "0123456789abcdef0123456789abcdef";
const KEY: &str = "11111111111111111111111111111111";

fn target<'a>(origin: &'a str, req: &'a Request) -> Option<Target<'a, 'a>> {
    Payload::Progress(preflight(req, &Budget::new(&|| false)).ok()?)
        .target(origin)
        .ok()
}

fn request() -> Request {
    Request {
        method: "GET",
        url: format!("http://127.0.0.1:1/api/v1/koreader/syncs/progress/{DOC}"),
        headers: vec![
            ("accept".into(), "application/json".into()),
            ("x-auth-user".into(), "fixture".into()),
            ("x-auth-key".into(), KEY.into()),
        ],
        body: vec![],
    }
}

thread_local! {
    static TRACE: Cell<(usize, usize, usize)> = const { Cell::new((0, 0, 0)) };
}

#[derive(Default)]
struct Mock {
    fail_start: bool,
    fail_stop: bool,
}

impl Station for Mock {
    fn discover(&mut self, budget: &Budget<'_>) -> Result<Networks> {
        budget.check()?;
        let (a, b, c) = TRACE.get();
        TRACE.set((a, b + 1, c));
        if self.fail_start {
            return Err(Error::Timeout);
        }
        let mut names = Networks::default();
        names.add(b"demo").unwrap();
        Ok(names)
    }
    fn start(&mut self, _: &str, _: &str, _: &Budget<'_>) -> Result<()> {
        let (a, b, c) = TRACE.get();
        TRACE.set((a + 1, b, c));
        if self.fail_start {
            Err(Error::Timeout)
        } else {
            Ok(())
        }
    }
    fn close(&mut self) -> Result<()> {
        let (a, b, c) = TRACE.get();
        TRACE.set((a, b, c + 1));
        if self.fail_stop || STOP_FAILURE.get() {
            Err(Error::Offline)
        } else {
            Ok(())
        }
    }
}

pub(super) fn exclusive<T>(operation: impl FnOnce(&mut dyn Station) -> Result<T>) -> Result<T> {
    operation(&mut Mock::default())
}

pub(super) fn address(host: &str, budget: &Budget<'_>) -> Result<std::net::Ipv4Addr> {
    budget.check()?;
    ADDRESSES.set(ADDRESSES.get() + 1);
    if host == "missing.example" {
        return Err(Error::Offline);
    }
    Ok(std::net::Ipv4Addr::new(192, 0, 2, 1))
}

pub(super) fn run<T>(
    ssid: &str,
    password: &str,
    budget: &Budget<'_>,
    operation: impl FnOnce() -> Result<T>,
) -> Result<T> {
    with_station(&mut Mock::default(), ssid, password, budget, operation)
}

fn tide_reply() -> String {
    let body = r#"{"document":"cb7cb42d05988b4a87504f2163a6af36","percentage":0.0,"progress":"/body[1]/DocFragment[3]/body[1]/h1[1]/text()[1].0"}"#;
    format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

fn demo_get(sent: &[u8], host: &str) -> bool {
    [("fixture","/api/v1/koreader","application/json"),
     ("standard","","application/vnd.koreader.v1+json")].iter().any(|(user,prefix,accept)| {
        ["",":443"].iter().any(|port|sent==format!("GET {prefix}/syncs/progress/cb7cb42d05988b4a87504f2163a6af36 HTTP/1.1\r\nHost: {host}{port}\r\nAccept: {accept}\r\nX-Auth-User: {user}\r\nX-Auth-Key: ca65c9472573cc381b190e5764039326\r\nConnection: close\r\n\r\n").as_bytes())
     })
}

pub(super) fn send(
    target: &mut Target<'_, '_>,
    address: std::net::Ipv4Addr,
    budget: &Budget<'_>,
) -> Result<Response> {
    struct Connection;
    impl Drop for Connection {
        fn drop(&mut self) {
            SOCKETS_CLOSED.set(SOCKETS_CLOSED.get() + 1);
        }
    }
    let _socket = Connection;
    assert_eq!(address.octets(), [192, 0, 2, 1]);
    let (a, b, c) = TRACE.get();
    TRACE.set((a, b + 1, c));
    if target.host == "reader.example" && target.port == 9443 {
        return put::station(target, budget, b);
    }
    // The board workflow test runs the actual comparison worker and sends
    // the bundled Tide Clock fingerprint through the same HTTP encoder.
    if target.host == "reader.example" && target.port == 443 {
        if let Payload::Progress(progress) = &target.request {
            assert_eq!(progress.document, "cb7cb42d05988b4a87504f2163a6af36");
            assert_eq!(progress.key, "ca65c9472573cc381b190e5764039326");
        }
        return http::exchange(&mut server::Local::default(), target, budget);
    }
    assert_eq!((target.host, target.port), ("reader.example", 8443));
    let mut stream = Fixture::new(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
    let response = http::exchange(&mut stream, target, budget)?;
    assert_eq!(stream.sent, format!("GET /api/v1/koreader/syncs/progress/{DOC} HTTP/1.1\r\nHost: reader.example:8443\r\nAccept: application/json\r\nX-Auth-User: fixture\r\nX-Auth-Key: {KEY}\r\nConnection: close\r\n\r\n").as_bytes());
    Ok(response)
}

struct Fixture<'a> {
    sent: Vec<u8>,
    reply: &'a [u8],
}

impl<'a> Fixture<'a> {
    fn new(reply: &'a [u8]) -> Self {
        Self {
            sent: Vec::new(),
            reply,
        }
    }
}

impl http::Stream for Fixture<'_> {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        let n = bytes.len().min(11);
        self.sent.extend_from_slice(&bytes[..n]);
        Ok(n)
    }
    fn read(&mut self, bytes: &mut [u8]) -> Result<usize> {
        let n = self.reply.len().min(7).min(bytes.len());
        bytes[..n].copy_from_slice(&self.reply[..n]);
        self.reply = &self.reply[n..];
        Ok(n)
    }
}

fn exchange(bytes: &[u8]) -> Result<Response> {
    http::exchange(
        &mut Fixture::new(bytes),
        &mut target(ORIGIN, &request()).unwrap(),
        &Budget::new(&|| false),
    )
}

#[test]
fn station_only_check_never_opens_transport() {
    TRACE.set((0, 0, 0));
    for (ssid, password) in [
        ("", "password"),
        ("a\0b", "password"),
        ("test", "short"),
        ("test", "password\0"),
    ] {
        assert_eq!(check_wifi(ssid, password, &|| false), Err(Error::Offline));
    }
    assert_eq!(
        check_wifi("test", "password", &|| true),
        Err(Error::Cancelled)
    );
    assert_eq!(TRACE.get(), (0, 0, 0));
    check_wifi("test", "password", &|| false).unwrap();
    assert_eq!(TRACE.get(), (1, 0, 1));
    let cancelled = || TRACE.get().0 == 2;
    assert_eq!(
        check_wifi("test", "password", &cancelled),
        Err(Error::Cancelled)
    );
    assert_eq!(TRACE.get(), (2, 0, 2));
}

#[test]
fn station_stops_after_partial_start_failed_get_and_cancel() {
    TRACE.set((0, 0, 0));
    let budget = Budget::new(&|| false);
    for (fail_start, fail_stop, expected) in [
        (true, false, Error::Timeout),
        (false, false, Error::TooLarge),
        (false, true, Error::Offline),
    ] {
        let result: Result<()> = with_station(
            &mut Mock {
                fail_start,
                fail_stop,
            },
            "test",
            "password",
            &budget,
            || {
                assert!(!fail_start);
                Err(Error::TooLarge)
            },
        );
        assert_eq!(result, Err(expected));
    }
    let cancel = Cell::new(false);
    let cancelled = || cancel.get();
    let budget = Budget::new(&cancelled);
    let result = run("test", "password", &budget, || {
        cancel.set(true);
        Ok(())
    });
    assert_eq!(result, Err(Error::Cancelled));
    assert_eq!(TRACE.get(), (4, 0, 4));
}

#[test]
fn only_exact_bookorbit_get_can_start_station() {
    TRACE.set((0, 0, 0));
    for bad in [
        "http://reader.example",
        "https://a@reader.example",
        "https://reader.example/api",
        "https://reader.example#",
        "https://reader.example?",
        "https://reader.example:0",
        "https://a.b:65536",
        "https://127.0.0.1",
        "https://a.b//",
        "https://a..b",
        "https://a.b\r\nHost: evil.example",
        "https://-a.b",
        "https://a%2eb.example",
    ] {
        assert!(fetch("test", "password", bad, request(), &Budget::new(&|| false)).is_err());
    }
    for n in 0..10 {
        let mut req = request();
        match n {
            0 => req.method = "PUT",
            1 => req.url.push_str("?x"),
            2 => req.url = req.url.replace(":1/", ":2/"),
            3 => req.url = req.url.replace(DOC, &DOC.to_uppercase()),
            4 => req.body.push(0),
            5 => req.headers[1].1.push_str("\r\nInjected: value"),
            6 => req.headers.push(("host".into(), "other".into())),
            7 => req.headers[2].1.clear(),
            8 => req.url = req.url.replace("127.0.0.1", "localhost"),
            _ => req.url = req.url.replace("progress", "progress/.."),
        }
        assert!(fetch("test", "password", ORIGIN, req, &Budget::new(&|| false)).is_err());
    }
    assert!(!valid_clock(UNIX_EPOCH));
    assert!(valid_clock(UNIX_EPOCH + Duration::from_secs(1_800_000_000)));
    assert_eq!(TRACE.get(), (0, 0, 0));
    let response = fetch(
        "test",
        "password",
        ORIGIN,
        request(),
        &Budget::new(&|| false),
    )
    .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body, b"{}");
    assert_eq!(TRACE.get(), (1, 1, 1));
}

#[test]
fn strict_framing_and_wire_limits() {
    let response = exchange(
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\n{\r\n1\r\n}\r\n0\r\n\r\n",
    )
    .unwrap();
    assert_eq!(response.body, b"{}");
    for bad in [
        "302 Found\r\nLocation: https://evil.example\r\nContent-Length: 0\r\n\r\n",
        "200 OK\r\nContent-Length: 3\r\n\r\n{}",
        "200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
        "200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 2\r\n\r\n{}",
        "200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n",
        "200 OK\r\n\r\n{}",
        "200 OK\r\nContent-Length: 2\r\nContent-Encoding: gzip\r\n\r\n{}",
    ] {
        assert_eq!(
            exchange(format!("HTTP/1.1 {bad}").as_bytes()).err(),
            Some(Error::Offline)
        );
    }
    for large in [
        "Content-Length: 16385\r\n\r\n".to_owned(),
        "Transfer-Encoding: chunked\r\n\r\n4001\r\n".to_owned(),
        "X: a\r\n".repeat(65),
        format!("X: {}", "a".repeat(8192)),
    ] {
        assert_eq!(
            exchange(format!("HTTP/1.1 200 OK\r\n{large}").as_bytes()).err(),
            Some(Error::TooLarge)
        );
    }
    let exact = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: 16384\r\n\r\n{}",
        "a".repeat(16384)
    );
    assert_eq!(exchange(exact.as_bytes()).unwrap().body.len(), 16384);
}

#[test]
fn deadline_and_cancellation_stop_the_stream() {
    let req = request();
    let mut target = target(ORIGIN, &req).unwrap();
    let mut stream = Fixture::new(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
    let old = Budget::new(&|| false);
    old.deadline.set(Instant::now());
    assert_eq!(
        http::exchange(&mut stream, &mut target, &old).err(),
        Some(Error::Timeout)
    );
    assert!(stream.sent.is_empty());
    let checks = Cell::new(0);
    let cancelled = || {
        checks.set(checks.get() + 1);
        checks.get() > 22
    };
    let budget = Budget::new(&cancelled);
    assert_eq!(
        http::exchange(&mut stream, &mut target, &budget).err(),
        Some(Error::Cancelled)
    );
    assert!(!stream.sent.is_empty());
    assert!(!stream.reply.is_empty());
}

pub(super) fn scan(budget: &Budget<'_>) -> Result<Networks> {
    with_scanner(&mut Mock::default(), budget)
}

#[test]
fn scans_close_without_association_even_on_timeout_or_cancellation() {
    for (fail_start, fail_stop, cancel) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        TRACE.set((0, 0, 0));
        let mut radio = Mock {
            fail_start,
            fail_stop,
        };
        let result = with_scanner(&mut radio, &Budget::new(&|| cancel && TRACE.get().1 > 0));
        assert_eq!(result.is_ok(), !(fail_start || fail_stop || cancel));
        assert_eq!(TRACE.get(), (0, 1, 1));
    }
}
