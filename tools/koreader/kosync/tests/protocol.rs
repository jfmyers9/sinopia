//! Scripted synthetic exchanges. No sockets, user settings, or saved progress.
use serde_json::{Value, json};
use sinopia_core::Publication;
use sinopia_kosync::*;
use std::{collections::VecDeque, io::Cursor, process::Command};

#[path = "../fixture.rs"]
mod fixture;
use fixture::{BOOK, sample};

const DIGEST: &str = "cb7cb42d05988b4a87504f2163a6af36";
const REMOTE: &str = "/body/DocFragment[2]/body/p[1]/em/text().0";
const LOCAL: &str = "/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].25";
// Independently expected at chapter 1, byte 439. Only the display rounds.
const EXPECTED_FRACTION: f64 = (642.0 + 413.0) / (642.0 + 777.0 + 461.0);

type Reply = Result<Response, TransportError>;

fn response(status: u16, body: Value) -> Reply {
    Ok(Response {
        status,
        headers: vec![],
        body: body.to_string().into_bytes(),
    })
}

fn record(pointer: &str, time: u64) -> Reply {
    // Different pointers may share a reported percentage. Compare the anchors.
    response(
        200,
        json!({
            "document": DIGEST, "progress": pointer, "percentage": EXPECTED_FRACTION,
            "timestamp": time, "device": "another reader", "device_id": "other"
        }),
    )
}

#[derive(Default)]
struct Fake {
    replies: VecDeque<Reply>,
    sent: Vec<Request>,
}

impl Sender for &mut Fake {
    fn send(&mut self, request: Request) -> Reply {
        self.sent.push(request);
        self.replies.pop_front().expect("unexpected extra request")
    }
}

impl Fake {
    fn client(
        &mut self,
        service: Service,
        replies: impl IntoIterator<Item = Reply>,
    ) -> Client<&mut Self> {
        self.replies.extend(replies);
        Client::loopback(
            self,
            8787,
            service,
            "fixture",
            "fixture-pass",
            "Sinopia",
            "local",
        )
        .unwrap()
    }

    fn methods(&self) -> Vec<&str> {
        self.sent.iter().map(|req| req.method).collect()
    }
}

#[test]
fn binary_matching_including_repacked_sample_and_unsampled_gap() {
    // Reuse round one's deterministic ZIP writer, without needing --prepare.
    let output = Command::new("python3")
        .current_dir("..")
        .args([
            "-c",
            r#"
import compat, sys, tempfile
from pathlib import Path
with tempfile.TemporaryDirectory() as folder:
    for path in compat.prepare(Path(folder)):
        sys.stdout.buffer.write(path.stat().st_size.to_bytes(4, "big"))
        sys.stdout.buffer.write(path.read_bytes())
"#,
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let mut files = output.stdout.as_slice();
    for row in include_str!("../../upstream.tsv").lines().skip(1) {
        let len = u32::from_be_bytes(files.split_off(..4).unwrap().try_into().unwrap());
        let bytes = files.split_off(..len as usize).unwrap();
        let fields: Vec<_> = row.split('\t').collect();
        assert_eq!(
            Document::fingerprint(Cursor::new(bytes)).unwrap().digest(),
            fields[1]
        );
        assert_eq!(
            Publication::open(bytes).unwrap().book_id().to_string(),
            fields[2]
        );
    }
    assert!(files.is_empty());
    let mut modified = BOOK.to_vec();
    modified[2048] ^= 1;
    assert_eq!(
        Document::fingerprint(Cursor::new(modified))
            .unwrap()
            .digest(),
        DIGEST
    );
}

#[test]
fn both_services_auth_preview_and_explicit_push_only_after_revalidation() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let (local, map) = sample();
        let mut fake = Fake::default();
        let mut client = fake.client(
            service,
            [
                response(200, json!({"authorized":"OK","username":"fixture"})),
                record(REMOTE, 90),
                record(REMOTE, 90),
                response(200, json!({"document":DIGEST, "timestamp":101})),
            ],
        );
        client.authorize().unwrap();
        let review = client.pull(&local, &map).unwrap();
        assert_eq!(review.relation(), Relation::RemoteOlder);
        assert!(
            review
                .incoming()
                .unwrap()
                .text
                .starts_with("sea went missing")
        );
        assert!(
            review
                .outgoing()
                .unwrap()
                .text
                .starts_with("need the other key")
        );
        assert_eq!(review.remote().unwrap().device_id.as_deref(), Some("other"));
        assert_eq!(
            review.decide(&local, Decision::PushLocal),
            Ok(Outcome::Acknowledged { timestamp: 101 })
        );

        let (base, accept) = match service {
            Service::KoSync => ("http://127.0.0.1:8787", "application/vnd.koreader.v1+json"),
            Service::BookOrbit => ("http://127.0.0.1:8787/api/v1/koreader", "application/json"),
        };
        assert_eq!(fake.methods(), ["GET", "GET", "GET", "PUT"]);
        for req in &fake.sent {
            for (name, expected) in [
                ("x-auth-user", "fixture"),
                ("x-auth-key", "ca65c9472573cc381b190e5764039326"),
                ("accept", accept),
            ] {
                assert!(req.headers.contains(&(name.into(), expected.into())));
            }
            if req.method == "GET" {
                assert!(req.body.is_empty());
            }
        }
        assert_eq!(fake.sent[0].url, format!("{base}/users/auth"));
        for get in &fake.sent[1..3] {
            assert_eq!(get.url, format!("{base}/syncs/progress/{DIGEST}"));
        }
        let put = &fake.sent[3];
        assert_eq!(put.url, format!("{base}/syncs/progress"));
        assert!(
            put.headers
                .contains(&("content-type".into(), "application/json".into()))
        );
        let mut expected = json!({
            "document": DIGEST, "progress": LOCAL, "percentage": EXPECTED_FRACTION,
            "device": "Sinopia", "device_id": "local"
        });
        if service == Service::BookOrbit {
            expected["timestamp"] = json!(100);
        }
        assert_eq!(
            serde_json::from_slice::<Value>(&put.body).unwrap(),
            expected
        );
    }
}

