//! One pinned host per review. The protocol constructs URLs for a dummy
//! loopback origin. Only its known routes can carry credentials off-host.
use sinopia::networking::{Cancellation, Client, Error, Limits, MAX_URL, Url, http};
use sinopia_kosync::{self as sync, Sender, TransportError};
use std::net::SocketAddr;

const PLACEHOLDER: &str = "http://127.0.0.1:1";
const BOOKORBIT: &str = "/api/v1/koreader";
const LIMITS: Limits = Limits {
    request_bytes: sync::BODY_LIMIT,
    response_bytes: sync::BODY_LIMIT,
    ..Limits::SYNC
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Network {
    Standard,
    #[allow(dead_code, reason = "Only the terminal exposes --tailscale")]
    Tailscale,
}

/// Pass this sender to KOSync's Client::loopback with port 1. The origin
/// has no service prefix, even for BookOrbit. Errors carry no input text.
pub fn sender(
    origin: &str,
    network: Network,
    cancel: Cancellation,
) -> Result<impl Sender + use<>, Error> {
    let send = |client: Client| {
        let cancel = cancel.clone();
        move |request| {
            client.send_checked(request, LIMITS, &cancel, |status, headers| {
                if status.is_redirection() {
                    return Err(Error::Redirect);
                }
                check_headers(
                    headers
                        .iter()
                        .map(|(name, value)| name.as_str().len() + value.len()),
                )
            })
        }
    };
    pinned(
        origin,
        network,
        || send(Client::default()),
        |endpoint| Client::tailscale(endpoint).map(send),
    )
}

// Construct exactly one client for the whole review, including confirmation
// and PUT. Tests inject in-memory exchanges instead of resolving a tailnet.
fn pinned<F>(
    input: &str,
    network: Network,
    standard: impl FnOnce() -> F,
    restricted: impl FnOnce(&Url) -> Result<F, Error>,
) -> Result<Transport<F>, Error> {
    let (origin, send) = match network {
        Network::Standard => (parse_origin(input)?, standard()),
        Network::Tailscale => {
            let url = tailscale_origin(input)?;
            (url.origin().ascii_serialization(), restricted(&url)?)
        }
    };
    Ok(Transport { origin, send })
}

struct Transport<F> {
    origin: String,
    send: F,
}

// Check the raw spelling before URL parsing can erase userinfo, paths,
// escaped delimiters, whitespace or noncanonical host and port spellings.
fn tailscale_origin(input: &str) -> Result<Url, Error> {
    if input.len() > MAX_URL {
        return Err(Error::InvalidUrl);
    }
    let authority = input.strip_prefix("https://").ok_or(Error::InvalidUrl)?;
    let host = match authority.split_once(':') {
        None => authority,
        Some((host, port)) => {
            if port.starts_with('0')
                || !port.bytes().all(|b| b.is_ascii_digit())
                || port.parse::<u16>().is_err()
            {
                return Err(Error::InvalidUrl);
            }
            host
        }
    };
    let (machine, tailnet) = host
        .strip_suffix(".ts.net")
        .and_then(|prefix| prefix.split_once('.'))
        .ok_or(Error::InvalidUrl)?;
    for label in [machine, tailnet] {
        if !(1..=63).contains(&label.len())
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(Error::InvalidUrl);
        }
    }
    let url = Url::parse(input).map_err(|_| Error::InvalidUrl)?;
    if url.host_str() != Some(host) {
        return Err(Error::InvalidUrl);
    }
    Ok(url)
}

