//! The Tide Clock is a real EPUB with a non-linear nav entry and inline
//! emphasis. The remote is a scripted peer, not a live client attestation.
use super::{BOOK, DIGEST, EXPECTED_FRACTION, Fake, REMOTE, Reply, record, response, sample};
use serde_json::{Value, json};
use sinopia_core::{BookId, ProgressStore, Publication, ReadingPosition, xpointer};
use sinopia_kosync::{Decision, Document, Error, Evidence, Local, Outcome, RestoreError, Service};
use sinopia_storage::MemoryProgressStore;
use std::io::Cursor;

const SEA: ReadingPosition = ReadingPosition {
    chapter: Some(0),
    byte_offset: 54,
};

fn local() -> Local {
    Local {
        document: Document::fingerprint(Cursor::new(BOOK)).unwrap(),
        position: ReadingPosition {
            chapter: Some(1),
            byte_offset: 439,
        },
        whole_book_fraction: EXPECTED_FRACTION,
        modified: 100,
    }
}

fn estimate(progress: Option<&str>, percentage: f64) -> Reply {
    response(
        200,
        json!({
            "document": DIGEST, "percentage": percentage, "progress": progress,
            "timestamp": 110
        }),
    )
}

#[test]
fn reject_wrong_epub_invalid_anchor_and_stale_fraction_before_get() {
    let mut fake = Fake::default();
    let mut client = fake.client(Service::BookOrbit, []);
    let mut local = local();
    assert_eq!(
        client.pull_epub(&local, b"other").err(),
        Some(Error::WrongDocument)
    );
    local.whole_book_fraction = 0.0;
    assert_eq!(
        client.pull_epub(&local, BOOK).err(),
        Some(Error::InvalidLocal)
    );
    local.position.byte_offset = 17; // inside a UTF-8 quotation mark
    assert_eq!(
        client.pull_epub(&local, BOOK).err(),
        Some(Error::InvalidLocal)
    );
    local.document = Document::fingerprint(Cursor::new(b"invalid")).unwrap();
    assert_eq!(
        client.pull_epub(&local, b"invalid").err(),
        Some(Error::InvalidLocal)
    );
    assert!(fake.sent.is_empty());
}

#[test]
fn exact_pointer_beats_percentage_and_restores_with_undo_after_recheck() {
    let local = local();
    let id = Publication::open(BOOK).unwrap().book_id();
    let mut store = MemoryProgressStore::default();
    store.save(id, local.position).unwrap();
    let mut fake = Fake::default();
    // record() supplies the LOCAL percentage even though its pointer is remote.
    let mut client = fake.client(Service::KoSync, [record(REMOTE, 110), record(REMOTE, 110)]);
    let bytes = BOOK.to_vec();
    let preview = client.pull_epub(&local, &bytes).unwrap();
    drop(bytes); // Neither preview passage can borrow the EPUB buffer.
    let incoming = preview.incoming().unwrap();
    assert_eq!(incoming.evidence, Evidence::EpubDerived);
    assert_eq!(incoming.position, SEA);
    assert_eq!(incoming.pointer, REMOTE);
    assert!(incoming.text.starts_with("sea went missing"));
    let outgoing = preview.outgoing().unwrap();
    assert_eq!(outgoing.evidence, Evidence::EpubDerived);
    assert!(outgoing.text.starts_with("need the other key"));
    assert!(outgoing.text.chars().count() <= 120);
    assert_eq!(
        xpointer::resolve(BOOK, &outgoing.pointer),
        Some(local.position)
    );
    assert_eq!(store.load(id).unwrap(), Some(local.position));
    let undo = preview
        .apply_remote(&local, id, BOOK, &mut store)
        .unwrap()
        .unwrap();
    assert_eq!(store.load(id).unwrap(), Some(SEA));
    undo.undo(SEA, BOOK, &mut store).unwrap();
    assert_eq!(store.load(id).unwrap(), Some(local.position));
    assert_eq!(fake.methods(), ["GET", "GET"]);
}

#[test]
fn estimates_are_explicit_local_only_even_with_an_exact_outgoing_pointer() {
    let local = local();
    let id = Publication::open(BOOK).unwrap().book_id();
    let mut store = MemoryProgressStore::default();
    store.save(id, local.position).unwrap();
    for progress in [None, Some("/unknown/path")] {
        let mut fake = Fake::default();
        let reply = || estimate(progress, 54.0 / 1880.0);
        let mut client = fake.client(
            Service::BookOrbit,
            [
                reply(),
                reply(),
                reply(),
                reply(),
                estimate(progress, 0.0),
                reply(),
                reply(),
            ],
        );
        let preview = client.pull_epub(&local, BOOK).unwrap();
        assert_eq!(preview.outgoing().unwrap().evidence, Evidence::EpubDerived);
        let incoming = preview.incoming().unwrap();
        assert_eq!(incoming.evidence, Evidence::Approximate);
        assert!(incoming.pointer.is_empty());
        assert_eq!(incoming.position, SEA);
        assert!(incoming.text.starts_with("sea went missing"));
        assert_eq!(
            preview.decide(&local, Decision::PushLocal),
            Err(Error::ReviewOnly)
        );
        let preview = client.pull_epub(&local, BOOK).unwrap();
        assert_eq!(preview.publish_now(&local, 200), Err(Error::ReviewOnly));
        let preview = client.pull_epub(&local, BOOK).unwrap();
        assert_eq!(
            preview.decide(&local, Decision::KeepLocal),
            Ok(Outcome::Unchanged)
        );
        let preview = client.pull_epub(&local, BOOK).unwrap();
        assert!(matches!(
            preview.apply_remote(&local, id, BOOK, &mut store),
            Err(RestoreError::Review(Error::Changed))
        ));
        assert_eq!(store.load(id).unwrap(), Some(local.position));
        let preview = client.pull_epub(&local, BOOK).unwrap();
        let undo = preview
            .apply_remote(&local, id, BOOK, &mut store)
            .unwrap()
            .unwrap();
        assert_eq!(store.load(id).unwrap(), Some(SEA));
        undo.undo(SEA, BOOK, &mut store).unwrap();
        assert_eq!(store.load(id).unwrap(), Some(local.position));
        assert_eq!(fake.methods(), ["GET"; 7]);
    }
}