#[test]
fn every_synthetic_passage_is_preview_only_even_when_remote_is_newer() {
    let (local, map) = sample();
    let mut fake = Fake::default();
    for pair in &map.entries {
        let mut client = fake.client(Service::KoSync, [record(&pair.pointer, 110)]);
        let preview = client.pull(&local, &map).unwrap();
        assert_eq!(preview.incoming().unwrap().position, pair.position);
        if pair.position == local.position {
            assert_eq!(preview.relation(), Relation::Same);
            assert_eq!(
                preview.decide(&local, Decision::PushLocal),
                Ok(Outcome::Unchanged)
            );
        } else {
            assert_eq!(preview.relation(), Relation::RemoteNewer);
            assert_eq!(
                preview.decide(&local, Decision::UseRemote),
                Err(Error::ReviewOnly)
            );
        }
    }
    assert_eq!(fake.methods(), vec!["GET"; 19]);
}

#[test]
fn simulated_trust_gate_returns_a_restore_plan_and_undo_only_after_confirmation() {
    let (local, mut map) = sample();
    // Exercise the future trusted adapter with a test double. No real client capture.
    let pair = map
        .entries
        .iter_mut()
        .find(|p| p.pointer == REMOTE)
        .unwrap();
    pair.evidence = Evidence::ClientVerified;
    let target = pair.position;
    let mut fake = Fake::default();
    let mut client = fake.client(
        Service::KoSync,
        [
            record(REMOTE, 100),
            record(REMOTE, 100),
            record(REMOTE, 100),
        ],
    );
    let review = client.pull(&local, &map).unwrap();
    assert_eq!(review.relation(), Relation::Conflict);
    assert_eq!(
        review.decide(&local, Decision::KeepLocal),
        Ok(Outcome::Unchanged)
    );
    let review = client.pull(&local, &map).unwrap();
    assert_eq!(
        review.decide(&local, Decision::UseRemote),
        Ok(Outcome::Restore {
            target,
            undo: local.position
        })
    );
    assert_eq!(fake.methods(), ["GET", "GET", "GET"]);
}

