//! Exact-only manual transfers with in-memory protocol responses and
//! independent, read-only, sector-limited file handles for both phases.
use super::super::{DIGEST, EXPECTED_FRACTION};
use super::{BOOK, Card, Fake, LOCAL, REMOTE, Reply, record, response, sample};
use serde_json::{Value, json};
use sinopia_core::{BookId, Publication, ReadingPosition};
use sinopia_kosync::{
    Client, Error, Request, Sender, Service, TransportError,
    manual::{
        Anchor,
        Confirmation::*,
        Outcome,
        TransferError::{Rejected, Unverified},
    },
};
use std::cell::Cell;

fn anchor() -> Anchor {
    Anchor {
        book: Publication::open(BOOK).unwrap().book_id(),
        position: sample().0.position,
        modified: 100,
    }
}

fn receipt() -> Reply {
    response(200, json!({"document":DIGEST,"timestamp":123}))
}

fn published() -> Reply {
    response(
        200,
        json!({"document":DIGEST,"progress":LOCAL,"device_id":"local","percentage":EXPECTED_FRACTION,"timestamp":123}),
    )
}

#[test]
fn only_confirmed_exact_restores_produce_a_candidate() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let here = anchor();
        let mut fake = Fake::default();
        let mut client = fake.client(service, (0..3).map(|_| record(REMOTE, 110)));
        let preview = client.manual_at(&Card::tide(), here, || false).unwrap();
        assert_eq!(preview.local().pointer, LOCAL);
        assert!(preview.local().text.starts_with("need the other key"));
        assert!(
            preview
                .remote()
                .unwrap()
                .text
                .starts_with("sea went missing")
        );
        drop(preview); // Keep. No second request and no writes.
        let preview = client.manual_at(&Card::tide(), here, || false).unwrap();
        assert_eq!(
            preview.confirm(Restore, &Card::tide(), || Some(here), || false),
            Ok(Outcome::RestoreCandidate {
                target: ReadingPosition {
                    chapter: Some(0),
                    byte_offset: 54
                },
                previous: here.position
            })
        );
        assert_eq!(fake.methods(), ["GET"; 3]);
    }
}

#[test]
fn one_put_requires_readback_and_a_fresh_event_for_undated_bookorbit() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let mut here = anchor();
        here.modified = 0;
        let mut fake = Fake::default();
        let mut client = fake.client(
            service,
            [
                response(200, json!({})),
                response(200, json!({})),
                receipt(),
                published(),
            ],
        );
        let preview = client.manual_at(&Card::tide(), here, || false).unwrap();
        assert!(preview.remote().is_none());
        let choice = if service == Service::BookOrbit {
            SetBookOrbitNow(123)
        } else {
            Publish
        };
        assert_eq!(
            preview.confirm(choice, &Card::tide(), || Some(here), || false),
            Ok(Outcome::Published { timestamp: 123 })
        );
        assert_eq!(fake.methods(), ["GET", "GET", "PUT", "GET"]);
        let put: Value = serde_json::from_slice(&fake.sent[2].body).unwrap();
        assert_eq!(put["document"], DIGEST);
        assert_eq!(put["progress"], LOCAL);
        assert_eq!(put["percentage"], EXPECTED_FRACTION);
        assert_eq!(
            put.get("timestamp").and_then(Value::as_u64),
            (service == Service::BookOrbit).then_some(123)
        );
        assert_eq!(fake.sent[0].url, fake.sent[3].url);
    }
}

#[test]
fn reject_untrusted_or_changed_input() {
    let here = anchor();
    for reply in [
        response(200, json!({"document":DIGEST,"percentage":0.5})),
        record("/body/DocFragment[2]/body/p/text().0", 10),
        record("/unsupported", 10),
    ] {
        let mut fake = Fake::default();
        let mut client = fake.client(Service::BookOrbit, [reply]);
        assert_eq!(
            client.manual_at(&Card::tide(), here, || false).err(),
            Some(Error::ReviewOnly)
        );
        assert_eq!(fake.methods(), ["GET"]);
    }
    let mut fake = Fake::default();
    let mut client = fake.client(Service::BookOrbit, []);
    let wrong = Anchor {
        book: BookId::from_key("0123456789abcdef").unwrap(),
        ..here
    };
    assert_eq!(
        client.manual_at(&Card::tide(), wrong, || false).err(),
        Some(Error::WrongDocument)
    );
    assert_eq!(
        client.manual_at(&Card::tide(), here, || true).err(),
        Some(Error::Transport(TransportError::Cancelled))
    );
    let mut partial = here;
    partial.position.byte_offset = 17;
    assert_eq!(
        client.manual_at(&Card::tide(), partial, || false).err(),
        Some(Error::ReviewOnly)
    );
    assert!(fake.sent.is_empty());

    let mut swapped = BOOK.to_vec();
    swapped[10] ^= 1; // same BookId, changed sampled ZIP timestamp
    assert_eq!(
        Publication::open(swapped.as_slice()).unwrap().book_id(),
        here.book
    );
    let mut fake = Fake::default();
    let mut client = fake.client(Service::BookOrbit, (0..5).map(|_| record(REMOTE, 110)));
    let review = client.manual_at(&Card::tide(), here, || false).unwrap();
    assert_eq!(
        review.confirm(Restore, &swapped.as_slice(), || Some(here), || false),
        Err(Rejected(Error::WrongDocument))
    );
    let review = client.manual_at(&Card::tide(), here, || false).unwrap();
    assert_eq!(
        review.confirm(Publish, &Card::tide(), || Some(wrong), || false),
        Err(Rejected(Error::Changed))
    );
    let undated = Anchor {
        modified: 0,
        ..here
    };
    let review = client.manual_at(&Card::tide(), undated, || false).unwrap();
    assert_eq!(
        review.confirm(Publish, &Card::tide(), || Some(undated), || false),
        Err(Rejected(Error::InvalidLocal))
    );
    let review = client.manual_at(&Card::tide(), here, || false).unwrap();
    let moved = Cell::new(false);
    assert_eq!(
        review.confirm(
            Publish,
            &Card::tide(),
            || if moved.replace(true) {
                None
            } else {
                Some(here)
            },
            || false
        ),
        Err(Rejected(Error::Changed))
    );
    assert_eq!(fake.methods(), ["GET"; 5]);
}

