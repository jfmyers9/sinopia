//! Generated versions of the bundled book. Only the original book has
//! recorded crengine evidence. Use the same generator as the optional probe.
use super::*;
use sinopia_kosync::Document;
use std::process::Command;

const HERE: ReadingPosition = ReadingPosition {
    chapter: Some(1),
    byte_offset: 439,
};
const THERE: ReadingPosition = ReadingPosition {
    chapter: Some(1),
    byte_offset: 448,
};

fn variant(name: &str) -> Vec<u8> {
    let script = r#"
import check, io, sys
book = io.BytesIO()
check.wrapped(book, sys.argv[1])
sys.stdout.buffer.write(book.getvalue())
"#;
    let output = Command::new("python3")
        .current_dir("../interop")
        .args(["-B", "-c", script, name])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn saved(epub: &[u8], position: ReadingPosition) -> Anchor {
    Anchor {
        book: Publication::open(epub).unwrap().book_id(),
        position,
        modified: 100,
    }
}

fn progress(digest: &str, pointer: &str) -> Reply {
    // A deliberately misleading percentage cannot choose the passage.
    response(
        200,
        json!({"document":digest,"percentage":0.0,"progress":pointer,"timestamp":10}),
    )
}

#[test]
fn exact_wrapped_passages_restore_and_publish_with_their_own_fragment_and_digest() {
    let recorded = include_str!("../../../../../interop/crengine.tsv")
        .lines()
        .find_map(|row| row.strip_prefix("20240114\t24\tpage\t4\t1\t448\t"))
        .unwrap()
        .split_once('\t')
        .unwrap()
        .0;
    for (name, local, remote) in [
        ("wrapped", LOCAL, recorded),
        (
            "nested",
            "/body[1]/DocFragment[2]/body[1]/div[1]/section[1]/p[5]/text()[1].25",
            "/body/DocFragment[2]/body/div/section/p[5]/text().34",
        ),
    ] {
        let bytes = variant(name);
        let source = bytes.as_slice();
        let here = saved(source, HERE);
        let document = Document::fingerprint_at(&source, || false).unwrap();
        let digest = document.digest();
        assert_ne!(digest, DIGEST);
        if name == "nested" {
            // The old fragment now points to the non-linear Contents.
            assert_eq!(sinopia_core::xpointer::resolve(source, recorded), None);
        }
        for service in [Service::KoSync, Service::BookOrbit] {
            let mut peer = Fake::default();
            peer.replies
                .extend((0..4).map(|_| progress(digest, remote)));
            peer.replies
                .push_back(response(200, json!({"document":digest,"timestamp":100})));
            peer.replies.push_back(response(
                200,
                json!({
                    "document": digest, "timestamp": 100, "progress": local,
                    "percentage": 0.5, "device_id": "local"
                }),
            ));
            let mut first = client(&mut peer, service);
            let review = first.manual_at_detailed(&source, here, || false).unwrap();
            assert_eq!(review.local().pointer, local);
            assert!(review.local().text.starts_with("need the other key.”"));
            assert!(review.remote().unwrap().text.starts_with("other key.”"));
            let pending = review.detach();
            assert_eq!(pending.comparison(), Comparison::Ahead);
            drop(first);
            let mut fresh = client(&mut peer, service);
            assert_eq!(
                pending.confirm(&mut fresh, Restore, &source, || Some(here), || false),
                Ok(Outcome::RestoreCandidate {
                    target: THERE,
                    previous: HERE
                })
            );
            let review = fresh.manual_at(&source, here, || false).unwrap();
            assert_eq!(
                review.confirm(Publish, &source, || Some(here), || false),
                Ok(Outcome::Published { timestamp: 100 })
            );
            assert_eq!(peer.methods(), ["GET", "GET", "GET", "GET", "PUT", "GET"]);
            let put = &peer.sent[4];
            assert_eq!(progress_put(put), Some((service, digest)));
            assert_eq!(
                serde_json::from_slice::<Value>(&put.body).unwrap()["progress"],
                local
            );
        }
    }
}

#[test]
fn same_normalized_words_never_authorize_a_changed_edition_or_ambiguous_pointer() {
    let wrapped = variant("wrapped");
    let indented = variant("indented");
    let original = wrapped.as_slice();
    let changed = indented.as_slice();
    let chapter = |epub: &[u8]| {
        Publication::open(epub)
            .unwrap()
            .open_chapter(1)
            .unwrap()
            .unwrap()
    };
    assert_eq!(chapter(original).text(), chapter(changed).text());
    let here = saved(original, HERE);
    let other = saved(changed, HERE);
    assert_ne!(here.book, other.book);
    let key = Document::fingerprint_at(&original, || false).unwrap();
    let edited = Document::fingerprint_at(&changed, || false).unwrap();
    assert_ne!(key, edited);
    let mut peer = Fake::default();
    peer.replies.extend([
        progress(key.digest(), "/body/DocFragment[3]/body/p[5]/text().34"),
        progress(key.digest(), LOCAL),
        progress(edited.digest(), LOCAL),
        progress(edited.digest(), "/body/DocFragment[3]/body/p/text().25"),
    ]);
    let mut client = client(&mut peer, Service::BookOrbit);
    let review = client
        .manual_at_detailed(&original, here, || false)
        .unwrap();
    assert_eq!(
        review.confirm(Publish, &changed, || Some(here), || false),
        Err(Rejected(Error::WrongDocument))
    );
    assert_eq!(
        client.manual_at_detailed(&changed, other, || false).err(),
        Some(ReviewError::LocalUnmapped)
    );
    // A different, exactly representable chapter allows a GET. Both the
    // old digest and the new digest with an unsafe pointer must be blocked.
    let safe = saved(
        changed,
        ReadingPosition {
            chapter: Some(0),
            byte_offset: 0,
        },
    );
    for error in [
        ReviewError::Other(Error::WrongDocument),
        ReviewError::RemoteUnmapped,
        ReviewError::RemoteUnmapped,
    ] {
        assert_eq!(
            client.manual_at_detailed(&changed, safe, || false).err(),
            Some(error)
        );
    }
    assert_eq!(peer.methods(), ["GET"; 4]);
}
