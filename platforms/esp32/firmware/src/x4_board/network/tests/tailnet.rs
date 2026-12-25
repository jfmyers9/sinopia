//! Synthetic post-TLS streams. TRACE counts station, ordinary GET and
//! station teardown calls. No DNS, network or TLS implementation runs here.
use super::*;
use crate::x4_board::network::tunnel::{Pin, Provider};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::rc::Rc;

const HOST: &str = "Books.fixture.ts.net";
const BASE: &str = "https://Books.fixture.ts.net:8443";
const IP: Ipv4Addr = Ipv4Addr::new(100, 64, 12, 34);
const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";

fn pin() -> Pin<'static> {
    Pin {
        origin: BASE,
        address: IP,
        expires: SystemTime::now() + Duration::from_secs(90),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Direct,
    Relay,
    SetupFailure,
    BadCert,
    WrongName,
    WrongAddress,
    WrongPort,
    CancelSetup,
    CancelRead,
    ExpireOnWrite,
    CloseFailure,
}

struct Tunnel {
    mode: Mode,
    wire: Fixture<'static>,
    cancel: Rc<Cell<bool>>,
    opens: usize,
    closes: usize,
}

impl Tunnel {
    fn new(mode: Mode) -> Self {
        TRACE.set((0, 0, 0));
        Self {
            mode,
            wire: Fixture::new(OK),
            cancel: Rc::default(),
            opens: 0,
            closes: 0,
        }
    }

    fn get(&mut self, pin: Pin<'_>, origin: &str, req: Request) -> Result<Response> {
        let cancel = self.cancel.clone();
        pin.fetch(
            self,
            "private-network",
            "wifi-only",
            origin,
            req,
            &Budget::new(&|| cancel.get()),
        )
    }

    fn finished(&self) {
        assert_eq!((self.opens, self.closes), (1, 1));
        assert_eq!(TRACE.get(), (1, 0, 1));
    }
}

impl Provider for Tunnel {
    fn connect(&mut self, peer: SocketAddrV4, name: &str, budget: &Budget<'_>) -> Result<()> {
        budget.check()?;
        self.opens += 1;
        assert_eq!(TRACE.get(), (1, 0, 0));
        assert_eq!(peer, SocketAddrV4::new(IP, 8443));
        assert_eq!(name, HOST);
        assert!(self.wire.sent.is_empty());
        match self.mode {
            Mode::SetupFailure => return Err(Error::Timeout),
            Mode::CancelSetup => self.cancel.set(true),
            _ => (),
        }
        Ok(())
    }

    fn verified_peer(&self) -> Option<(SocketAddrV4, &str)> {
        let mut peer = SocketAddrV4::new(IP, 8443);
        match self.mode {
            Mode::BadCert => return None,
            Mode::WrongName => return Some((peer, "other.fixture.ts.net")),
            Mode::WrongAddress => peer.set_ip(Ipv4Addr::new(100, 64, 12, 35)),
            Mode::WrongPort => peer.set_port(443),
            Mode::ExpireOnWrite if !self.wire.sent.is_empty() => return None,
            _ => (),
        }
        Some((peer, HOST))
    }

    fn close(&mut self) -> Result<()> {
        assert_eq!(TRACE.get(), (1, 0, 0)); // tunnel closes before station
        self.closes += 1;
        if self.mode == Mode::CloseFailure {
            Err(Error::Offline)
        } else {
            Ok(())
        }
    }
}

impl http::Stream for Tunnel {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        if self.mode == Mode::Relay {
            self.wire.write(&bytes[..1])
        } else {
            self.wire.write(bytes)
        }
    }

    fn read(&mut self, bytes: &mut [u8]) -> Result<usize> {
        if self.mode == Mode::CancelRead {
            self.cancel.set(true);
        }
        if self.mode == Mode::Relay {
            self.wire.read(&mut bytes[..1])
        } else {
            self.wire.read(bytes)
        }
    }
}

impl sinopia_kosync::Sender for &mut Tunnel {
    fn send(&mut self, req: Request) -> Result<Response> {
        self.get(pin(), BASE, req)
    }
}

#[test]
fn direct_and_relay_keep_tls_and_http_authority_on_the_pinned_peer() {
    let book = include_bytes!("../../../../../../../examples/the-tide-clock.epub");
    let position = sinopia_core::ReadingPosition {
        chapter: Some(0),
        byte_offset: 54,
    };
    for mode in [Mode::Direct, Mode::Relay] {
        let mut tunnel = Tunnel::new(mode);
        let comparison = sinopia_kosync::compare_at(
            &mut tunnel,
            &mut std::io::Cursor::new(book.as_slice()),
            position,
            "fixture",
            "fixture-pass",
        );
        assert_eq!(comparison, Ok(sinopia_kosync::Comparison::Missing));
        let sent = std::str::from_utf8(&tunnel.wire.sent).unwrap();
        assert!(sent.starts_with(&format!(
            "GET /api/v1/koreader/syncs/progress/cb7cb42d05988b4a87504f2163a6af36 HTTP/1.1\r\nHost: {HOST}:8443\r\n"
        )));
        assert!(sent.contains("X-Auth-User: fixture\r\n"));
        assert!(sent.contains("X-Auth-Key: ca65c9472573cc381b190e5764039326\r\n"));
        assert!(!sent.contains("fixture-pass"));
        assert!(!sent.contains("wifi-only") && !sent.contains("private-network"));
        assert!(!sent.contains("127.0.0.1") && !sent.contains("100.64."));
        tunnel.finished();
    }
}

