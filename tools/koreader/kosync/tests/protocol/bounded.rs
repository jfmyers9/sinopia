//! Protocol ceilings and sender-side limits, all in memory.
use super::{DIGEST, Fake, REMOTE, json, response, sample};
use sinopia_kosync::{
    BODY_LIMIT, Error, HEADER_LIMIT, MAX_HEADERS, Response, Service, TransportError,
};
use std::io::{self, Read};

#[test]
fn progress_reply_ignores_large_extension_without_building_a_json_tree() {
    // The response buffer belongs to the sender. Measure additional heap
    // during GET, decoding and the review only, excluding fixture setup.
    let (local, map) = sample();
    let reply = response(
        200,
        json!({
            "document": DIGEST, "percentage": 0.3, "progress": REMOTE,
            "extension": vec![0; 8000]
        }),
    );
    assert!((16_000..=BODY_LIMIT).contains(&reply.as_ref().unwrap().body.len()));
    let mut fake = Fake::default();
    let mut client = fake.client(Service::BookOrbit, [reply]);
    let peak = allocation_counter::measure(|| {
        let preview = client.pull(&local, &map).unwrap();
        assert_eq!(preview.incoming().unwrap().pointer, REMOTE);
    })
    .bytes_max;
    println!("additional Rust heap for progress GET: {peak} bytes");
    assert!(peak < BODY_LIMIT as u64);
}

#[test]
fn only_empty_object_with_json_whitespace_means_missing_progress() {
    let (local, map) = sample();
    for (body, valid) in [
        (&b" \r\n{\t } "[..], true),
        (b"{\x0c}", false),
        (b"{}{}", false),
        (b"{\"extra\":null}", false),
    ] {
        let mut fake = Fake::default();
        let mut client = fake.client(
            Service::KoSync,
            [Ok(Response {
                status: 200,
                headers: vec![],
                body: body.to_vec(),
            })],
        );
        let result = client.pull(&local, &map);
        if valid {
            assert!(result.unwrap().remote().is_none());
        } else {
            assert_eq!(result.err(), Some(Error::InvalidResponse));
        }
    }
}

#[test]
fn header_and_length_limits_precede_body_reads() {
    struct Unread;
    impl Read for Unread {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("must not read the body")
        }
    }
    for (headers, length) in [
        (vec![], Some(1025)),
        (vec![], Some(u64::MAX)),
        (vec![("a".into(), "b".repeat(HEADER_LIMIT))], None),
        (vec![("a".into(), String::new()); MAX_HEADERS + 1], None),
    ] {
        assert_eq!(
            Response::read_bounded(200, headers, Unread, length, 1024, || false).err(),
            Some(TransportError::TooLarge)
        );
    }
    assert_eq!(
        Response::read_bounded(200, vec![], Unread, None, 1024, || true).err(),
        Some(TransportError::Cancelled)
    );
}

#[test]
fn exact_body_limit_requires_eof_and_reads_at_most_one_extra_byte() {
    let body = vec![b' '; BODY_LIMIT + 10];
    let mut source = body.as_slice();
    assert_eq!(
        Response::read_bounded(200, vec![], &mut source, None, usize::MAX, || false).err(),
        Some(TransportError::TooLarge)
    );
    assert_eq!(source.len(), 9);
    let exact = Response::read_bounded(200, vec![], &body[..513], None, 513, || false).unwrap();
    assert_eq!(exact.body.len(), 513);
    assert_eq!(
        Response::read_bounded(200, vec![], &b"{}"[..], Some(1), 513, || false).err(),
        Some(TransportError::TooLarge)
    );
}