#[test]
fn percentage_only_unknown_or_ambiguous_positions_preserve_both_sides() {
    let (local, mut map) = sample();
    map.entries.push(Passage {
        pointer: REMOTE.into(),
        position: local.position,
        text: "duplicate".into(),
        evidence: Evidence::ClientVerified,
    });
    for progress in [
        Value::Null,
        json!(""),
        json!("/body/DocFragment[1]/body/h1/text().0"),
        json!(REMOTE),
    ] {
        for decision in [Decision::UseRemote, Decision::PushLocal] {
            let mut fake = Fake::default();
            let mut client = fake.client(
                Service::BookOrbit,
                [response(
                    200,
                    json!({"document":DIGEST,"progress":progress,"percentage":0.0,"device":"web"}),
                )],
            );
            let preview = client.pull(&local, &map).unwrap();
            assert_eq!(preview.relation(), Relation::Unmapped);
            assert_eq!(
                preview.remote().unwrap().progress.as_deref(),
                progress.as_str()
            );
            assert_eq!(preview.decide(&local, decision), Err(Error::ReviewOnly));
            assert_eq!(fake.methods(), ["GET"]);
        }
    }
}

#[test]
fn stale_local_or_remote_snapshot_requires_new_decision() {
    let (local, map) = sample();
    let mut fake = Fake::default();
    let mut client = fake.client(
        Service::KoSync,
        [
            record(REMOTE, 90),
            record(REMOTE, 90),
            record(REMOTE, 91),
            response(200, json!({})),
            record(REMOTE, 90),
        ],
    );
    let mut changed = local.clone();
    changed.position.byte_offset += 1;
    let preview = client.pull(&local, &map).unwrap();
    assert_eq!(
        preview.decide(&changed, Decision::PushLocal),
        Err(Error::Changed)
    );
    for expected in [Relation::RemoteOlder, Relation::Empty] {
        let preview = client.pull(&local, &map).unwrap();
        assert_eq!(preview.relation(), expected);
        assert_eq!(
            preview.decide(&local, Decision::PushLocal),
            Err(Error::Changed)
        );
    }
    assert_eq!(fake.methods(), ["GET"; 5]);
}

#[test]
fn revalidation_compares_full_snapshots_and_stops_on_failed_get() {
    let (local, mut map) = sample();
    // Simulate a trusted pair so both directions reach the revalidation gate.
    map.entries
        .iter_mut()
        .find(|p| p.pointer == REMOTE)
        .unwrap()
        .evidence = Evidence::ClientVerified;
    for decision in [Decision::UseRemote, Decision::PushLocal] {
        let mut fake = Fake::default();
        let changed_device = response(
            200,
            json!({
                "document": DIGEST, "progress": REMOTE, "percentage": EXPECTED_FRACTION,
                "timestamp": 100, "device": "another reader", "device_id": "replacement"
            }),
        );
        let mut client = fake.client(
            Service::BookOrbit,
            [
                record(REMOTE, 100),
                record(REMOTE, 100),
                changed_device,
                record(REMOTE, 100),
                Err(TransportError::Cancelled),
            ],
        );
        let mut changed = local.clone();
        changed.whole_book_fraction = 0.8;
        for (current, error) in [
            (&changed, Error::Changed),
            (&local, Error::Changed),
            (&local, Error::Transport(TransportError::Cancelled)),
        ] {
            let preview = client.pull(&local, &map).unwrap();
            assert_eq!(preview.relation(), Relation::Conflict);
            assert_eq!(preview.decide(current, decision), Err(error));
        }
        assert_eq!(fake.methods(), ["GET"; 5]);
    }
}

#[test]
fn offline_then_lost_put_acknowledgement_repulls_without_duplicate_write() {
    let (local, map) = sample();
    let mut fake = Fake::default();
    let mut client = fake.client(
        Service::BookOrbit,
        [
            Err(TransportError::Offline),
            response(200, json!({})),
            response(200, json!({})),
            Err(TransportError::Timeout),
            record(LOCAL, 100),
        ],
    );
    assert_eq!(
        client.pull(&local, &map).err(),
        Some(Error::Transport(TransportError::Offline))
    );
    let preview = client.pull(&local, &map).unwrap();
    assert_eq!(preview.relation(), Relation::Empty);
    assert_eq!(
        preview.decide(&local, Decision::PushLocal),
        Err(Error::Transport(TransportError::Timeout))
    );
    let preview = client.pull(&local, &map).unwrap();
    assert_eq!(preview.relation(), Relation::Same);
    assert_eq!(
        preview.decide(&local, Decision::PushLocal),
        Ok(Outcome::Unchanged)
    );
    assert_eq!(fake.methods(), ["GET", "GET", "GET", "PUT", "GET"]);
}