#[test]
fn recheck_both_directions_even_for_a_timestamp_only_change() {
    let here = anchor();
    for action in [Restore, Publish] {
        let mut fake = Fake::default();
        let mut client = fake.client(
            Service::BookOrbit,
            [record(REMOTE, 110), record(REMOTE, 111)],
        );
        let review = client.manual_at(&Card::tide(), here, || false).unwrap();
        assert_eq!(
            review.confirm(action, &Card::tide(), || Some(here), || false),
            Err(Rejected(Error::Changed))
        );
        assert_eq!(fake.methods(), ["GET", "GET"]);
    }
}

#[test]
fn interrupted_put_or_disagreeing_readback_cannot_claim_success_or_replay() {
    let here = anchor();
    for (put, readback, expected) in [
        (
            Err(TransportError::Timeout),
            None,
            Error::Transport(TransportError::Timeout),
        ),
        (response(202, json!({})), None, Error::Pending),
        (
            receipt(),
            Some(Err(TransportError::Offline)),
            Error::Transport(TransportError::Offline),
        ),
        (receipt(), Some(response(200, json!({}))), Error::Changed),
        (receipt(), Some(record(LOCAL, 123)), Error::Changed), // wrong device
        (
            receipt(),
            Some(response(
                200,
                json!({"document":"another","percentage":0.9}),
            )),
            Error::WrongDocument,
        ),
        (
            receipt(),
            Some(response(
                200,
                json!({"document":DIGEST,"progress":REMOTE,"device_id":"local","timestamp":123,"percentage":EXPECTED_FRACTION}),
            )),
            Error::Changed,
        ),
        (
            receipt(),
            Some(response(
                200,
                json!({"document":DIGEST,"progress":LOCAL,"device_id":"local","timestamp":124,"percentage":EXPECTED_FRACTION}),
            )),
            Error::Changed,
        ),
    ] {
        let mut fake = Fake::default();
        let replies = [record(REMOTE, 10), record(REMOTE, 10), put]
            .into_iter()
            .chain(readback);
        let mut client = fake.client(Service::BookOrbit, replies);
        let review = client.manual_at(&Card::tide(), here, || false).unwrap();
        assert_eq!(
            review.confirm(Publish, &Card::tide(), || Some(here), || false),
            Err(Unverified(expected))
        );
        assert!(fake.replies.is_empty());
        assert_eq!(fake.sent.iter().filter(|r| r.method == "PUT").count(), 1);
    }
}

#[test]
fn cancellation_before_and_after_put_have_distinct_results() {
    struct Script<'a>(&'a Cell<usize>);
    impl Sender for Script<'_> {
        fn send(&mut self, request: Request) -> Reply {
            self.0.set(self.0.get() + 1);
            match self.0.get() {
                1 | 2 => record(REMOTE, 10),
                3 => {
                    assert_eq!(request.method, "PUT");
                    receipt()
                }
                4 => published(),
                _ => panic!("unexpected retry"),
            }
        }
    }
    let here = anchor();
    for stop in 1..=4 {
        let sent = Cell::new(0);
        let mut client = Client::loopback(
            Script(&sent),
            1,
            Service::BookOrbit,
            "fixture",
            "fixture-pass",
            "Sinopia",
            "local",
        )
        .unwrap();
        let review = client.manual_at(&Card::tide(), here, || false).unwrap();
        let error = Error::Transport(TransportError::Cancelled);
        let expected = if stop < 3 {
            Rejected(error)
        } else {
            Unverified(error)
        };
        assert_eq!(
            review.confirm(Publish, &Card::tide(), || Some(here), || sent.get() >= stop),
            Err(expected)
        );
        assert_eq!(sent.get(), stop);
    }
}

#[test]
fn fresh_review_after_lost_receipt_does_not_repeat_a_landed_put() {
    let here = anchor();
    let mut fake = Fake::default();
    let mut client = fake.client(
        Service::BookOrbit,
        [
            record(REMOTE, 10),
            record(REMOTE, 10),
            Err(TransportError::Timeout),
            published(),
        ],
    );
    let preview = client.manual_at(&Card::tide(), here, || false).unwrap();
    assert_eq!(
        preview.confirm(Publish, &Card::tide(), || Some(here), || false),
        Err(Unverified(Error::Transport(TransportError::Timeout)))
    );
    let fresh = client.manual_at(&Card::tide(), here, || false).unwrap();
    assert_eq!(
        fresh.confirm(Publish, &Card::tide(), || Some(here), || false),
        Ok(Outcome::Unchanged)
    );
    assert_eq!(fake.methods(), ["GET", "GET", "PUT", "GET"]);
}