#[test]
fn derived_restore_binds_the_book_id_and_rechecks_the_supplied_bytes() {
    let local = local();
    let id = Publication::open(BOOK).unwrap().book_id();
    let other = BookId::from_key("0000000000000000").unwrap();
    let mut store = MemoryProgressStore::default();
    store.save(id, local.position).unwrap();
    let mut fake = Fake::default();
    let mut client = fake.client(Service::BookOrbit, (0..3).map(|_| record(REMOTE, 110)));
    for (key, bytes) in [(other, BOOK), (id, b"changed".as_slice())] {
        let preview = client.pull_epub(&local, BOOK).unwrap();
        assert!(matches!(
            preview.apply_remote(&local, key, bytes, &mut store),
            Err(RestoreError::Review(Error::WrongDocument))
        ));
    }
    assert_eq!(store.load(id).unwrap(), Some(local.position));
    assert_eq!(fake.methods(), ["GET"; 3]);
}

#[test]
fn derived_put_uses_the_reviewed_position_and_only_explicit_events_override_time() {
    for now in [false, true] {
        let mut local = local();
        if now {
            local.modified = 0;
        }
        let original = local.clone();
        let mut fake = Fake::default();
        let mut client = fake.client(
            Service::BookOrbit,
            [
                response(200, json!({})),
                response(200, json!({})),
                response(200, json!({"document": DIGEST, "timestamp": 201})),
            ],
        );
        let preview = client.pull_epub(&local, BOOK).unwrap();
        let result = if now {
            preview.publish_now(&local, 200)
        } else {
            preview.decide(&local, Decision::PushLocal)
        };
        assert_eq!(result, Ok(Outcome::Acknowledged { timestamp: 201 }));
        assert_eq!(local, original);
        assert_eq!(fake.methods(), ["GET", "GET", "PUT"]);
        let sent: Value = serde_json::from_slice(&fake.sent[2].body).unwrap();
        assert_eq!(sent["document"], DIGEST);
        assert_eq!(sent["percentage"], EXPECTED_FRACTION);
        assert_eq!(sent["timestamp"], if now { 200 } else { 100 });
        let pointer = sent["progress"].as_str().unwrap();
        assert!(pointer.contains("DocFragment[3]"));
        assert_eq!(xpointer::resolve(BOOK, pointer), Some(local.position));
    }
}

#[test]
fn manual_reviews_cannot_publish_synthetic_or_approximate_evidence_as_real() {
    for evidence in [Evidence::Approximate, Evidence::Synthetic] {
        for suspect in [local().position, SEA] {
            let (local, mut map) = sample();
            for passage in &mut map.entries {
                passage.evidence = if passage.position == suspect {
                    evidence
                } else {
                    Evidence::ClientVerified
                };
            }
            let mut fake = Fake::default();
            let mut client = fake.client(Service::BookOrbit, (0..2).map(|_| record(REMOTE, 90)));
            let preview = client.pull(&local, &map).unwrap();
            assert_eq!(preview.publish_now(&local, 200), Err(Error::ReviewOnly));
            if evidence == Evidence::Approximate {
                let preview = client.pull(&local, &map).unwrap();
                assert_eq!(
                    preview.decide(&local, Decision::PushLocal),
                    Err(Error::ReviewOnly)
                );
            }
            assert!(fake.methods().iter().all(|method| *method == "GET"));
        }
    }
}

#[test]
fn publish_now_checks_event_both_snapshots_and_receipt() {
    let (local, mut map) = sample();
    // Simulate trusted manual captures, independently of the EPUB resolver.
    for passage in &mut map.entries {
        passage.evidence = Evidence::ClientVerified;
    }
    let mut fake = Fake::default();
    let mut client = fake.client(
        Service::BookOrbit,
        [
            record(REMOTE, 90),
            record(REMOTE, 90),
            record(REMOTE, 90),
            record(REMOTE, 91),
            record(REMOTE, 90),
            record(REMOTE, 90),
            response(200, json!({"document": "other", "timestamp": 201})),
        ],
    );
    let preview = client.pull(&local, &map).unwrap();
    assert_eq!(preview.publish_now(&local, 0), Err(Error::InvalidLocal));
    let mut changed = local.clone();
    changed.modified = 200;
    let preview = client.pull(&local, &map).unwrap();
    assert_eq!(preview.publish_now(&changed, 200), Err(Error::Changed));
    let preview = client.pull(&local, &map).unwrap();
    assert_eq!(preview.publish_now(&local, 200), Err(Error::Changed));
    let preview = client.pull(&local, &map).unwrap();
    assert_eq!(preview.publish_now(&local, 200), Err(Error::WrongDocument));
    assert_eq!(
        fake.methods(),
        ["GET", "GET", "GET", "GET", "GET", "GET", "PUT"]
    );
    let sent: Value = serde_json::from_slice(&fake.sent[6].body).unwrap();
    assert_eq!(sent["timestamp"], 200);
    assert_eq!(local.modified, 100);
}
