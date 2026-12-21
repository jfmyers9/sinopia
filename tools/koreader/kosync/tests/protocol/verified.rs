//! Simulated human attestations for offline tests only. No KOReader captures.
use super::{BOOK, DIGEST, Fake, LOCAL, REMOTE, record, response, sample};
use serde_json::{Value, json};
use sinopia_core::{ProgressStore, Publication, ReadingPosition};
use sinopia_kosync::{
    Decision, Document, Error, Evidence, MapError, Outcome, Service, verified_passages,
};
use sinopia_storage::MemoryProgressStore;
use std::io::{self, Cursor, Read};

const HEADER: &str = "sinopia-kosync\t1\tclient-verified\t9ad7e5a436520384\tcb7cb42d05988b4a87504f2163a6af36\nchapter\tbyte\txpointer\texcerpt\n";
const FIRST: &str = "0\t54\t/body/DocFragment[2]/body/p[1]/em/text().0\tsea went missing";
const SECOND: &str =
    "1\t439\t/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].25\tneed the other key";

fn rejects(text: &str, error: MapError) {
    assert_eq!(verified_passages(text.as_bytes(), BOOK).err(), Some(error));
}

#[test]
fn simulated_attestation_supports_explicit_restore_undo_and_push_only_for_known_pairs() {
    let data = format!("{HEADER}{FIRST}\n{SECOND}\n");
    let map = verified_passages(data.as_bytes(), BOOK).unwrap();
    assert_eq!(map.document.digest(), DIGEST);
    assert!(
        map.entries
            .iter()
            .all(|p| p.evidence == Evidence::ClientVerified)
    );
    let (local, _) = sample();
    let target = ReadingPosition {
        chapter: Some(0),
        byte_offset: 54,
    };
    let id = Publication::open(BOOK).unwrap().book_id();
    for service in [Service::KoSync, Service::BookOrbit] {
        let mut store = MemoryProgressStore::default();
        store.save(id, local.position).unwrap();
        let mut fake = Fake::default();
        let mut client = fake.client(
            service,
            [
                record("/body/unknown", 110),
                record(REMOTE, 110),
                record(REMOTE, 110),
                record(REMOTE, 110),
                record(REMOTE, 110),
                response(200, json!({"document": DIGEST, "timestamp": 111})),
            ],
        );
        let unknown = client.pull(&local, &map).unwrap();
        assert_eq!(
            unknown.decide(&local, Decision::UseRemote),
            Err(Error::ReviewOnly)
        );
        let preview = client.pull(&local, &map).unwrap();
        assert_eq!(preview.incoming().unwrap().position, target);
        assert_eq!(preview.outgoing().unwrap().pointer, LOCAL);
        assert_eq!(store.load(id).unwrap(), Some(local.position));
        let undo = preview
            .apply_remote(&local, id, BOOK, &mut store)
            .unwrap()
            .unwrap();
        assert_eq!(store.load(id).unwrap(), Some(target));
        undo.undo(target, BOOK, &mut store).unwrap();
        assert_eq!(store.load(id).unwrap(), Some(local.position));
        let preview = client.pull(&local, &map).unwrap();
        assert_eq!(
            preview.decide(&local, Decision::PushLocal),
            Ok(Outcome::Acknowledged { timestamp: 111 })
        );
        assert_eq!(fake.methods(), ["GET", "GET", "GET", "GET", "GET", "PUT"]);
        let body: Value = serde_json::from_slice(&fake.sent.last().unwrap().body).unwrap();
        assert_eq!(body["progress"], LOCAL);
    }
}

#[test]
fn requires_version_attestation_columns_and_both_file_identifiers() {
    rejects(include_str!("../../../synthetic.tsv"), MapError::Header);
    let valid = format!("{HEADER}{FIRST}");
    for bad in [
        valid.replace("sinopia-kosync", "other"),
        valid.replace("\t1\t", "\t2\t"),
        valid.replace("client-verified", "synthetic"),
        valid.replace("client-verified\t", ""),
        valid.replace("excerpt", "passage"),
    ] {
        rejects(&bad, MapError::Header);
    }
    rejects(HEADER, MapError::Empty);
    rejects(&valid.replace("9ad7", "0ad7"), MapError::WrongBook);
    rejects(&valid.replace("9ad7", "9AD7"), MapError::WrongBook);
    rejects(
        &valid.replace(DIGEST, &"0".repeat(32)),
        MapError::WrongDocument,
    );
    let mut changed = BOOK.to_vec();
    changed[10] ^= 1;
    assert_eq!(
        Publication::open(changed.as_slice()).unwrap().book_id(),
        Publication::open(BOOK).unwrap().book_id()
    );
    assert_eq!(
        verified_passages(valid.as_bytes(), &changed).err(),
        Some(MapError::WrongDocument)
    );
}

