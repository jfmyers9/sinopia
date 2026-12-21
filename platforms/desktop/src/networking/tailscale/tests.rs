//! Exercise ureq's real request pipeline with no OS DNS or sockets.

use super::*;
use crate::networking::{Cancellation, Limits, MAX_URL, http::Request, opds::Catalog};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use ureq::unversioned::transport::{Buffers, ConnectionDetails, LazyBuffers, Transport};

const ENDPOINT: &str = "https://books.example.ts.net:8443/opds.xml";
const VALID: &[&str] = &[
    "100.64.0.0:8443",
    "100.127.255.255:8443",
    "[fd7a:115c:a1e0::]:8443",
    "[fd7a:115c:a1e0:ffff:ffff:ffff:ffff:ffff]:8443",
];

#[test]
fn only_https_machine_and_tailnet_labels() {
    for url in [
        ENDPOINT,
        "https://BOOKS-2.EXAMPLE-3.TS.NET:443/api/?page=2",
        &format!("https://{}.{}.ts.net/", "a".repeat(63), "b".repeat(63)),
    ] {
        assert!(
            Client::tailscale(&Url::parse(url).unwrap()).is_ok(),
            "{url}"
        );
    }
    for url in [
        "http://books.example.ts.net/",
        "https://100.64.0.1/",
        "https://[fd7a:115c:a1e0::1]/",
        "https://books.example.ts.net:0/",
        "https://user@books.example.ts.net/",
        "https://:pass@books.example.ts.net/",
        "https://books.example.ts.net/#",
        "https://books.example.ts.net.evil/",
        "https://books.example.ts.net./",
        "https://books.example.more.ts.net/",
        "https://books.ts.net/",
        "https://.example.ts.net/",
        "https://books..ts.net/",
        "https://-books.example.ts.net/",
        "https://books.example-.ts.net/",
        "https://books_example.tail.ts.net/",
        "https://böoks.example.ts.net/",
        &format!("https://books.{}.ts.net/", "b".repeat(64)),
        &format!("{ENDPOINT}?{}", "a".repeat(MAX_URL)),
    ] {
        assert!(
            matches!(
                Client::tailscale(&Url::parse(url).unwrap()),
                Err(Error::InvalidUrl)
            ),
            "{url}"
        );
    }
}

#[derive(Debug)]
struct Lookup {
    calls: Arc<AtomicUsize>,
    answers: &'static [&'static str],
}

impl Resolver for Lookup {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        assert_eq!(uri.host(), Some("books.example.ts.net"));
        assert!(config.proxy().is_none());
        assert_eq!(config.max_redirects(), 0);
        assert!(*timeout.after <= Duration::from_secs(5));
        assert_eq!(
            self.calls.fetch_add(1, Ordering::Relaxed),
            0,
            "unexpected second lookup"
        );
        let mut addresses = self.empty();
        for answer in self.answers {
            addresses.push(answer.parse().unwrap());
        }
        Ok(addresses)
    }
}

#[derive(Debug)]
struct Fixture {
    expected: &'static [&'static str],
    redirect: bool,
}

impl Connector for Fixture {
    type Out = Reply;

    fn connect(
        &self,
        details: &ConnectionDetails,
        _: Option<()>,
    ) -> Result<Option<Reply>, ureq::Error> {
        assert!(!self.expected.is_empty(), "connection forbidden");
        assert_eq!(details.uri.scheme_str(), Some("https"));
        assert_eq!(details.uri.host(), Some("books.example.ts.net"));
        assert!(details.config.tls_config().use_sni());
        assert!(!details.config.tls_config().disable_verification());
        assert!(*details.timeout.after <= Duration::from_secs(5));
        assert_eq!(details.addrs.len(), self.expected.len());
        for (addr, expected) in details.addrs.iter().zip(self.expected) {
            assert_eq!(*addr, expected.parse::<std::net::SocketAddr>().unwrap());
        }
        let response = if self.redirect {
            "HTTP/1.1 302 Found\r\nLocation: https://cdn.example.ts.net/book.epub\r\nContent-Length: 0\r\n\r\n"
        } else {
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"
        };
        Ok(Some(Reply(LazyBuffers::new(4096, 4096), Some(response))))
    }
}

#[derive(Debug)]
struct Reply(LazyBuffers, Option<&'static str>);

impl Transport for Reply {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.0
    }
    fn transmit_output(&mut self, _: usize, _: NextTimeout) -> Result<(), ureq::Error> {
        Ok(())
    }
    fn await_input(&mut self, _: NextTimeout) -> Result<bool, ureq::Error> {
        let Some(reply) = self.1.take() else {
            return Ok(false);
        };
        self.0.input_append_buf()[..reply.len()].copy_from_slice(reply.as_bytes());
        self.0.input_appended(reply.len());
        Ok(true)
    }
    fn is_open(&mut self) -> bool {
        false
    }
    fn is_tls(&self) -> bool {
        true
    }
}

