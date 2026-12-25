//! Host files with SD-like read limits. No network, physical card or credentials.
use super::{BOOK, Fake, LOCAL, REMOTE, Reply, record, response, sample};
use serde_json::{Value, json};
use sinopia_core::{
    EpubError, EpubLimits, ProgressStore, Publication, ReadAt, ReadingPosition, xpointer,
};
use sinopia_kosync::{
    Client, Decision, Document, Error, Evidence, Local, Outcome, Request, Sender, Service,
    TransportError,
};
use sinopia_storage::MemoryProgressStore;
use std::{
    cell::{Cell, RefCell},
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    process::{Command, Stdio},
};

fn limits() -> EpubLimits {
    EpubLimits {
        collected_chapter_bytes: 0,
        ..EpubLimits::embedded()
    }
}

struct Card {
    file: RefCell<File>,
    read: Cell<usize>,
    fail_next: Cell<bool>,
}

impl Card {
    fn new(file: File) -> Self {
        Self {
            file: RefCell::new(file),
            read: Cell::new(0),
            fail_next: Cell::new(false),
        }
    }

    fn tide() -> Self {
        Self::new(File::open("../../../examples/the-tide-clock.epub").unwrap())
    }
}

impl ReadAt for Card {
    type Error = io::Error;

    fn size(&self) -> io::Result<u64> {
        Ok(self.file.borrow().metadata()?.len())
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        assert!(buf.len() <= 512, "oversized storage request");
        if self.fail_next.replace(false) {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let mut file = self.file.borrow_mut();
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(buf)?;
        self.read.set(self.read.get() + buf.len());
        Ok(())
    }
}

#[test]
fn all_recorded_crengine_paths_on_sector_reads() {
    let card = Card::tide();
    let mut mapped = 0;
    let mut non_linear = 0;
    for row in include_str!("../../../interop/crengine.tsv")
        .lines()
        .skip(1)
    {
        let fields: Vec<_> = row.split('\t').collect();
        let pointer = fields[6];
        let resolved = xpointer::resolve_at(&card, pointer, limits(), || false).unwrap();
        if fields[4] == "-" {
            assert!(resolved.is_none(), "{row}");
            non_linear += 1;
            continue;
        }
        let expected = ReadingPosition {
            chapter: Some(fields[4].parse().unwrap()),
            byte_offset: fields[5].parse().unwrap(),
        };
        assert_eq!(resolved, Some(expected), "{row}");
        let canonical = xpointer::encode_at(&card, expected, limits(), || false)
            .unwrap()
            .unwrap();
        if fields[0] == "20260812" {
            assert_eq!(canonical, pointer);
        }
        assert_eq!(
            xpointer::resolve_at(&card, &canonical, limits(), || false),
            Ok(Some(expected))
        );
        mapped += 1;
    }
    assert_eq!((mapped, non_linear), (49, 4));
}

#[test]
fn seekable_review_restore_undo_and_explicit_push() {
    let card = Card::tide();
    let (local, _) = sample();
    let id = Publication::open(BOOK).unwrap().book_id();
    for service in [Service::KoSync, Service::BookOrbit] {
        let mut store = MemoryProgressStore::default();
        store.save(id, local.position).unwrap();
        let mut fake = Fake::default();
        let mut client = fake.client(
            service,
            [
                record(REMOTE, 110),
                record(REMOTE, 110),
                record(REMOTE, 90),
                record(REMOTE, 90),
                response(
                    200,
                    json!({"document":local.document.digest(),"timestamp":120}),
                ),
            ],
        );
        let review = client
            .pull_epub_at(&local, &card, limits(), || false)
            .unwrap();
        let incoming = review.incoming().unwrap();
        assert_eq!(incoming.evidence, Evidence::EpubDerived);
        assert!(incoming.text.starts_with("sea went missing"));
        let target = incoming.position;
        assert_eq!(review.outgoing().unwrap().pointer, LOCAL);
        let undo = review
            .apply_remote_at(&local, id, &card, limits(), || false, &mut store)
            .unwrap()
            .unwrap();
        assert_eq!(store.load(id).unwrap(), Some(target));
        undo.undo_at(target, &card, limits(), || false, &mut store)
            .unwrap();
        assert_eq!(store.load(id).unwrap(), Some(local.position));
        let review = client
            .pull_epub_at(&local, &card, limits(), || false)
            .unwrap();
        assert_eq!(
            review.decide(&local, Decision::PushLocal),
            Ok(Outcome::Acknowledged { timestamp: 120 })
        );
        assert_eq!(fake.methods(), ["GET", "GET", "GET", "GET", "PUT"]);
        let sent: Value = serde_json::from_slice(&fake.sent[4].body).unwrap();
        assert_eq!(sent["progress"], LOCAL);
    }
}

#[test]
fn cancellation_and_read_faults_cannot_become_estimates() {
    let card = Card::tide();
    let (local, _) = sample();
    let mut fake = Fake::default();
    let mut client = fake.client(Service::BookOrbit, []);
    assert_eq!(
        client
            .pull_epub_at(&local, &card, limits(), || card.read.get() >= 1024)
            .err(),
        Some(Error::Transport(TransportError::Cancelled))
    );
    assert_eq!(card.read.get(), 1024);
    assert!(fake.sent.is_empty());

    struct Interrupt<'a>(&'a Card);
    impl Sender for Interrupt<'_> {
        fn send(&mut self, request: Request) -> Reply {
            assert_eq!(request.method, "GET");
            self.0.fail_next.set(true);
            record(REMOTE, 110)
        }
    }
    let mut client = Client::loopback(
        Interrupt(&card),
        8787,
        Service::BookOrbit,
        "test",
        "test",
        "sim",
        "sim",
    )
    .unwrap();
    assert_eq!(
        client.pull_epub_at(&local, &card, limits(), || false).err(),
        Some(Error::InvalidLocal)
    );
}

