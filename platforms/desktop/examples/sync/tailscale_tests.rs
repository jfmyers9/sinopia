//! No DNS or TLS. Exercise the origin and client selection used by the CLI,
//! then inspect the HTTP requests immediately before the shared transport.
use super::{BOOKORBIT, Error, Network, http, pinned, sync, tailscale_origin};
use crate::options;
use std::{ffi::OsString, io::Cursor, path::Path};

#[test]
fn flag_is_opt_in_and_only_allowed_before_the_service() {
    let args = ["kosync", "https://sync.example.org", "book.epub", "state"].map(OsString::from);
    let plain = options(&args).unwrap();
    assert_eq!(plain.network, Network::Standard);
    assert!(!plain.fat && plain.map.is_none());
    for args in [
        "kosync --tailscale https://a.b.ts.net book.epub state",
        "kosync https://a.b.ts.net book.epub state --tailscale",
        "--tailscale --tailscale kosync https://a.b.ts.net book.epub state",
        "--tailscale bookorbit https://a.b.ts.net book.epub state --tailscale --fat",
        "--tailscale unknown https://a.b.ts.net book.epub state",
    ] {
        let args: Vec<_> = args.split_whitespace().map(OsString::from).collect();
        assert!(options(&args).is_err());
    }
}

#[test]
fn accepts_only_canonical_magicdns_origins_before_constructing_either_client() {
    for input in [
        "https://a.b.ts.net",
        "https://sync-1.my-tailnet.ts.net:1",
        "https://sync.example.ts.net:443",
        "https://sync.example.ts.net:65535",
    ] {
        let endpoint = tailscale_origin(input).unwrap();
        assert_eq!(endpoint.scheme(), "https");
        assert_eq!(endpoint.path(), "/");
        assert_eq!(
            endpoint.origin().ascii_serialization(),
            input.trim_end_matches(":443")
        );
    }
    let longest = "a".repeat(63);
    assert!(tailscale_origin(&format!("https://{longest}.{longest}.ts.net")).is_ok());
    for input in [
        "",
        "http://127.0.0.1:8787",
        "http://a.b.ts.net",
        "https://100.80.1.2",
        "https://[fd7a:115c:a1e0::1]",
        "https://sync",
        "https://sync.example.org",
        "https://ts.net",
        "https://a.ts.net",
        "https://a.b.c.ts.net",
        "https://a.b.ts.net.attacker.invalid",
        "https://a.b.ts.net.",
        "https://a..ts.net",
        "https://.b.ts.net",
        "https://-a.b.ts.net",
        "https://a.b-.ts.net",
        "https://a_b.c.ts.net",
        &format!("https://{longest}x.b.ts.net"),
        "https://@a.b.ts.net",
        "https://user:secret@a.b.ts.net",
        "https://a.b.ts.net@c.d.ts.net",
        "https://a.b.ts.net/",
        "https://a.b.ts.net/a/..",
        "https://a.b.ts.net/%2e",
        "https://a.b.ts.net/api/v1/koreader",
        "https://a.b.ts.net?",
        "https://a.b.ts.net#",
        "https://a.b.ts.net\\x",
        "https:///a.b.ts.net",
        "https://%61.b.ts.net",
        "https://a。b.ts.net",
        "https://ａ.b.ts.net",
        "https://a.b.ＴＳ.net",
        "https://a.b.ts.neT",
        "HTTPS://a.b.ts.net",
        " https://a.b.ts.net",
        "https://a.b.ts.net ",
        "https://a.\nb.ts.net",
        "https://a.b.ts.net:",
        "https://a.b.ts.net:0",
        "https://a.b.ts.net:0443",
        "https://a.b.ts.net:+443",
        "https://a.b.ts.net:65536",
        "https://a.b.ts.net:443:443",
        "https://a.b.ts.net:443/",
    ] {
        let result = pinned::<()>(
            input,
            Network::Tailscale,
            || panic!("ordinary client selected"),
            |_| panic!("invalid raw origin reached the restricted client"),
        );
        assert!(matches!(result, Err(Error::InvalidUrl)), "{input:?}");
    }
}

#[test]
fn restricted_setup_failure_never_uses_the_default_client() {
    let result = pinned::<()>(
        "https://sync.example.ts.net",
        Network::Tailscale,
        || panic!("unexpected fallback"),
        |_| Err(Error::Unavailable),
    );
    assert!(matches!(result, Err(Error::Unavailable)));
}

#[test]
fn both_profiles_pin_auth_pull_confirmation_and_explicit_push_to_one_https_origin() {
    let origin = "https://sync.example.ts.net:8443";
    for (name, prefix) in [("kosync", ""), ("bookorbit", BOOKORBIT)] {
        let args = [
            "--tailscale",
            name,
            origin,
            "book.epub",
            "state",
            "map.tsv",
            "--fat",
        ]
        .map(OsString::from);
        let args = options(&args).unwrap();
        assert_eq!(args.network, Network::Tailscale);
        assert!(args.fat);
        assert_eq!(args.map, Some(Path::new("map.tsv")));
        let document = sync::Document::fingerprint(Cursor::new(b"fixture")).unwrap();
        let digest = document.digest();
        let mut requests = Vec::new();
        let adapter = pinned(
            args.origin,
            args.network,
            || panic!("ordinary client selected"),
            |endpoint| {
                assert_eq!(endpoint.origin().ascii_serialization(), origin);
                Ok(|request: http::Request<Vec<u8>>| {
                    let body = match requests.len() {
                        0 => r#"{"authorized":"OK"}"#.to_owned(),
                        1 | 2 => "{}".to_owned(),
                        3 => format!(r#"{{"document":"{digest}","timestamp":101}}"#),
                        _ => panic!("unexpected request"),
                    };
                    requests.push(request);
                    Ok(http::Response::new(body.into_bytes()))
                })
            },
        )
        .unwrap();
        let mut client = sync::Client::loopback(
            adapter,
            1,
            args.service,
            "fixture",
            "test",
            "Sinopia",
            "device",
        )
        .unwrap();
        client.authorize().unwrap();
        let position = sinopia_core::ReadingPosition {
            chapter: Some(0),
            byte_offset: 54,
        };
        let local = sync::Local {
            document: document.clone(),
            position,
            whole_book_fraction: 0.03,
            modified: 100,
        };
        let map = sync::Passages {
            document: document.clone(),
            entries: vec![sync::Passage {
                position,
                pointer: "/body/p/text().0".into(),
                text: "fixture".into(),
                // Simulated attestation only for this in-memory exchange.
                evidence: sync::Evidence::ClientVerified,
            }],
        };
        let preview = client.pull(&local, &map).unwrap();
        assert_eq!(
            preview.decide(&local, sync::Decision::PushLocal).unwrap(),
            sync::Outcome::Acknowledged { timestamp: 101 }
        );
        let get = format!("/syncs/progress/{digest}");
        let expected = [
            ("GET", "/users/auth"),
            ("GET", &get),
            ("GET", &get),
            ("PUT", "/syncs/progress"),
        ];
        assert_eq!(requests.len(), expected.len());
        for (request, (method, path)) in requests.iter().zip(expected) {
            assert_eq!(request.method(), method);
            assert_eq!(request.uri().to_string(), format!("{origin}{prefix}{path}"));
            assert_eq!(request.headers()["x-auth-user"], "fixture");
            assert!(request.headers().contains_key("x-auth-key"));
            assert!(!request.headers().contains_key("authorization"));
        }
    }
}