fn parse_origin(input: &str) -> Result<String, Error> {
    // Check the original authority too. URL normalization can erase empty
    // userinfo, dot segments and default ports, or expand shorthand IPv4.
    if input.len() > MAX_URL || input.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(Error::InvalidUrl);
    }
    let (scheme, authority) = input
        .strip_suffix('/')
        .unwrap_or(input)
        .split_once("://")
        .ok_or(Error::InvalidUrl)?;
    if authority.is_empty()
        || authority.contains(['/', '\\', '?', '#', '@', '%'])
        || authority.ends_with(':')
    {
        return Err(Error::InvalidUrl);
    }
    let url = Url::parse(input).map_err(|_| Error::InvalidUrl)?;
    let allowed = scheme.eq_ignore_ascii_case("https")
        || (scheme.eq_ignore_ascii_case("http")
            && authority
                .parse::<SocketAddr>()
                .is_ok_and(|addr| addr.ip().is_loopback()));
    if !allowed || !url.has_host() || url.port() == Some(0) || url.as_str().len() > MAX_URL {
        return Err(Error::InvalidUrl);
    }
    Ok(url.origin().ascii_serialization())
}

fn route(request: &sync::Request) -> Result<&str, Error> {
    let path = request
        .url
        .strip_prefix(PLACEHOLDER)
        .ok_or(Error::InvalidUrl)?;
    let suffix = path.strip_prefix(BOOKORBIT).unwrap_or(path);
    let valid = match request.method {
        "GET" if request.body.is_empty() => {
            suffix == "/users/auth"
                || suffix.strip_prefix("/syncs/progress/").is_some_and(|id| {
                    id.len() == 32
                        && id
                            .bytes()
                            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                })
        }
        "PUT" => suffix == "/syncs/progress",
        _ => false,
    };
    valid.then_some(path).ok_or(Error::InvalidRequest)
}

fn check_headers(sizes: impl Iterator<Item = usize>) -> Result<(), Error> {
    let mut remaining = sync::HEADER_LIMIT;
    for (index, size) in sizes.enumerate() {
        if index >= sync::MAX_HEADERS || size > remaining {
            return Err(Error::TooLarge);
        }
        remaining -= size;
    }
    Ok(())
}

impl<F> Transport<F>
where
    F: FnMut(http::Request<Vec<u8>>) -> Result<http::Response<Vec<u8>>, Error>,
{
    fn exchange(&mut self, request: sync::Request) -> Result<sync::Response, Error> {
        if request.body.len() > sync::BODY_LIMIT {
            return Err(Error::TooLarge);
        }
        let url = format!("{}{}", self.origin, route(&request)?);
        check_headers(
            request
                .headers
                .iter()
                .map(|(key, value)| key.len() + value.len()),
        )?;
        let mut outgoing = http::Request::builder()
            .method(request.method)
            .uri(url)
            .body(request.body)
            .map_err(|_| Error::InvalidRequest)?;
        for (name, value) in request.headers {
            // Only protocol headers belong on this client. Never forward a
            // supplied Host, OPDS Authorization or cookie.
            let name =
                http::HeaderName::from_bytes(name.as_bytes()).map_err(|_| Error::InvalidRequest)?;
            if !matches!(
                name.as_str(),
                "accept" | "content-type" | "x-auth-user" | "x-auth-key"
            ) {
                return Err(Error::InvalidRequest);
            }
            let value = http::HeaderValue::from_bytes(value.as_bytes())
                .map_err(|_| Error::InvalidRequest)?;
            if outgoing.headers_mut().insert(name, value).is_some() {
                return Err(Error::InvalidRequest);
            }
        }
        let response = (self.send)(outgoing)?;
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                let value = value.to_str().map_err(|_| Error::Http)?;
                Ok((name.to_string(), value.to_owned()))
            })
            .collect::<Result<_, Error>>()?;
        Ok(sync::Response {
            status: response.status().as_u16(),
            headers,
            body: response.into_body(),
        })
    }
}