#[test]
fn credentials_fail_closed_without_echoing_server_text_or_retrying() {
    let (local, map) = sample();
    let mut fake = Fake::default();
    for username in ["", "reader\r\nx-auth-key: injected"] {
        let invalid = Client::loopback(
            &mut fake,
            8787,
            Service::KoSync,
            username,
            "password",
            "reader",
            "test",
        );
        assert_eq!(invalid.err(), Some(Error::Credentials));
    }
    let rejected = |code| response(code, json!({"error":"fixture-pass"}));
    let mut client = fake.client(
        Service::BookOrbit,
        [
            rejected(401),
            rejected(403),
            record(REMOTE, 90),
            record(REMOTE, 90),
            rejected(401),
        ],
    );
    assert_eq!(client.authorize(), Err(Error::Credentials));
    assert_eq!(client.pull(&local, &map).err(), Some(Error::Credentials));
    let preview = client.pull(&local, &map).unwrap();
    assert_eq!(
        preview.decide(&local, Decision::PushLocal),
        Err(Error::Credentials)
    );
    assert_eq!(fake.methods(), ["GET", "GET", "GET", "GET", "PUT"]);
}

#[test]
fn malformed_wrong_file_and_oversized_replies_do_not_unlock_writes() {
    let (local, map) = sample();
    for (reply, expected) in [
        (response(404, json!({})), Error::Http(404)),
        (response(302, json!({})), Error::Http(302)),
        (
            response(200, json!({"document":"other","percentage":0.2})),
            Error::WrongDocument,
        ),
        (
            response(200, json!({"document":DIGEST,"percentage":1.1})),
            Error::InvalidResponse,
        ),
        (
            response(200, json!({"progress":REMOTE})),
            Error::InvalidResponse,
        ),
        (
            response(
                200,
                json!({"document":DIGEST,"percentage":0.5,"progress":23}),
            ),
            Error::InvalidResponse,
        ),
        (
            response(200, json!({"error":"no record"})),
            Error::InvalidResponse,
        ),
        (
            response(200, json!("a".repeat(BODY_LIMIT))),
            Error::TooLarge,
        ),
        (
            Ok(Response {
                status: 200,
                headers: vec![],
                body: b"{".to_vec(),
            }),
            Error::InvalidResponse,
        ),
        (
            Ok(Response {
                status: 200,
                headers: vec![("X".into(), "x".repeat(8192))],
                body: b"{}".to_vec(),
            }),
            Error::TooLarge,
        ),
    ] {
        let mut fake = Fake::default();
        let mut client = fake.client(Service::KoSync, [reply]);
        assert_eq!(client.pull(&local, &map).err(), Some(expected));
        assert_eq!(fake.methods(), ["GET"]);
    }
}

#[test]
fn unconfirmed_put_never_reports_success_or_replays_itself() {
    let (local, map) = sample();
    for (reply, expected) in [
        (response(202, json!({})), Error::Pending),
        (response(404, json!({})), Error::Http(404)),
        (response(409, json!({})), Error::Changed),
        (response(200, json!({})), Error::InvalidResponse),
        (
            response(200, json!({"document":"other","timestamp":0})),
            Error::WrongDocument,
        ),
    ] {
        let mut fake = Fake::default();
        let mut client = fake.client(
            Service::BookOrbit,
            [response(200, json!({})), response(200, json!({})), reply],
        );
        let review = client.pull(&local, &map).unwrap();
        assert_eq!(review.decide(&local, Decision::PushLocal), Err(expected));
        assert_eq!(fake.methods(), ["GET", "GET", "PUT"]);
    }
}