fn fixture(
    endpoint: &str,
    answers: &'static [&'static str],
    expected: &'static [&'static str],
    redirect: bool,
) -> (Client, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let client = Client::tailnet_client(
        &Url::parse(endpoint).unwrap(),
        Lookup {
            calls: calls.clone(),
            answers,
        },
        Fixture { expected, redirect },
    )
    .unwrap();
    (client, calls)
}

fn send(client: &Client, url: &str, cancel: &Cancellation) -> Result<Vec<u8>, Error> {
    let request = Request::get(url).body(Vec::new()).unwrap();
    client
        .send(request, Limits::SYNC, cancel)
        .map(|response| response.into_body())
}

#[test]
fn forwards_checked_addresses_and_keeps_hostname_and_effective_port() {
    let (client, calls) = fixture(ENDPOINT, VALID, VALID, false);
    assert_eq!(
        send(
            &client,
            "https://books.example.ts.net:8443/api?q=a",
            &Cancellation::default()
        )
        .unwrap(),
        b"ok"
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    let addresses = &["100.100.1.1:443"];
    let (client, calls) = fixture("https://books.example.ts.net/", addresses, addresses, false);
    assert_eq!(
        send(
            &client,
            "https://books.example.ts.net:443/a",
            &Cancellation::default()
        )
        .unwrap(),
        b"ok"
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn empty_mixed_wrong_port_and_out_of_range_answers_never_connect() {
    for answers in [
        &[][..],
        &["100.63.255.255:8443"],
        &["100.128.0.0:8443"],
        &["[fd7a:115c:a1df:ffff::1]:8443"],
        &["[fd7a:115c:a1e1::1]:8443"],
        &["[::ffff:100.64.0.1]:8443"],
        &["100.64.0.1:443"],
        &["100.64.0.1:8443", "192.0.2.1:8443"],
        &["[::1]:8443", "[fd7a:115c:a1e0::1]:8443"],
    ] {
        let (client, calls) = fixture(ENDPOINT, answers, &[], false);
        assert!(
            matches!(
                send(&client, ENDPOINT, &Cancellation::default()),
                Err(Error::Unavailable)
            ),
            "{answers:?}"
        );
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn shorter_operation_deadline_reaches_dns_and_timeout_stops_the_request() {
    #[derive(Debug)]
    struct TimedOut;

    impl Resolver for TimedOut {
        fn resolve(
            &self,
            _: &Uri,
            _: &Config,
            timeout: NextTimeout,
        ) -> Result<ResolvedSocketAddrs, ureq::Error> {
            assert!(*timeout.after <= Duration::from_secs(1));
            Err(ureq::Error::Timeout(timeout.reason))
        }
    }

    let client = Client::tailnet_client(
        &Url::parse(ENDPOINT).unwrap(),
        TimedOut,
        Fixture {
            expected: &[],
            redirect: false,
        },
    )
    .unwrap();
    let limits = Limits {
        timeout: Duration::from_secs(1),
        ..Limits::SYNC
    };
    let request = Request::get(ENDPOINT).body(Vec::new()).unwrap();
    assert!(matches!(
        client.send(request, limits, &Cancellation::default()),
        Err(Error::Timeout)
    ));
}

#[test]
fn rejects_origin_changes_userinfo_and_cancellation_before_dns() {
    let (client, calls) = fixture(ENDPOINT, VALID, &[], false);
    let cancel = Cancellation::default();
    for target in [
        "https://books.example.ts.net/",
        "https://other.example.ts.net:8443/",
        "https://books.other.ts.net:8443/",
        "http://127.0.0.1:8443/",
        "https://100.64.0.1:8443/",
    ] {
        assert!(matches!(
            send(&client.clone(), target, &cancel),
            Err(Error::Origin)
        ));
    }
    for target in [
        "https://@books.example.ts.net:8443/",
        "https://user@books.example.ts.net:8443/",
    ] {
        assert!(matches!(
            send(&client, target, &cancel),
            Err(Error::InvalidUrl)
        ));
    }
    cancel.cancel();
    assert!(matches!(
        send(&client, ENDPOINT, &cancel),
        Err(Error::Cancelled)
    ));
    assert_eq!(calls.load(Ordering::Relaxed), 0);
}

#[test]
fn opds_acquisitions_cannot_leave_origin_directly_or_by_redirect() {
    let (client, calls) = fixture(ENDPOINT, VALID, VALID, true);
    let start = Url::parse(ENDPOINT).unwrap();
    let catalog = Catalog::new(client, start.clone(), None, Default::default()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let cancel = Cancellation::default();
    for target in [
        "https://books.example.ts.net/book.epub",
        "https://other.example.ts.net:8443/book.epub",
        "/book.epub",
    ] {
        let url = start.join(target).unwrap();
        assert!(matches!(
            catalog.import(&url, dir.path(), "book.epub", &cancel),
            Err(Error::Origin)
        ));
    }
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}