#[test]
fn interleaved_chapters_preserve_capture_order_and_exact_utf8_bytes() {
    let data = format!(
        "{HEADER}{SECOND}\n{FIRST}\n1\t16\t/body/p/text().0\t“Dad,” she\n0\t0\t/body/h1\tThe Harbour Bell"
    );
    let map = verified_passages(data.replace('\n', "\r\n").as_bytes(), BOOK).unwrap();
    let offsets: Vec<_> = map.entries.iter().map(|p| p.position.byte_offset).collect();
    assert_eq!(offsets, [439, 54, 16, 0]);
    assert_eq!(map.entries[2].text, "“Dad,” she");
    for (chapter, offset) in [(1, 17), (0, 642), (3, 0), (1, u64::MAX)] {
        rejects(
            &format!("{HEADER}{FIRST}\n{chapter}\t{offset}\t/body/p\tword"),
            MapError::InvalidAnchor(4),
        );
    }
    for bad in [
        "The Harbour Bell",
        "Sea went missing",
        "sea  went",
        "sea went missing ",
    ] {
        rejects(
            &format!("{HEADER}{SECOND}\n0\t54\t/body/p\t{bad}"),
            MapError::ExcerptMismatch(4),
        );
    }
}

#[test]
fn duplicates_in_either_direction_reject_the_whole_map() {
    let prefix = format!("{HEADER}{FIRST}\n{SECOND}\n");
    rejects(&format!("{prefix}{FIRST}"), MapError::DuplicatePointer(5));
    rejects(
        &format!("{prefix}0\t0\t{REMOTE}\tThe Harbour Bell"),
        MapError::DuplicatePointer(5),
    );
    rejects(
        &format!("{prefix}0\t54\t/body/other\tsea"),
        MapError::DuplicatePosition(5),
    );
}

#[test]
fn malformed_rows_and_controls_never_become_verified() {
    for bad in [
        "",
        "0\t54\t/body",
        "0\t54\t/body\tsea\textra",
        "+0\t54\t/body\tsea",
        "0\t054\t/body\tsea",
        "0\t-1\t/body\tsea",
        "0\t54\t\tsea",
        "0\t54\t42\tsea",
        "0\t54\t/body//p\tsea",
        "0\t54\t/b ody\tsea",
        "0\t54\t/body\u{1b}\tsea",
        "0\t54\t/body\t ",
        "0\t54\t/body\tsea\0",
        "0\t54\t/body\tsea\rwent",
    ] {
        rejects(
            &format!("{HEADER}{FIRST}\n{bad}\n"),
            MapError::InvalidRow(4),
        );
    }
    let mut broken = format!("{HEADER}{FIRST}").into_bytes();
    broken.push(0xff);
    assert_eq!(
        verified_passages(broken.as_slice(), BOOK).err(),
        Some(MapError::Encoding)
    );
}

#[test]
fn limits_include_exact_boundaries_and_one_byte_oversize_probe() {
    let book = Publication::open(BOOK).unwrap();
    let chapter = book.open_chapter(0).unwrap().unwrap();
    let mut data = HEADER.to_owned();
    for (byte, c) in chapter
        .text()
        .char_indices()
        .filter(|(_, c)| !c.is_whitespace())
        .take(256)
    {
        data.push_str(&format!("0\t{byte}\t/body/p/text().{byte}\t{c}\n"));
    }
    assert_eq!(
        verified_passages(data.as_bytes(), BOOK)
            .unwrap()
            .entries
            .len(),
        256
    );
    rejects(&format!("{data}{SECOND}"), MapError::TooLarge);
    let pointer = format!("/{}", "x".repeat(1023));
    let row = format!("{HEADER}0\t0\t{pointer}\tThe");
    assert!(verified_passages(row.as_bytes(), BOOK).is_ok());
    rejects(
        &row.replace(&pointer, &format!("{pointer}x")),
        MapError::InvalidRow(3),
    );
    rejects(
        &format!("{HEADER}0\t0\t/body\t{}", "x".repeat(513)),
        MapError::InvalidRow(3),
    );

    let mut padded = HEADER.to_owned();
    let mut remaining = 65536 - data.len();
    for line in data[HEADER.len()..].lines() {
        let extra = remaining.min(512);
        padded.push_str(&line.replace("/body/", &format!("/body{}/", "p".repeat(extra))));
        remaining -= extra;
        padded.push('\n');
    }
    assert_eq!(padded.len(), 65536);
    assert!(verified_passages(padded.as_bytes(), BOOK).is_ok());
    let mut stream = Cursor::new(format!("{padded}extra"));
    assert_eq!(
        verified_passages(&mut stream, BOOK).err(),
        Some(MapError::TooLarge)
    );
    assert_eq!(stream.position(), 65537);
}

#[test]
fn read_error_after_a_valid_prefix_and_damaged_mapped_chapter_fail_closed() {
    struct Fails;
    impl Read for Fails {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("private file name"))
        }
    }
    let data = format!("{HEADER}{FIRST}\n");
    let err = verified_passages(data.as_bytes().chain(Fails), BOOK)
        .err()
        .unwrap();
    assert_eq!(err, MapError::Read(io::ErrorKind::Other));
    assert!(!err.to_string().contains("private"));
    let mut damaged = BOOK.to_vec();
    damaged[2048] ^= 1; // Outside the fingerprint samples, in the third chapter.
    assert_eq!(
        Document::fingerprint(Cursor::new(&damaged))
            .unwrap()
            .digest(),
        DIGEST
    );
    let rows = format!("{data}2\t0\t/body/h1\tThe Other Key");
    assert_eq!(
        verified_passages(rows.as_bytes(), &damaged).err(),
        Some(MapError::Publication)
    );
}
