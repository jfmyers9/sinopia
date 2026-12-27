//! Link synthetic C ABI symbols into the host binary. No sockets, radio,
//! TLS libraries or MicroLink tasks. Each test owns a thread-local script.
use super::*;
use crate::x4_board::network::{
    native::{APPROVAL, Native},
    tunnel::Provider,
};
use std::{
    cell::RefCell,
    ffi::{CStr, c_char, c_int, c_void},
    net::Ipv4Addr,
    ptr,
};

const ORIGIN: &str = "https://Books.fixture.ts.net:8443";
const DEMO: Ipv4Addr = Ipv4Addr::new(100, 98, 76, 54);
const PEER: Ipv4Addr = Ipv4Addr::new(100, 64, 12, 34);
const LOGIN: &str = "https://login.tailscale.com/a/synthetic-1";
const REPLY: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";

#[derive(Default, Clone, Copy, PartialEq)]
enum Fault {
    #[default]
    None,
    Recalled,
    Certificate,
    Secure,
    Open,
    Denied,
    Missing,
    WrongName,
    InjectPort,
    ChangedIp,
    ChangedName,
    Disconnect,
    Connect,
    Unverified,
    Expired,
    Close,
    Invalid(&'static [u8]),
}

#[derive(Default)]
struct Script {
    fault: Fault,
    opened: Vec<u32>,
    pinned_name: bool,
    polls: usize,
    connected: Vec<(u32, u16, Vec<u8>)>,
    active: bool,
    handshakes: usize,
    disconnects: usize,
    writes: usize,
    sent: Vec<u8>,
    reads: usize,
    reply: Vec<u8>,
    received: usize,
    closed: Vec<(usize, usize, usize)>,
}

thread_local! {
    static OPENS: Cell<usize> = const { Cell::new(0) };
    static SCRIPT: RefCell<Script> = RefCell::default();
}

fn setup(fault: Fault) {
    TRACE.set((0, 0, 0));
    SCRIPT.replace(Script {
        fault,
        ..Script::default()
    });
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sinopia_ml_open(name: *const c_char) -> *mut c_void {
    OPENS.set(OPENS.get() + 1);
    // SAFETY: NUL-terminated query from Native::resolve.
    let query = unsafe { CStr::from_ptr(name) }.to_bytes();
    let peer = match query {
        b"" => 0,
        b"reader" | b"reader.fixture.ts.net" => u32::from(DEMO),
        b"Books.fixture.ts.net" | b"Books" => u32::from(PEER),
        _ => return ptr::null_mut(),
    };
    SCRIPT.with_borrow_mut(|s| {
        if peer == u32::from(DEMO) {
            // Daily review uses a fresh worker thread and the bundled EPUB.
            *s = Script {
                pinned_name: query == b"reader.fixture.ts.net",
                ..Script::default()
            };
        } else if peer == u32::from(PEER) || peer == 0 {
            if s.reply.is_empty() {
                s.reply = REPLY.to_vec();
            }
        } else {
            return ptr::null_mut();
        }
        s.opened.push(peer);
        if s.fault == Fault::Open {
            ptr::null_mut()
        } else {
            ptr::dangling_mut()
        }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sinopia_ml_poll(_: *mut c_void, url: *mut c_char, cap: usize) -> c_int {
    SCRIPT.with_borrow_mut(|s| {
        s.polls += 1;
        if s.fault == Fault::Recalled {
            return 2;
        }
        let bytes: &[u8] = if s.opened == [u32::from(DEMO)] {
            if s.polls > 6 {
                return 2;
            }
            b"https://login.tailscale.com/a/demo\0"
        } else {
            match (s.fault, s.polls) {
                (Fault::Invalid(b), _) => b,
                (_, 1) => return 0,
                (_, 2 | 3) => b"https://login.tailscale.com/a/synthetic-1\0",
                (Fault::Denied, _) => return -1,
                _ => return 2,
            }
        };
        if bytes.len() > cap {
            return -1;
        }
        // SAFETY: Poll supplies cap writable bytes, distinct from the script.
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), url.cast(), bytes.len()) };
        1
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sinopia_ml_resolve(_: *mut c_void, out: *mut c_char, cap: usize) -> u32 {
    SCRIPT.with_borrow(|s| {
        let ip = s.opened[0];
        let name: &[u8] = match s.fault {
            Fault::Missing => return 0,
            Fault::WrongName => b"other.fixture.ts.net\0",
            Fault::ChangedName => b"Books.other.ts.net\0",
            Fault::InjectPort => b"Books.fixture.ts.net:9443\0",
            _ if ip == u32::from(DEMO) => b"reader.fixture.ts.net\0",
            _ => b"Books.fixture.ts.net\0",
        };
        assert!(name.len() <= cap);
        // SAFETY: Checked against the exclusive output capacity.
        unsafe { ptr::copy_nonoverlapping(name.as_ptr(), out.cast(), name.len()) };
        if s.fault == Fault::ChangedIp {
            ip + 1
        } else {
            ip
        }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sinopia_ml_connect(
    _: *mut c_void,
    address: u32,
    port: u16,
    name: *const c_char,
) -> c_int {
    // SAFETY: The provider supplies a NUL-terminated name for this call.
    let name = unsafe { CStr::from_ptr(name) }.to_bytes().to_owned();
    SCRIPT.with_borrow_mut(|s| {
        if !s.active {
            s.active = true;
            s.handshakes += 1;
            s.sent.clear();
            s.reads = 0;
            s.writes = 0;
            s.received = 0;
        }
        if s.opened == [u32::from(DEMO)] {
            return if address == u32::from(DEMO) && port == 443 && name == b"reader.fixture.ts.net"
            {
                1
            } else {
                -1
            };
        }
        s.connected.push((address, port, name));
        if s.fault == Fault::Certificate {
            return -3;
        }
        if s.fault == Fault::Secure {
            return -2;
        }
        if s.fault == Fault::Connect {
            -1
        } else {
            i32::from(s.connected.len() > 1)
        }
    })
}

#[unsafe(no_mangle)]
extern "C" fn sinopia_ml_verified(_: *mut c_void) -> c_int {
    SCRIPT.with_borrow(|s| {
        i32::from(
            s.active
                && s.fault != Fault::Unverified
                && !(s.fault == Fault::Expired && s.writes != 0),
        )
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sinopia_ml_write(_: *mut c_void, bytes: *const u8, len: usize) -> c_int {
    SCRIPT.with_borrow_mut(|s| {
        s.writes += 1;
        if s.writes == 1 && s.opened != [u32::from(DEMO)] {
            return 0;
        }
        let n = len.min(13);
        // SAFETY: The provider supplies len readable bytes for this call.
        s.sent
            .extend_from_slice(unsafe { std::slice::from_raw_parts(bytes, n) });
        n as c_int
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sinopia_ml_read(_: *mut c_void, bytes: *mut u8, len: usize) -> c_int {
    SCRIPT.with_borrow_mut(|s| {
        s.reads += 1;
        if s.reads == 1 {
            if s.opened != [u32::from(DEMO)] {
                return 0;
            }
            s.reply = server::serve(&s.sent, "reader.fixture.ts.net");
        }
        let remaining = &s.reply[s.received..];
        let n = len.min(remaining.len()).min(7);
        if n == 0 {
            return -1;
        }
        // SAFETY: The provider supplies len writable bytes distinct from the script.
        unsafe { ptr::copy_nonoverlapping(remaining.as_ptr(), bytes, n) };
        s.received += n;
        n as c_int
    })
}

#[unsafe(no_mangle)]
extern "C" fn sinopia_ml_disconnect(_: *mut c_void) -> c_int {
    SCRIPT.with_borrow_mut(|s| {
        if !std::mem::take(&mut s.active) {
            return -1;
        }
        s.disconnects += 1;
        if s.fault == Fault::Disconnect { -1 } else { 0 }
    })
}

#[unsafe(no_mangle)]
extern "C" fn sinopia_ml_close(_: *mut c_void) -> c_int {
    SCRIPT.with_borrow_mut(|s| {
        s.closed.push(TRACE.get());
        if s.fault == Fault::Close { -1 } else { 0 }
    })
}

fn run(cancel: &dyn Fn() -> bool, login: &dyn Fn(&str)) -> Result<Response> {
    fetch_tailnet(
        "test",
        "wifi-only",
        ORIGIN,
        request(),
        &Budget::new(cancel),
        login,
    )
    .map(|(response, _)| response)
}

pub(super) fn assert_unused() {
    assert_eq!(OPENS.get(), 0);
    SCRIPT.with_borrow(|s| assert!(s.polls == 0 && s.handshakes == 0 && s.closed.is_empty()));
}

pub(super) fn assert_demo_released(exchanges: usize) {
    assert_eq!(OPENS.get(), 1);
    SCRIPT.with_borrow(|s| {
        // Review expands the short name. Confirmation must only use the full name.
        assert_eq!(s.pinned_name, exchanges == 3);
        assert_eq!(s.opened, [u32::from(DEMO)]);
        assert_eq!(s.closed, [(1, 0, 0)]);
        assert_eq!(s.handshakes, exchanges);
        assert_eq!(s.disconnects, exchanges);
        assert!(!s.active);
    });
}

fn released() {
    assert_eq!(ADDRESSES.get(), 0);
    assert_eq!(TRACE.get(), (1, 0, 1));
    SCRIPT.with_borrow(|s| {
        assert_eq!(s.opened, [0x64400c22]);
        if s.fault == Fault::Open {
            assert!(s.closed.is_empty());
        } else {
            assert_eq!(s.closed, [(1, 0, 0)]);
        }
    });
}

#[test]
fn approve_once_then_poll_verified_tls_for_one_get() {
    setup(Fault::None);
    let shown = RefCell::new(Vec::new());
    let reply = run(&|| false, &|url| {
        SCRIPT.with_borrow(|s| assert!(s.connected.is_empty() && s.sent.is_empty()));
        shown.borrow_mut().push(url.to_owned());
    })
    .unwrap();
    assert_eq!(shown.into_inner(), [LOGIN, ""]);
    assert_eq!(reply.body, b"{}");
    SCRIPT.with_borrow(|s| {
        assert_eq!(s.connected, vec![(0x64400c22, 8443, b"Books.fixture.ts.net".to_vec()); 2]);
        let bytes = std::str::from_utf8(&s.sent).unwrap();
        assert!(bytes.starts_with(&format!("GET /api/v1/koreader/syncs/progress/{DOC} HTTP/1.1\r\nHost: Books.fixture.ts.net:8443\r\n")));
        assert_eq!(bytes.matches("X-Auth-Key: ").count(), 1);
        assert!(!bytes.contains("wifi-only") && !bytes.contains("synthetic-1"));
    });
    released();
}

#[test]
fn cancellation_during_pending_native_operations_stops_and_clears() {
    for step in 0..4 {
        setup(Fault::None);
        let shown = RefCell::new(Vec::new());
        let cancel = || {
            SCRIPT.with_borrow(|s| {
                [
                    s.polls >= 3,
                    !s.connected.is_empty(),
                    s.writes > 0,
                    s.reads > 0,
                ][step]
            })
        };
        assert_eq!(
            run(&cancel, &|url| shown.borrow_mut().push(url.to_owned())).err(),
            Some(Error::Cancelled)
        );
        assert_eq!(shown.into_inner(), [LOGIN, ""]);
        SCRIPT.with_borrow(|s| {
            if step < 3 {
                assert!(s.sent.is_empty());
            }
            if step == 0 {
                assert!(s.connected.is_empty());
            }
        });
        released();
    }
}

#[test]
fn approval_timeout_uses_a_separate_budget_and_clears_the_screen() {
    setup(Fault::None);
    let budget = Budget::new(&|| false);
    let shown = RefCell::new(Vec::new());
    let login = |url: &str| {
        shown.borrow_mut().push(url.to_owned());
        if !url.is_empty() {
            assert!(budget.deadline.get() > Instant::now() + APPROVAL - Duration::from_secs(1));
            budget.deadline.set(Instant::now());
        }
    };
    let result = backend::run("test", "password", &budget, || {
        let mut provider = Native::new(&budget, &login);
        let mut out = [0; 254];
        let result = provider
            .resolve("Books.fixture.ts.net", &mut out)
            .map(|_| ());
        provider.close()?;
        result
    });
    assert_eq!(result.err(), Some(Error::Timeout));
    assert_eq!(shown.into_inner(), [LOGIN, ""]);
    released();
}

#[test]
fn fail_closed_on_open_denial_handshake_expiry_or_stop_timeout() {
    for fault in [
        Fault::Open,
        Fault::Denied,
        Fault::Missing,
        Fault::WrongName,
        Fault::Connect,
        Fault::Unverified,
        Fault::Expired,
        Fault::Close,
    ] {
        setup(fault);
        let shown = RefCell::new(Vec::new());
        assert_eq!(
            run(&|| false, &|url| shown.borrow_mut().push(url.to_owned())).err(),
            Some(Error::Offline)
        );
        if fault == Fault::Open {
            assert!(shown.borrow().is_empty());
        } else {
            assert_eq!(shown.into_inner(), [LOGIN, ""]);
        }
        SCRIPT.with_borrow(|s| {
            if fault != Fault::Close {
                assert!(s.sent.is_empty());
            }
            if fault == Fault::Expired {
                assert_eq!(s.writes, 1);
            }
        });
        released();
    }
}

#[test]
fn refuse_untrusted_or_malformed_approval_urls_before_display() {
    for bytes in [
        b"http://login.tailscale.com/a/test\0".as_slice(),
        b"https://login.tailscale.com.example/a/test\0",
        b"https://login.tailscale.com@other.example/a/test\0",
        b"https://login.tailscale.com/a/\0",
        b"https://login.tailscale.com/a/../test\0",
        b"https://login.tailscale.com/a/test?redirect=bad\0",
        b"https://login.tailscale.com/a/test\n\0",
        b"https://login.tailscale.com/a/test",
        b"https://login.tailscale.com/a/\xff\0",
    ] {
        setup(Fault::Invalid(bytes));
        assert_eq!(
            run(&|| false, &|_| panic!("unexpected login")).err(),
            Some(Error::Offline)
        );
        SCRIPT.with_borrow(|s| assert!(s.connected.is_empty() && s.sent.is_empty()));
        released();
    }
}

#[test]
fn demo_worker_compares_the_real_saved_passage() {
    struct Demo(RefCell<Vec<String>>);
    impl sinopia_kosync::Sender for &Demo {
        fn send(&mut self, req: Request) -> Result<Response> {
            fetch_tailnet(
                "demo",
                "password",
                "https://reader.fixture.ts.net",
                req,
                &Budget::new(&|| false),
                &|url| self.0.borrow_mut().push(url.to_owned()),
            )
            .map(|(response, _)| response)
        }
    }
    let demo = Demo(RefCell::default());
    let book = include_bytes!("../../../../../../../examples/the-tide-clock.epub");
    let position = sinopia_core::ReadingPosition {
        chapter: Some(0),
        byte_offset: 54,
    };
    let comparison = sinopia_kosync::compare_at(
        &demo,
        &mut std::io::Cursor::new(book.as_slice()),
        position,
        "fixture",
        "fixture-pass",
    );
    assert_eq!(
        demo.0.into_inner(),
        ["https://login.tailscale.com/a/demo", ""]
    );
    assert_eq!(comparison, Ok(sinopia_kosync::Comparison::Ahead));
}

#[test]
fn short_label_keeps_port_and_only_the_expanded_name_reaches_tls_and_http() {
    setup(Fault::None);
    let budget = Budget::new(&|| false);
    for bad in [
        "https://192.168.1.1",
        "https://0x7f000001",
        "https://books.lan",
        "https://books.invalid.ts.net.example",
        "https://books:0",
    ] {
        assert!(fetch_tailnet("test", "password", bad, request(), &budget, &|_| panic!()).is_err());
    }
    assert_eq!(TRACE.get(), (0, 0, 0));
    fetch_tailnet(
        "test",
        "password",
        "https://Books:8443",
        request(),
        &budget,
        &|_| {},
    )
    .unwrap();
    SCRIPT.with_borrow(|s| {
        assert_eq!(
            s.connected,
            vec![(0x64400c22, 8443, b"Books.fixture.ts.net".to_vec()); 2]
        );
        assert!(
            std::str::from_utf8(&s.sent)
                .unwrap()
                .contains("\r\nHost: Books.fixture.ts.net:8443\r\n")
        );
    });
    released();
}

#[unsafe(no_mangle)]
extern "C" fn sinopia_ml_forget() -> c_int {
    0
}

#[unsafe(no_mangle)]
extern "C" fn sinopia_ml_storage_failed() -> c_int {
    0
}

#[test]
fn existing_identity_still_requires_a_live_map_and_verified_get() {
    setup(Fault::Recalled);
    let reply = run(&|| false, &|_| panic!("unexpected approval prompt")).unwrap();
    assert_eq!(reply.body, b"{}");
    SCRIPT.with_borrow(|s| {
        assert_eq!(s.polls, 1);
        assert!(!s.connected.is_empty() && !s.sent.is_empty());
    });
    released();
}

#[test]
fn distinguish_tunnel_failures_without_sending_unverified_requests() {
    use sinopia_esp32::x4::daily::Outcome;
    for (fault, expected) in [
        (Fault::Denied, Outcome::TailnetLogin),
        (Fault::Connect, Outcome::Tunnel),
        (Fault::Certificate, Outcome::Certificate),
        (Fault::Secure, Outcome::SecureConnection),
        (Fault::Unverified, Outcome::Transfer),
        (Fault::Close, Outcome::Disconnect),
    ] {
        setup(fault);
        let budget = Budget::new(&|| false);
        let response = fetch_tailnet("test", "wifi-only", ORIGIN, request(), &budget, &|_| {});
        assert!(response.is_err());
        assert!(budget.stage.get() == Stage::Tailnet(expected));
        SCRIPT.with_borrow(|s| assert!(fault == Fault::Close || s.sent.is_empty()));
        released();
    }
}

#[test]
fn both_providers_publish_and_verify_through_fresh_pinned_connections() {
    use sinopia_kosync::Service;
    for service in [Service::KoSync, Service::BookOrbit] {
        put::publish(service, |req, step| {
            setup(Fault::Recalled);
            SCRIPT.with_borrow_mut(|s| s.reply = put::reply(step).into_bytes());
            let expected = req.body.clone();
            let result = fetch_tailnet(
                "test",
                "password",
                "https://Books:8443",
                req,
                &Budget::new(&|| false),
                &|_| panic!("unexpected login"),
            );
            released();
            SCRIPT.with_borrow(|s| {
                assert_eq!(
                    s.connected,
                    vec![(0x64400c22, 8443, b"Books.fixture.ts.net".to_vec()); 2]
                );
                put::check(&s.sent, "Books.fixture.ts.net:8443", service, &expected);
            });
            result.map(|(response, _)| response)
        });
    }
}

#[test]
fn no_put_on_changed_authority_or_unverified_peer() {
    for fault in [
        Fault::WrongName,
        Fault::InjectPort,
        Fault::Certificate,
        Fault::Expired,
    ] {
        setup(fault);
        assert!(
            fetch_tailnet(
                "test",
                "password",
                "https://Books",
                put::put(),
                &Budget::new(&|| false),
                &|_| {}
            )
            .is_err()
        );
        SCRIPT.with_borrow(|s| {
            assert!(s.sent.is_empty());
            if matches!(fault, Fault::WrongName | Fault::InjectPort) {
                assert!(s.connected.is_empty());
            }
        });
        released();
    }
}

#[test]
fn cancel_a_partial_put_or_pending_receipt_without_replay() {
    for receipt in [false, true] {
        setup(Fault::Recalled);
        let req = put::put();
        let expected = req.body.clone();
        let cancel = || {
            SCRIPT.with_borrow(|s| {
                if receipt {
                    s.reads > 0
                } else {
                    s.sent.windows(5).any(|w| w == b"\r\n\r\n{")
                }
            })
        };
        assert_eq!(
            fetch_tailnet(
                "test",
                "password",
                ORIGIN,
                req,
                &Budget::new(&cancel),
                &|_| panic!()
            )
            .err(),
            Some(Error::Cancelled)
        );
        SCRIPT.with_borrow(|s| {
            assert_eq!(s.reads, usize::from(receipt));
            assert_eq!(s.sent.windows(4).filter(|w| *w == b"PUT ").count(), 1);
            assert!(
                s.sent
                    .ends_with(if receipt { &expected } else { &expected[..13] })
            );
        });
        released();
    }
}

#[test]
fn changed_route_or_failed_tls_shutdown_stops_the_operation() {
    use sinopia_kosync::Sender;
    for fault in [
        Fault::ChangedIp,
        Fault::ChangedName,
        Fault::Missing,
        Fault::Certificate,
        Fault::Unverified,
        Fault::Disconnect,
    ] {
        setup(Fault::Recalled);
        let budget = Budget::new(&|| false);
        with_operation(
            "test",
            "password",
            "https://Books:8443",
            &budget,
            Some(&|_| panic!()),
            |op| {
                assert!(op.send(request()).is_ok());
                SCRIPT.with_borrow_mut(|s| s.fault = fault);
                assert!(op.send(put::put()).is_err());
                assert!(op.send(put::put()).is_err());
                assert!(op.send(request()).is_err());
            },
        )
        .unwrap();
        released();
        let changed = matches!(
            fault,
            Fault::ChangedIp | Fault::ChangedName | Fault::Missing
        );
        SCRIPT.with_borrow(|s| {
            let attempts = if changed { 1 } else { 2 };
            assert_eq!((s.handshakes, s.disconnects), (attempts, attempts));
            assert!(!s.active);
            assert_eq!(s.sent.starts_with(b"PUT "), fault == Fault::Disconnect);
        });
        if changed {
            assert!(budget.stage.get() == Stage::Peer);
        }
    }
}

#[test]
fn cancellation_after_upload_releases_reused_tunnel_without_readback() {
    use sinopia_kosync::Sender;
    setup(Fault::Recalled);
    let cancel = || SCRIPT.with_borrow(|s| s.handshakes == 2 && s.reads > 0);
    let result = with_operation(
        "test",
        "password",
        ORIGIN,
        &Budget::new(&cancel),
        Some(&|_| panic!()),
        |op| {
            op.send(request()).unwrap();
            assert_eq!(op.send(put::put()).err(), Some(Error::Cancelled));
            assert!(op.send(put::put()).is_err());
        },
    );
    assert_eq!(result, Err(Error::Cancelled));
    released();
    SCRIPT.with_borrow(|s| {
        assert_eq!((s.handshakes, s.disconnects), (2, 2));
        assert!(!s.active);
        assert!(s.sent.ends_with(&put::put().body));
    });
}

#[test]
fn detached_check_binds_short_label_before_another_session_starts() {
    setup(Fault::Recalled);
    let (_, origin) = fetch_tailnet(
        "test",
        "password",
        "https://Books:8443",
        request(),
        &Budget::new(&|| false),
        &|_| panic!(),
    )
    .unwrap();
    assert_eq!(origin, ORIGIN);
    released();

    setup(Fault::ChangedName);
    let budget = Budget::new(&|| false);
    assert!(fetch_tailnet("test", "password", &origin, request(), &budget, &|_| {}).is_err());
    SCRIPT.with_borrow(|s| assert!(s.connected.is_empty() && s.sent.is_empty()));
    released();
}

#[test]
fn standalone_enrollment_never_selects_or_connects_to_a_service() {
    for fault in [Fault::None, Fault::Recalled, Fault::Denied, Fault::Close] {
        setup(fault);
        let links = RefCell::new(Vec::new());
        let result = sign_in("test", "password", &Budget::new(&|| false), &|link| {
            links.borrow_mut().push(link.to_string())
        });
        assert_eq!(
            result.is_ok(),
            matches!(fault, Fault::None | Fault::Recalled)
        );
        if fault == Fault::Recalled {
            assert!(links.borrow().is_empty());
        } else {
            assert_eq!(&*links.borrow(), &[LOGIN, ""]);
        }
        SCRIPT.with_borrow(|s| {
            assert_eq!(s.opened, [0]);
            assert_eq!(s.closed.len(), 1);
            assert!(s.connected.is_empty() && s.sent.is_empty());
        });
        assert_eq!(TRACE.get(), (1, 0, 1));
    }
}