#[test]
fn invalid_or_expired_pins_and_unscoped_requests_never_start_wifi() {
    let mut tunnel = Tunnel::new(Mode::Direct);
    for origin in [
        "https://other.fixture.ts.net:8443",
        "https://books.fixture.ts.net",
        "https://user@books.fixture.ts.net:8443",
        "http://books.fixture.ts.net:8443",
        "https://books.fixture.ts.net:8443/path",
    ] {
        assert!(tunnel.get(pin(), origin, request()).is_err());
    }
    for origin in [
        "https://reader.example",
        "https://a.ts.net",
        "https://a.b.c.ts.net",
        "https://a.b.ts.net.example",
        "https://xn--abc.b.ts.net",
        "https://a.XN--abc.ts.net",
    ] {
        assert!(
            tunnel
                .get(Pin { origin, ..pin() }, origin, request())
                .is_err()
        );
    }
    for address in [
        Ipv4Addr::new(100, 63, 255, 255),
        Ipv4Addr::new(100, 128, 0, 0),
        Ipv4Addr::LOCALHOST,
        Ipv4Addr::new(192, 168, 1, 1),
    ] {
        assert!(
            tunnel
                .get(Pin { address, ..pin() }, BASE, request())
                .is_err()
        );
    }
    assert!(
        tunnel
            .get(
                Pin {
                    expires: UNIX_EPOCH,
                    ..pin()
                },
                BASE,
                request()
            )
            .is_err()
    );
    let mut req = request();
    req.method = "PUT";
    assert!(tunnel.get(pin(), BASE, req).is_err());
    let mut req = request();
    req.headers.push(("authorization".into(), "catalog".into()));
    assert!(tunnel.get(pin(), BASE, req).is_err());
    assert_eq!(TRACE.get(), (0, 0, 0));
    assert_eq!((tunnel.opens, tunnel.closes), (0, 0));
}

#[test]
fn no_ordinary_dns_path_for_tailnet_names() {
    TRACE.set((0, 0, 0));
    for origin in [
        BASE,
        "https://reader",
        "https://Books:8443",
        "https://100.64.0.1",
        "https://ts.net",
        "https://a.b.TS.NeT/",
        "https://a.ts.net:443",
    ] {
        assert_eq!(
            fetch(
                "test",
                "password",
                origin,
                request(),
                &Budget::new(&|| false)
            )
            .err(),
            Some(Error::Offline)
        );
    }
    assert_eq!(TRACE.get(), (0, 0, 0));
    assert_eq!(ADDRESSES.get(), 0);
    #[cfg(feature = "x4-tailnet")]
    native::assert_unused();
}

#[test]
fn direct_dns_failure_never_starts_enrollment() {
    assert_eq!(
        fetch(
            "test",
            "password",
            "https://missing.example",
            request(),
            &Budget::new(&|| false)
        )
        .err(),
        Some(Error::Offline)
    );
    assert_eq!(TRACE.get(), (1, 0, 1));
    assert_eq!(ADDRESSES.get(), 1);
    #[cfg(feature = "x4-tailnet")]
    native::assert_unused();
}

#[test]
fn failures_close_partial_tunnels_without_retries_or_credential_fallback() {
    for mode in [
        Mode::SetupFailure,
        Mode::BadCert,
        Mode::WrongName,
        Mode::WrongAddress,
        Mode::WrongPort,
        Mode::CancelSetup,
        Mode::CancelRead,
        Mode::ExpireOnWrite,
        Mode::CloseFailure,
    ] {
        let mut tunnel = Tunnel::new(mode);
        let expected = match mode {
            Mode::CancelSetup | Mode::CancelRead => Error::Cancelled,
            Mode::SetupFailure => Error::Timeout,
            _ => Error::Offline,
        };
        assert_eq!(tunnel.get(pin(), BASE, request()).err(), Some(expected));
        match mode {
            Mode::CancelRead | Mode::CloseFailure => (),
            Mode::ExpireOnWrite => assert_eq!(tunnel.wire.sent.len(), 11),
            _ => assert!(tunnel.wire.sent.is_empty()),
        }
        tunnel.finished();
    }
}

#[test]
fn interrupted_oversize_and_redirected_replies_cannot_escape_the_tunnel() {
    for reply in [
        b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n{}".as_slice(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 16385\r\n\r\n",
        b"HTTP/1.1 302 Found\r\nLocation: https://other.example\r\nContent-Length: 0\r\n\r\n",
    ] {
        let mut tunnel = Tunnel::new(Mode::Relay);
        tunnel.wire.reply = reply;
        assert!(tunnel.get(pin(), BASE, request()).is_err());
        tunnel.finished();
    }
}
