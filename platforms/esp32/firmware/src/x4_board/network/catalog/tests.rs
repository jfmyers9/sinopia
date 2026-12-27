use super::super::Payload;
use super::*;
use std::io::Read;

// Supply arbitrarily long transfers without allocating a matching body.
struct Synthetic<R> {
    reply: R,
    sent: Vec<u8>,
}

impl<R: Read> http::Stream for Synthetic<R> {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        self.sent.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn read(&mut self, bytes: &mut [u8]) -> Result<usize> {
        self.reply.read(bytes).map_err(|_| Error::Offline)
    }
}

fn run(reply: impl Read, epub: bool, sink: &mut dyn FnMut(&[u8]) -> bool) -> Result<()> {
    let path = "/api/v1/opds/search?q=Th%C3%A9+%26+tea&page=2";
    assert!(valid_path(path));
    let get = Get {
        path,
        user: "test",
        password: "p",
        epub,
        sink,
    };
    let mut stream = Synthetic {
        reply,
        sent: Vec::new(),
    };
    let mut target = Payload::Catalog(get).target("https://reader.example:8443")?;
    let result = http::exchange(&mut stream, &mut target, &Budget::new(&|| false));
    assert!(
        stream.sent.starts_with(
            format!("GET {path} HTTP/1.1\r\nHost: reader.example:8443\r\n").as_bytes()
        )
    );
    let response = result?;
    assert!(response.body.is_empty());
    Ok(())
}

#[test]
fn basic_encodes_the_delimiter_and_all_padding_lengths() {
    for (password, expected) in [("p", "dTpw"), ("p:", "dTpwOg=="), ("p:a", "dTpwOmE=")] {
        let mut encoded = Vec::new();
        basic(&mut encoded, "u", password);
        assert_eq!(encoded, expected.as_bytes());
    }
}

#[test]
fn stream_exact_limits_and_refuse_excess_before_delivery() {
    for (epub, max) in [(false, 65536), (true, 33554432)] {
        let header = format!("HTTP/1.1 200 OK\r\nContent-Length: {max}\r\n\r\n");
        let mut count = 0;
        run(
            header.as_bytes().chain(std::io::repeat(7).take(max as u64)),
            epub,
            &mut |slice| {
                assert!(!slice.is_empty() && slice.len() <= 512);
                count += slice.len();
                true
            },
        )
        .unwrap();
        assert_eq!(count, max);
        for framing in [
            format!("Content-Length: {}\r\n\r\n", max + 1),
            format!("Transfer-Encoding: chunked\r\n\r\n{:x}\r\n", max + 1),
        ] {
            let reply = format!("HTTP/1.1 200 OK\r\n{framing}");
            assert_eq!(
                run(reply.as_bytes(), epub, &mut |_| panic!()),
                Err(Error::TooLarge)
            );
        }
    }
}

#[test]
fn reject_redirects_status_errors_and_ambiguous_framing_without_delivering() {
    for response in [
        "302 Found\r\nLocation: /api/v1/opds/next\r\nContent-Length: 1",
        "401 Unauthorized\r\nContent-Length: 1",
        "206 Partial Content\r\nContent-Length: 1",
        "200 OK\r\nContent-Range: bytes 0-0/100\r\nContent-Length: 1",
        "200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 1",
        "200 OK\r\nContent-Length: +1",
        "200 OK\r\nContent-Length: 0",
        "200 OK\r\nContent-Length: 1\r\nContent-Length: 1",
        "200 OK\r\nContent-Length: 1\r\nTransfer-Encoding: chunked",
        "200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 1",
        "200 OK\r\nConnection: close",
    ] {
        let reply = format!("HTTP/1.1 {response}\r\n\r\nx");
        assert_eq!(
            run(reply.as_bytes(), false, &mut |_| panic!()),
            Err(Error::Offline)
        );
    }
}

#[test]
fn only_complete_chunked_or_fixed_bodies_succeed() {
    let chunks = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
    let mut body = Vec::new();
    let reply = format!("{chunks}3\r\na\0b\r\n2\r\ncd\r\n0\r\n\r\n");
    run(reply.as_bytes(), true, &mut |part| {
        body.extend_from_slice(part);
        true
    })
    .unwrap();
    assert_eq!(body, b"a\0bcd");
    for reply in [
        "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nabc".to_owned(),
        format!("{chunks}3\r\nabc\r\n"),
        format!("{chunks}3\r\nabc\r\n0\r\nX: trailer\r\n\r\n"),
        format!("{chunks}3\r\nabc\r\n1;ext\r\nx\r\n0\r\n\r\n"),
    ] {
        let mut partial = Vec::new();
        let result = run(reply.as_bytes(), false, &mut |part| {
            partial.extend_from_slice(part);
            true
        });
        assert_eq!(partial, b"abc");
        assert_eq!(result, Err(Error::Offline));
    }
    let oversized = format!("{chunks}1\r\nx\r\n10000\r\n");
    assert_eq!(
        run(oversized.as_bytes(), false, &mut |_| true),
        Err(Error::TooLarge)
    );
}

#[test]
fn public_feeds_and_acquisitions_have_no_authorization_header() {
    for epub in [false, true] {
        let mut stream = Synthetic {
            reply: &b""[..],
            sent: Vec::new(),
        };
        let get = Get {
            path: "/api/v1/opds",
            user: "",
            password: "",
            epub,
            sink: &mut |_| true,
        };
        get.send(&mut stream, "reader.example", &Budget::new(&|| false))
            .unwrap();
        let sent = std::str::from_utf8(&stream.sent).unwrap();
        assert!(!sent.contains("Authorization:"));
        assert!(sent.ends_with("\r\nConnection: close\r\n\r\n"));
    }
}