#[test]
fn ambiguous_pointer_allows_only_confirmed_local_estimate() {
    let card = Card::tide();
    let (local, _) = sample();
    let mut fake = Fake::default();
    let mut client = fake.client(
        Service::BookOrbit,
        [response(
            200,
            json!({
                "document":local.document.digest(),
                "progress":"/body/DocFragment[2]/body/p/text().0",
                "percentage":54.0 / 1880.0,
                "timestamp":110,
            }),
        )],
    );
    let review = client
        .pull_epub_at(&local, &card, limits(), || false)
        .unwrap();
    let incoming = review.incoming().unwrap();
    assert_eq!(incoming.evidence, Evidence::Approximate);
    assert!(incoming.pointer.is_empty());
    assert!(incoming.text.starts_with("sea went missing"));
    assert_eq!(
        review.decide(&local, Decision::PushLocal),
        Err(Error::ReviewOnly)
    );
    assert_eq!(fake.methods(), ["GET"]);
}

#[test]
fn large_file_does_not_scale_the_conversion_heap() {
    // Generate outside the measurement. A >1 MiB expanded chapter checks
    // highly compressed input and a large unrelated entry detects full reads.
    let path = std::env::temp_dir().join(format!("sinopia-xpointer-{}.epub", std::process::id()));
    let output = File::create_new(&path).unwrap();
    let status = Command::new("python3").args(["-c",r#"
import sys, zipfile
with zipfile.ZipFile(sys.stdout.buffer, "w") as z:
    z.writestr("META-INF/container.xml", "<container><rootfiles><rootfile full-path='book.opf'/></rootfiles></container>")
    z.writestr("book.opf", "<package><manifest><item id='c' href='c.xhtml' media-type='application/xhtml+xml'/></manifest><spine><itemref idref='c'/></spine></package>")
    z.writestr("c.xhtml", "<html><body><p>start</p><p>" + "word "*250000 + "end</p></body></html>",zipfile.ZIP_DEFLATED)
    z.writestr("unrelated.bin", bytes(4*1024*1024))
"#]).stdout(Stdio::from(output)).status().unwrap();
    let file = File::open(&path).unwrap();
    fs::remove_file(path).unwrap();
    assert!(status.success());
    let document = Document::fingerprint(&file).unwrap();
    let card = Card::new(file);
    assert_eq!(Document::fingerprint_at(&card, || false).unwrap(), document);
    let pointer = "/body[1]/DocFragment[1]/body[1]/p[1]/text()[1].0";
    let position = ReadingPosition {
        chapter: Some(0),
        byte_offset: 0,
    };
    let peak = allocation_counter::measure(|| {
        assert_eq!(
            xpointer::encode_at(&card, position, limits(), || false)
                .unwrap()
                .as_deref(),
            Some(pointer)
        );
        assert_eq!(
            xpointer::resolve_at(&card, pointer, limits(), || false),
            Ok(Some(position))
        );
    })
    .bytes_max;
    let local = Local {
        document,
        position,
        whole_book_fraction: 0.0,
        modified: 100,
    };
    let comparison_peak = allocation_counter::measure(|| {
        let mut fake = Fake::default();
        fake.replies.push_back(response(
            200,
            json!({
                "document": local.document.digest(), "progress": pointer, "percentage": 1.0
            }),
        ));
        assert_eq!(
            sinopia_kosync::compare_at(
                &mut fake,
                &mut *card.file.borrow_mut(),
                position,
                "fixture",
                "fixture-pass"
            ),
            Ok(sinopia_kosync::Comparison::Same)
        );
    })
    .bytes_max;
    println!("peak additional Rust heap for comparison: {comparison_peak} bytes");
    assert!(comparison_peak < 192 * 1024);
    let review_peak = allocation_counter::measure(|| {
        let mut fake = Fake::default();
        let mut client = fake.client(Service::BookOrbit, [response(200, json!({}))]);
        let review = client
            .pull_epub_at(&local, &card, limits(), || false)
            .unwrap();
        assert_eq!(review.outgoing().unwrap().pointer, pointer);
    })
    .bytes_max;
    println!(
        "peak additional Rust heap: conversion {peak}, review {review_peak}. Read {} bytes",
        card.read.get()
    );
    assert!(peak < 128 * 1024);
    assert!(review_peak < 192 * 1024);
    assert!(card.read.get() < 128 * 1024);

    // Include both reviews, the PUT and the verifying GET. Use an empty
    // server slot so the single large chapter is the only exact passage.
    let manual_peak = allocation_counter::measure(|| {
        use sinopia_kosync::manual::{Anchor,Confirmation,Outcome};
        let book = Publication::with_limits(xpointer::bounded(&card, &||false),limits()).unwrap().book_id();
        let here = Anchor {book, position, modified:100};
        let mut fake = Fake::default();
        let digest = local.document.digest();
        let pending = fake.client(Service::BookOrbit, [response(200,json!({}))])
            .manual_at(&card,here,||false).unwrap().detach();
        let mut client = fake.client(Service::BookOrbit,[
            response(200,json!({})),
            response(200,json!({"document":digest,"timestamp":100})),
            response(200,json!({"document":digest,"timestamp":100,"progress":pointer,"device_id":"local","percentage":0.0})),
        ]);
        assert_eq!(pending.confirm(&mut client,Confirmation::Publish,&card,||Some(here),||false),Ok(Outcome::Published{timestamp:100}));
    }).bytes_max;
    println!("peak additional Rust heap for manual transfer: {manual_peak} bytes");
    assert!(manual_peak < 192 * 1024);

    // After the last physical read, expanded blocks still poll cancellation.
    card.read.set(0);
    assert_eq!(
        xpointer::resolve_at(&card, pointer, limits(), || false),
        Ok(Some(position))
    );
    let all = card.read.get();
    card.read.set(0);
    let polls = Cell::new(0);
    let cancel = || {
        if card.read.get() == all {
            polls.set(polls.get() + 1);
        }
        polls.get() == 8
    };
    assert!(matches!(
        xpointer::resolve_at(&card, pointer, limits(), cancel),
        Err(EpubError::Storage(_))
    ));
    assert_eq!(polls.get(), 8);
}

#[test]
fn capture_validation_uses_sector_reads_and_honours_chapter_limits() {
    use sinopia_kosync::{MapError, verified_passages_at};
    let card = Card::tide();
    let map = concat!(
        "sinopia-kosync\t1\tclient-verified\t9ad7e5a436520384\tcb7cb42d05988b4a87504f2163a6af36\n",
        "chapter\tbyte\txpointer\texcerpt\n",
        "1\t439\t/fixture/b\tneed the other key\n",
        "0\t54\t/fixture/a\tsea went missing\n",
    );
    let read = |limits, stop| {
        verified_passages_at(map.as_bytes(), &card, limits, || card.read.get() >= stop)
    };
    let captures = read(EpubLimits::embedded(), usize::MAX).unwrap();
    assert_eq!(captures.entries[0].position.byte_offset, 439);
    assert_eq!(captures.entries[1].position.byte_offset, 54);
    assert_eq!(
        read(limits(), usize::MAX).err(),
        Some(MapError::Publication)
    );
    card.read.set(0);
    assert!(read(EpubLimits::embedded(), 512).is_err());
    assert_eq!(card.read.get(), 512);
}

#[path = "seekable/x4.rs"]
mod x4;

#[path = "seekable/manual.rs"]
mod manual;
