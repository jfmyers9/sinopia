use super::*;
use sinopia_core::touch::Gesture;
use sinopia_esp32::x4::{Event, connect::Form};

const BOOK: &[u8] = include_bytes!("../../../../../../../examples/the-tide-clock.epub");
const FEED: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <id>urn:sinopia:catalog</id><title>BookOrbit</title><updated>2026-01-01T00:00:00Z</updated>
  <entry><id>urn:sinopia:8</id><title>Tide Clock</title><updated>2026-01-01T00:00:00Z</updated>
    <author><name>Fixture</name></author>
    <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="/api/v1/opds/8/download"/>
  </entry>
</feed>"#;
const ROOT: &str = "/api/v1/opds";
const DOWNLOAD: &str = "/api/v1/opds/8/download";

pub(super) fn serve(sent: &[u8], host: &str) -> Vec<u8> {
    let (path, media, body) = if sent.starts_with(b"GET /api/v1/opds/8/download ") {
        (DOWNLOAD, "application/epub+zip", BOOK)
    } else {
        (ROOT, "application/atom+xml", FEED)
    };
    let expected = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nAccept: {media}\r\nAccept-Encoding: identity\r\nAuthorization: Basic Zml4dHVyZTpmaXh0dXJlLXBhc3M=\r\nConnection: close\r\n\r\n"
    );
    if sent != expected.as_bytes() {
        return b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n".to_vec();
    }
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {media}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    response.extend_from_slice(body);
    response
}

fn form(private: bool) -> Form {
    let (mut form, origin) = if private {
        (Form::tailnet(), "https://reader")
    } else {
        (Form::default(), "https://reader.example")
    };
    assert!(form.restore("demo", origin, "fixture", true));
    passwords(&mut form);
    form
}

fn passwords(form: &mut Form) {
    let tap = |x, y| Event::Touch(Gesture::Tap(x, y));
    for (y, value) in [(228, "password"), (498, "fixture-pass")] {
        form.input(tap(190, y));
        for c in value.chars() {
            let i = "1234567890qwertyuiopasdfghjkl@zxcvbnm.-_".find(c).unwrap() as u16;
            form.input(tap(32 + 46 * (i % 10), 326 + 60 * (i / 10)));
        }
        form.input(tap(396, 640));
    }
    assert!(form.fields().1 == "password" && form.fields().4 == "fixture-pass");
}

#[test]
fn feed_and_binary_download_use_only_the_selected_route() {
    for private in [
        false,
        #[cfg(feature = "x4-tailnet")]
        true,
    ] {
        for (path, epub, expected) in [(ROOT, false, FEED), (DOWNLOAD, true, BOOK)] {
            std::thread::spawn(move || {
                let mut body = Vec::new();
                let approvals = Cell::new(0);
                catalog(
                    &form(private),
                    path,
                    epub,
                    &Budget::new(&|| false),
                    &|link| {
                        if !link.is_empty() {
                            approvals.set(approvals.get() + 1);
                        }
                    },
                    &mut |bytes| {
                        assert!(!bytes.is_empty() && bytes.len() <= 512);
                        body.extend_from_slice(bytes);
                        true
                    },
                )
                .unwrap();
                assert_eq!(approvals.get(), usize::from(private));
                assert_eq!(body, expected);
                assert_released(1, private);
            })
            .join()
            .unwrap();
        }
    }
}

#[test]
fn invalid_path_credentials_and_deadline_do_not_start_wifi() {
    let form = form(false);
    let budget = Budget::new(&|| false);
    let send = |form: &Form, path: &str| {
        catalog(form, path, false, &budget, &|_| panic!(), &mut |_| panic!())
    };
    for path in [
        "https://reader.example/api/v1/opds",
        "//reader.example/api/v1/opds",
        "/api/v1/opds2",
        "/api/v1/koreader",
        "/api/v1/opds//evil",
        "/api/v1/opds/./book",
        "/api/v1/opds/../private",
        "/api/v1/opds/%2E%2e",
        "/api/v1/opds/%252e%252e%252fprivate",
        "/api/v1/opds/..\\private",
        "/api/v1/opds/data#user",
        "/api/v1/opds?q=%0a",
        "/api/v1/opds?bad=%2",
        "/api/v1/opds?q=a b",
        "/api/v1/opds?x=1\r\nHost: evil",
        &format!("{ROOT}?q={}", "a".repeat(2048)),
    ] {
        assert_eq!(send(&form, path), Err(Error::Offline));
    }
    let mut no_password = Form::default();
    assert!(no_password.restore("demo", "https://reader.example", "fixture", true));
    assert_eq!(send(&no_password, ROOT), Err(Error::Offline));
    let mut invalid = Form::default();
    assert!(invalid.restore("demo", "https://reader.example", "bad:user", true));
    passwords(&mut invalid);
    assert_eq!(send(&invalid, ROOT), Err(Error::Offline));
    budget.deadline.set(Instant::now());
    assert_eq!(send(&form, ROOT), Err(Error::Timeout));
    assert_eq!(TRACE.get(), (0, 0, 0));
    assert_eq!(ADDRESSES.get(), 0);
    #[cfg(feature = "x4-tailnet")]
    native::assert_unused();
}

#[test]
fn sink_abort_or_cancellation_stops_after_first_slice_and_releases() {
    for private in [
        false,
        #[cfg(feature = "x4-tailnet")]
        true,
    ] {
        for abort in [true, false] {
            std::thread::spawn(move || {
                let calls = Cell::new(0);
                let cancel = || !abort && calls.get() > 0;
                let result = catalog(
                    &form(private),
                    DOWNLOAD,
                    true,
                    &Budget::new(&cancel),
                    &|_| {},
                    &mut |bytes| {
                        calls.set(calls.get() + 1);
                        assert!(BOOK.starts_with(bytes));
                        !abort
                    },
                );
                assert_eq!(result, Err(Error::Cancelled));
                assert_eq!(calls.get(), 1);
                assert_released(1, private);
            })
            .join()
            .unwrap();
        }
    }
}

#[test]
fn cleanup_error_invalidates_even_a_complete_file() {
    fail_release();
    let mut count = 0;
    let result = catalog(
        &form(false),
        DOWNLOAD,
        true,
        &Budget::new(&|| false),
        &|_| panic!(),
        &mut |data| {
            count += data.len();
            true
        },
    );
    assert_eq!(count, BOOK.len());
    assert_eq!(result, Err(Error::Offline));
    assert_released(1, false);
}

#[test]
fn unavailable_private_route_cannot_fall_back() {
    let mut form = Form::tailnet();
    assert!(form.restore("demo", "https://missing", "fixture", true));
    passwords(&mut form);
    assert!(form.uses_tailnet());
    let result = catalog(
        &form,
        ROOT,
        false,
        &Budget::new(&|| false),
        &|_| panic!(),
        &mut |_| panic!(),
    );
    assert!(result.is_err());
    assert_eq!(ADDRESSES.get(), 0);
    #[cfg(feature = "x4-tailnet")]
    assert_eq!(TRACE.get(), (1, 0, 1));
    #[cfg(not(feature = "x4-tailnet"))]
    assert_eq!(TRACE.get(), (0, 0, 0));
}