#[test]
fn invalid_local_state_unmapped_anchor_and_large_payload_never_send_put() {
    let (mut local, mut map) = sample();
    let mut fake = Fake::default();
    let mut client = fake.client(Service::KoSync, (0..3).map(|_| response(200, json!({}))));
    local.whole_book_fraction = f64::NAN;
    assert_eq!(client.pull(&local, &map).err(), Some(Error::InvalidLocal));
    local.whole_book_fraction = 0.5;
    map.document = Document::fingerprint(Cursor::new(b"another file")).unwrap();
    assert_eq!(client.pull(&local, &map).err(), Some(Error::WrongDocument));
    map.document = local.document.clone();
    local.position.byte_offset = 17; // continuation byte in the opening quotation mark
    let preview = client.pull(&local, &map).unwrap();
    assert_eq!(
        preview.decide(&local, Decision::PushLocal),
        Err(Error::ReviewOnly)
    );
    local.position.byte_offset = 439;
    map.entries
        .iter_mut()
        .find(|p| p.position == local.position)
        .unwrap()
        .pointer = "x".repeat(BODY_LIMIT);
    let review = client.pull(&local, &map).unwrap();
    assert_eq!(
        review.decide(&local, Decision::PushLocal),
        Err(Error::TooLarge)
    );
    assert_eq!(fake.methods(), ["GET", "GET", "GET"]);
}

#[path = "protocol/restore.rs"]
mod restore;

#[path = "protocol/verified.rs"]
mod verified;

#[path = "protocol/epub.rs"]
mod epub;

#[path = "protocol/seekable.rs"]
mod seekable;

#[path = "protocol/bounded.rs"]
mod bounded;

#[path = "protocol/compare.rs"]
mod compare;

#[test]
fn reading_time_is_bookorbit_only_and_requires_a_complete_receipt() {
    let doc = Document::fingerprint(Cursor::new(BOOK)).unwrap();
    let page = PageEvent {
        page: 124,
        total_pages: 1000,
        start_time: 1_800_000_000,
        duration_seconds: 35,
    };
    let mut fake = Fake::default();
    fn client(fake: &mut Fake) -> Client<&mut Fake> {
        Client::loopback(
            fake,
            1,
            Service::BookOrbit,
            "reader",
            "key",
            "Sinopia X4 Pro",
            "x4-1234",
        )
        .unwrap()
    }
    assert_eq!(
        fake.client(Service::KoSync, [])
            .upload_page_stats(&doc, &[page]),
        Err(Error::InvalidLocal)
    );
    assert_eq!(
        client(&mut fake).upload_page_stats(&doc, &[page; MAX_PAGE_EVENTS + 1]),
        Err(Error::InvalidLocal)
    );
    assert!(fake.sent.is_empty());
    fake.replies
        .push_back(response(201, json!({"results":[],"unmatched":[DIGEST]})));
    assert_eq!(
        client(&mut fake).upload_page_stats(&doc, &[page]),
        Err(Error::WrongDocument)
    );
    fake.sent.clear();
    for (code, hash, n, d, time, ok) in [
        (201, DIGEST, 1, 0, page.start_time, true),
        (200, DIGEST, 0, 1, page.start_time, true),
        (200, DIGEST, 1, 1, page.start_time, false),
        (201, DIGEST, 0, 0, page.start_time, false),
        (201, DIGEST, 1, 0, 1, false),
        (201, "wrong", 1, 0, page.start_time, false),
        (202, DIGEST, 1, 0, page.start_time, false),
    ] {
        fake.replies.push_back(response(code,json!({"results":[{"hash":hash,"accepted":n,"duplicates":d,"watermark":time}],"unmatched":[]})));
        assert_eq!(
            client(&mut fake).upload_page_stats(&doc, &[page]).is_ok(),
            ok
        );
        let mut request = fake.sent.pop().unwrap();
        assert_eq!(page_stats_request(&request), Some(DIGEST));
        assert!(progress_put(&request).is_none());
        assert_eq!(
            request.url,
            "http://127.0.0.1:1/api/v1/koreader/plugin/page-stats"
        );
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(
            body["books"][0]["events"][0],
            json!({"startTime":1800000000,"durationSeconds":35,"page":124,"totalPages":1000})
        );
        request.method = "PUT";
        assert!(page_stats_request(&request).is_none());
        request.method = "POST";
        request.url.push_str("/other");
        assert!(page_stats_request(&request).is_none());
    }
}
