use super::*;
use std::{
    format,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Card(PathBuf);

impl Card {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "sinopia-log-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn slot(&self, index: usize) -> PathBuf {
        self.0.join("Sinopia").join(FILES[index])
    }

    fn save(&self, start: usize, len: usize) {
        append(&self.0, &events(start, len)).unwrap();
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn events(start: usize, len: usize) -> Vec<Record> {
    (start..start + len)
        .map(|i| Record {
            ms: (i % 37) as u32, // elapsed time may reset between boots
            kind: Kind::from_code(1 + (i % 8) as u8).unwrap(),
            values: [i as u32, u32::MAX, 0, 0xfeed_babe],
        })
        .collect()
}

#[test]
fn only_valid_writes_create_state_and_clear_is_idempotent() {
    let card = Card::new();
    assert!(load(&card.0).unwrap().is_empty());
    for n in [0, BATCH + 1] {
        assert_eq!(
            append(&card.0, &events(0, n)).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    clear(&card.0).unwrap();
    assert!(!card.0.join("Sinopia").exists());
    card.save(0, BATCH);
    let first = fs::read(card.slot(0)).unwrap();
    assert_eq!(first.len(), HEADER + OVERHEAD + ENTRY * BATCH);
    card.save(BATCH, 1);
    let after = fs::read(card.slot(0)).unwrap();
    assert!(after.starts_with(&first));
    assert_eq!(after.len() - first.len(), OVERHEAD + ENTRY);
    assert_eq!(load(&card.0).unwrap(), events(0, BATCH + 1));
    let unrelated = card.0.join("Sinopia/x4diag.txt");
    fs::write(&unrelated, "on1\n").unwrap();
    clear(&card.0).unwrap();
    clear(&card.0).unwrap();
    assert_eq!(fs::read(unrelated).unwrap(), b"on1\n");
    assert!(load(&card.0).unwrap().is_empty());
}

#[test]
fn mixed_batches_rotate_without_splitting_and_keep_the_latest_records_in_order() {
    let card = Card::new();
    let mut count: usize = 0;
    for len in [31, 1, 15, 32, 7, 13, 32, 32].into_iter().cycle().take(96) {
        card.save(count, len);
        count += len;
        let kept = count.min(CAPACITY);
        assert_eq!(load(&card.0).unwrap(), events(count - kept, kept));
    }
    for index in [0, 1] {
        assert!(card.slot(index).metadata().unwrap().len() <= MAX_FILE as u64);
    }
    assert_eq!(fs::read_dir(card.0.join("Sinopia")).unwrap().count(), 2);
    clear(&card.0).unwrap();
    assert!(load(&card.0).unwrap().is_empty());
    card.save(8, 1);
    assert_eq!(load(&card.0).unwrap(), events(8, 1));
}

#[test]
fn all_interrupted_batch_suffixes_are_invisible_then_the_prefix_is_repaired() {
    let card = Card::new();
    card.save(0, 3);
    let prefix = card.slot(0).metadata().unwrap().len() as usize;
    card.save(3, BATCH);
    let file = card.slot(0);
    let mut segment = probe(&file, 0).unwrap().unwrap();
    // Cap the observed length at every byte of the full batch. The
    // underlying file still contains the suffix and must not be overread.
    for end in prefix..segment.bytes {
        segment.bytes = end;
        let mut seen = Vec::new();
        assert_eq!(segment.scan(|r| seen.push(r)).unwrap().end, prefix);
        assert_eq!(seen, events(0, 3));
    }
    File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_len((prefix + 200) as u64)
        .unwrap();
    assert_eq!(load(&card.0).unwrap(), events(0, 3));
    card.save(900, 1);
    let mut expected = events(0, 3);
    expected.extend(events(900, 1));
    assert_eq!(load(&card.0).unwrap(), expected);
    assert_eq!(
        file.metadata().unwrap().len() as usize,
        prefix + OVERHEAD + ENTRY
    );
}

#[test]
fn interrupted_rotation_preserves_an_entire_prior_history() {
    let card = Card::new();
    for i in 0..2 * CAPACITY / BATCH {
        card.save(i * BATCH, BATCH);
    }
    let expected = load(&card.0).unwrap();
    assert_eq!(expected, events(CAPACITY, CAPACITY));
    card.save(2 * CAPACITY, BATCH);
    let rotated = fs::read(card.slot(0)).unwrap();
    for cut in [
        0,
        1,
        4,
        8,
        HEADER - 1,
        HEADER,
        HEADER + 1,
        rotated.len() - 1,
    ] {
        fs::write(card.slot(0), &rotated[..cut]).unwrap();
        assert_eq!(load(&card.0).unwrap(), expected);
    }
    card.save(2 * CAPACITY, 2);
    assert_eq!(load(&card.0).unwrap(), events(CAPACITY + 2, CAPACITY));
}

#[test]
fn malformed_counts_kinds_checksums_and_untrusted_suffixes_are_never_decoded() {
    let card = Card::new();
    card.save(0, 1);
    let at = card.slot(0).metadata().unwrap().len() as usize;
    card.save(1, 2);
    card.save(3, 1);
    let full = fs::read(card.slot(0)).unwrap();
    for bad in [0, 33, 255] {
        let mut bytes = full.clone();
        bytes[at] = bad;
        fs::write(card.slot(0), bytes).unwrap();
        assert_eq!(load(&card.0).unwrap(), events(0, 1));
    }
    let mut bytes = full;
    bytes[at + 1 + ENTRY] = 255;
    fs::write(card.slot(0), &bytes).unwrap();
    assert_eq!(load(&card.0).unwrap(), events(0, 1));
    // Even a correct CRC cannot turn an unknown event code into an
    // exportable batch or allow decoding the valid record after it.
    let tail = at + 1 + 2 * ENTRY;
    let crc = checksum(0, at, &bytes[at..tail]);
    bytes[tail..tail + 4].copy_from_slice(&crc);
    fs::write(card.slot(0), bytes).unwrap();
    assert_eq!(load(&card.0).unwrap(), events(0, 1));
    File::options()
        .append(true)
        .open(card.slot(0))
        .unwrap()
        .write_all(b"unexpected raw bytes")
        .unwrap();
    assert_eq!(load(&card.0).unwrap(), events(0, 1));
    File::create(card.slot(0))
        .unwrap()
        .set_len(1 << 26)
        .unwrap();
    assert_eq!(load(&card.0).unwrap_err().kind(), ErrorKind::InvalidData);
    assert!(append(&card.0, &events(0, 1)).is_err());
    clear(&card.0).unwrap();
    assert!(load(&card.0).unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn reject_linked_directory_root_and_either_slot_before_mutation() {
    use std::os::unix::fs::symlink;
    let card = Card::new();
    let alias = Card::new();
    card.save(0, 2);
    let check = |root: &Path| {
        assert!(load(root).is_err());
        assert!(append(root, &events(2, 1)).is_err());
        assert!(clear(root).is_err());
    };
    symlink(&card.0, alias.0.join("root")).unwrap();
    check(&alias.0.join("root"));
    symlink(card.0.join("Sinopia"), alias.0.join("Sinopia")).unwrap();
    check(&alias.0);
    let external = card.0.join("other");
    fs::write(&external, b"unchanged").unwrap();
    for hard in [false, true] {
        if hard {
            fs::hard_link(&external, card.slot(1)).unwrap();
        } else {
            symlink(&external, card.slot(1)).unwrap();
        }
        check(&card.0);
        assert_eq!(fs::read(&external).unwrap(), b"unchanged");
        fs::remove_file(card.slot(1)).unwrap();
        assert_eq!(load(&card.0).unwrap(), events(0, 2));
    }
}

#[cfg(not(target_os = "espidf"))]
#[test]
fn maximum_segments_have_bounded_reads_and_heap_usage() {
    let card = Card::new();
    let mut total = 0;
    for index in 0..2 {
        for _ in 0..CAPACITY - 1 {
            card.save(total, 1);
            total += 1;
        }
        card.save(total, BATCH);
        total += BATCH;
        assert_eq!(card.slot(index).metadata().unwrap().len(), MAX_FILE as u64);
    }
    let expected = events(total - CAPACITY, CAPACITY);
    let reading = allocation_counter::measure(|| assert_eq!(load(&card.0).unwrap(), expected));
    let batch = events(total, BATCH);
    let writing = allocation_counter::measure(|| append(&card.0, &batch).unwrap());
    std::eprintln!(
        "diagnostics host peak bytes load={} append={}",
        reading.bytes_max,
        writing.bytes_max
    );
    assert!(reading.bytes_max < 10 * 1024 && writing.bytes_max < 4 * 1024);
    assert_eq!((reading.bytes_current, writing.bytes_current), (0, 0));
}

#[test]
fn interrupted_clear_never_revives_a_prior_generation() {
    let card = Card::new();
    for i in 0..=CAPACITY / BATCH {
        card.save(i * BATCH, BATCH);
    }
    let marker = card.0.join("Sinopia").join(CLEAR);
    File::create(&marker).unwrap().sync_all().unwrap();
    assert!(load(&card.0).unwrap().is_empty());
    fs::remove_file(card.slot(0)).unwrap();
    assert!(load(&card.0).unwrap().is_empty());
    card.save(42, 1);
    assert!(!marker.exists());
    assert_eq!(load(&card.0).unwrap(), events(42, 1));
}