impl<F> Sender for Transport<F>
where
    F: FnMut(http::Request<Vec<u8>>) -> Result<http::Response<Vec<u8>>, Error>,
{
    fn send(&mut self, request: sync::Request) -> Result<sync::Response, TransportError> {
        self.exchange(request).map_err(|error| match error {
            Error::TooLarge => TransportError::TooLarge,
            Error::Cancelled => TransportError::Cancelled,
            Error::Timeout => TransportError::Timeout,
            _ => TransportError::Offline,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Cursor, Read, Write},
        net::TcpListener,
        sync::mpsc,
        thread,
        time::Duration,
    };

    fn auth() -> sync::Request {
        sync::Request {
            method: "GET",
            url: format!("{PLACEHOLDER}/users/auth"),
            headers: vec![],
            body: vec![],
        }
    }

    pub(crate) fn reply(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    // Keep accepting until the caller finishes so any replay is observable.
    pub(crate) fn fixture(
        mut respond: impl FnMut(usize, &str) -> String + Send,
        run: impl FnOnce(&str),
    ) -> usize {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        thread::scope(|scope| {
            let (stop, done) = mpsc::channel::<()>();
            let worker = scope.spawn(move || {
                let mut count = 0;
                loop {
                    let mut stream = match listener.accept() {
                        Ok((stream, _)) => stream,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            if done.recv_timeout(Duration::from_millis(2))
                                == Err(mpsc::RecvTimeoutError::Disconnected)
                            {
                                return count;
                            }
                            continue;
                        }
                        Err(_) => panic!("fixture accept failed"),
                    };
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut reader = BufReader::new(&stream);
                    let mut request = String::new();
                    while !request.ends_with("\r\n\r\n") {
                        assert!(reader.read_line(&mut request).unwrap() > 0);
                    }
                    let len = request
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<u64>().unwrap())
                        })
                        .unwrap_or(0);
                    reader.take(len).read_to_string(&mut request).unwrap();
                    let response = respond(count, &request);
                    count += 1;
                    let _ = stream.write_all(response.as_bytes());
                }
            });
            run(&origin);
            drop(stop);
            worker.join().unwrap()
        })
    }

    #[test]
    fn pins_a_bare_origin_and_rejects_normalization_tricks() {
        for (input, expected) in [
            (
                "https://Books.example.invalid/",
                "https://books.example.invalid",
            ),
            (
                "https://example.invalid:8043",
                "https://example.invalid:8043",
            ),
            ("http://127.0.0.1:80", "http://127.0.0.1"),
            ("http://[::1]:8199/", "http://[::1]:8199"),
        ] {
            assert_eq!(parse_origin(input).unwrap(), expected);
        }
        for input in [
            "http://example.invalid:80",
            "http://localhost:80",
            "http://127.0.0.1",
            "http://[::1]",
            "http://127.1:80",
            "http://2130706433:80",
            "http://127.0.0.1:0",
            "http://127.0.0.1:1@other.invalid",
            "https://@host",
            "https://user:pass@host",
            "https://host:0",
            "https://host:",
            "https://host/api/v1/koreader",
            "https://host/a/..",
            "https://host/%2e",
            "https://host//",
            "https://host\\else",
            "https://host?",
            "https://host#",
            "https://h\nost",
            "https:///host",
            "ftp://host",
            "",
        ] {
            assert!(matches!(parse_origin(input), Err(Error::InvalidUrl)));
        }
    }

    #[test]
    fn rejects_wrong_placeholder_paths_methods_and_headers_before_connecting() {
        let count = fixture(
            |_, _| panic!("unexpected connection"),
            |origin| {
                let mut adapter =
                    sender(origin, Network::Standard, Cancellation::default()).unwrap();
                for url in [
                    "http://127.0.0.1:10/users/auth",
                    "http://127.0.0.1/users/auth",
                    "http://localhost:1/users/auth",
                    "https://127.0.0.1:1/users/auth",
                    "http://user@127.0.0.1:1/users/auth",
                    "http://127.0.0.1:1@localhost/users/auth",
                    "http://127.0.0.1:1//users/auth",
                    "http://127.0.0.1:1/foo/../users/auth",
                    "http://127.0.0.1:1/users/auth?",
                    "http://127.0.0.1:1/users/auth#fragment",
                    "http://127.0.0.1:1/users/create",
                    "http://127.0.0.1:1/syncs/progress",
                    "http://127.0.0.1:1/api/v1/koreader/syncs/progress/not-a-digest",
                ] {
                    assert_eq!(
                        adapter
                            .send(sync::Request {
                                url: url.into(),
                                ..auth()
                            })
                            .err(),
                        Some(TransportError::Offline)
                    );
                }
                for method in ["PUT", "POST", "DELETE"] {
                    assert!(adapter.send(sync::Request { method, ..auth() }).is_err());
                }
                for name in ["authorization", "cookie", "host", "proxy-authorization"] {
                    let mut req = auth();
                    req.headers.push((name.into(), "unrelated".into()));
                    assert!(adapter.send(req).is_err());
                }
                let mut req = auth();
                req.headers
                    .push(("x-auth-user".into(), "test\r\nother: injected".into()));
                assert!(adapter.send(req).is_err());
                let mut req = auth();
                req.headers = vec![("Accept".into(), "a".into()), ("accept".into(), "b".into())];
                assert!(adapter.send(req).is_err());
            },
        );
        assert_eq!(count, 0);
    }

    #[test]
    fn both_services_authorize_pull_recheck_and_push_once() {
        for (service, prefix, accept) in [
            (
                sync::Service::KoSync,
                "",
                "application/vnd.koreader.v1+json",
            ),
            (sync::Service::BookOrbit, BOOKORBIT, "application/json"),
        ] {
            let document = sync::Document::fingerprint(Cursor::new(b"fixture")).unwrap();
            let digest = document.digest();
            let count = fixture(
                |i, request| {
                    let headers = request
                        .split_once("\r\n\r\n")
                        .unwrap()
                        .0
                        .to_ascii_lowercase();
                    assert!(headers.contains("\r\nx-auth-user: test"));
                    assert!(headers.contains("\r\nx-auth-key: "));
                    assert!(headers.contains(&format!("\r\naccept: {accept}")));
                    assert!(!headers.contains("authorization:") && !headers.contains("cookie:"));
                    match i {
                        0 => {
                            assert!(request.starts_with(&format!("GET {prefix}/users/auth HTTP/")));
                            reply("200 OK", r#"{"authorized":"OK"}"#)
                        }
                        1 | 2 => {
                            assert!(request.starts_with(&format!(
                                "GET {prefix}/syncs/progress/{digest} HTTP/"
                            )));
                            reply("200 OK", "{}")
                        }
                        3 => {
                            assert!(
                                request.starts_with(&format!("PUT {prefix}/syncs/progress HTTP/"))
                            );
                            assert!(headers.contains("\r\ncontent-type: application/json"));
                            assert!(
                                request.contains(digest) && request.contains("fixture-pointer")
                            );
                            assert_eq!(
                                request.contains("\"timestamp\":100"),
                                service == sync::Service::BookOrbit
                            );
                            reply(
                                "200 OK",
                                &format!(r#"{{"document":"{digest}","timestamp":101}}"#),
                            )
                        }
                        _ => panic!("unexpected replay"),
                    }
                },
                |origin| {
                    let adapter =
                        sender(origin, Network::Standard, Cancellation::default()).unwrap();
                    let mut client = sync::Client::loopback(
                        adapter, 1, service, "test", "fixture", "Sinopia", "local",
                    )
                    .unwrap();
                    client.authorize().unwrap();
                    let position = sinopia_core::ReadingPosition {
                        chapter: Some(0),
                        byte_offset: 5,
                    };
                    let local = sync::Local {
                        document: document.clone(),
                        position,
                        whole_book_fraction: 0.25,
                        modified: 100,
                    };
                    let map = sync::Passages {
                        document: document.clone(),
                        entries: vec![sync::Passage {
                            position,
                            pointer: "fixture-pointer".into(),
                            text: "test".into(),
                            evidence: sync::Evidence::Synthetic,
                        }],
                    };
                    let preview = client.pull(&local, &map).unwrap();
                    assert_eq!(
                        preview.decide(&local, sync::Decision::PushLocal).unwrap(),
                        sync::Outcome::Acknowledged { timestamp: 101 }
                    );
                },
            );
            assert_eq!(count, 4);
        }
    }

    #[test]
    fn refuses_redirects_preserves_statuses_and_never_replays_a_lost_reply() {
        let redirect = concat!(
            "HTTP/1.1 307 Temporary Redirect\r\n",
            "Connection: close\r\n",
            "Location: /users/auth\r\nContent-Length: 0\r\n\r\n"
        );
        let count = fixture(
            |i, _| match i {
                0 => redirect.into(),
                1 => reply("401 Unauthorized", "{}"),
                2 => reply("409 Conflict", "{}"),
                3 => String::new(),
                _ => panic!("unexpected replay"),
            },
            |origin| {
                let mut adapter =
                    sender(origin, Network::Standard, Cancellation::default()).unwrap();
                assert_eq!(adapter.send(auth()).err(), Some(TransportError::Offline));
                assert_eq!(adapter.send(auth()).unwrap().status, 401);
                assert_eq!(adapter.send(auth()).unwrap().status, 409);
                assert_eq!(
                    adapter
                        .send(sync::Request {
                            method: "PUT",
                            url: format!("{PLACEHOLDER}/syncs/progress"),
                            headers: vec![],
                            body: b"{}".to_vec(),
                        })
                        .err(),
                    Some(TransportError::Offline)
                );
            },
        );
        assert_eq!(count, 4);
    }

    #[test]
    fn enforces_wire_limits_and_cancellation_during_the_exchange() {
        let cancel = Cancellation::default();
        let count = fixture(
            |i, _| match i {
                0 => reply("200 OK", &"a".repeat(sync::BODY_LIMIT)),
                1 => reply("200 OK", &"b".repeat(sync::BODY_LIMIT + 1)),
                // Truncated bodies ensure oversized headers take precedence.
                2 => format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 5\r\nX: {}\r\n\r\n",
                    "x".repeat(sync::HEADER_LIMIT)
                ),
                3 => format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 5\r\n{}\r\n",
                    "X: a\r\n".repeat(sync::MAX_HEADERS)
                ),
                4 => format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
                    sync::BODY_LIMIT + 1,
                    "x".repeat(sync::BODY_LIMIT + 1)
                ),
                5 => {
                    cancel.cancel();
                    reply("200 OK", "{}")
                }
                _ => panic!("unexpected request"),
            },
            |origin| {
                let mut adapter = sender(origin, Network::Standard, cancel.clone()).unwrap();
                let mut large = auth();
                large.body = vec![0; sync::BODY_LIMIT + 1];
                let mut many = auth();
                many.headers = vec![("x-auth-key".into(), "x".into()); sync::MAX_HEADERS + 1];
                let mut long = auth();
                long.headers
                    .push(("x-auth-user".into(), "x".repeat(sync::HEADER_LIMIT)));
                for bad in [large, many, long] {
                    assert_eq!(adapter.send(bad).err(), Some(TransportError::TooLarge));
                }
                assert_eq!(adapter.send(auth()).unwrap().body.len(), sync::BODY_LIMIT);
                for _ in 0..4 {
                    assert_eq!(adapter.send(auth()).err(), Some(TransportError::TooLarge));
                }
                assert_eq!(adapter.send(auth()).err(), Some(TransportError::Cancelled));
                assert_eq!(adapter.send(auth()).err(), Some(TransportError::Cancelled));
            },
        );
        assert_eq!(count, 6);
    }
}

#[cfg(test)]
#[path = "tailscale_tests.rs"]
mod tailscale_tests;
