use super::*;
use std::fs;

struct Card(PathBuf);

impl Card {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "sinopia-marks-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> PathBuf {
        self.0.join(format!("annotations/{}.marks", id()))
    }

    fn load(&self) -> Marks {
        Marks::load(&self.0, id()).unwrap()
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn id() -> BookId {
    BookId::from_key("0123456789abcdef").unwrap()
}

fn mark(byte_offset: u64, end: Option<u64>) -> Mark {
    Mark {
        start: ReadingPosition {
            chapter: Some(3),
            byte_offset,
        },
        end,
        excerpt: "Crème brûlée — 海".to_owned(),
    }
}

#[test]
fn ordered_ranges_round_trip_and_same_start_bookmark_is_distinct() {
    let card = Card::new();
    let mut book = card.load();
    assert!(book.entries().is_empty());
    assert!(!card.0.join("annotations").exists());
    let mut earlier = mark(500, None);
    earlier.start.chapter = Some(1);
    let mut expected = vec![
        earlier,
        mark(10, None),
        mark(10, Some(14)),
        mark(10, Some(16)),
        mark(42, None),
    ];
    for m in expected.iter().rev() {
        book.add(m.clone()).unwrap();
    }
    let mut duplicate = expected[2].clone();
    duplicate.excerpt.clear();
    assert_eq!(
        book.add(duplicate).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(book.entries(), expected);
    assert_eq!(card.load().entries(), expected);

    let other_id = BookId::from_key("0123456789abcdee").unwrap();
    let mut other = Marks::load(&card.0, other_id).unwrap();
    assert!(other.entries().is_empty());
    let mut plain = mark(0, None);
    plain.start.chapter = None;
    other.add(plain.clone()).unwrap();
    book.remove(2).unwrap();
    expected.remove(2);
    assert_eq!(card.load().entries(), expected);
    assert_eq!(Marks::load(&card.0, other_id).unwrap().entries(), [plain]);
}

#[test]
fn strict_input_and_full_record_limit_preserve_the_previous_commit() {
    let card = Card::new();
    let mut book = card.load();
    let mut oversized = mark(1, None);
    oversized.excerpt = "é".repeat(MAX_EXCERPT_BYTES / 2 + 1);
    for bad in [
        mark(12, Some(12)),
        mark(12, Some(0)),
        mark(12, Some(11)),
        mark(u64::MAX, None),
        oversized,
    ] {
        assert_eq!(book.add(bad).unwrap_err().kind(), ErrorKind::InvalidInput);
    }
    assert_eq!(
        book.remove(usize::MAX).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert!(!card.path().exists());
    for i in 0..MAX_MARKS {
        let mut m = mark(i as u64, None);
        m.excerpt = "海".repeat(MAX_EXCERPT_BYTES / 3);
        m.excerpt.reserve(8192);
        book.add(m).unwrap();
    }
    assert!(
        book.entries()
            .iter()
            .all(|m| m.excerpt.capacity() <= MAX_EXCERPT_BYTES)
    );
    let data = fs::read(card.path()).unwrap();
    assert_eq!(data.len(), record::MAX_BYTES);
    assert_eq!(
        book.add(mark(999, None)).unwrap_err().kind(),
        ErrorKind::StorageFull
    );
    assert_eq!(fs::read(card.path()).unwrap(), data);
    assert_eq!(card.load().entries(), book.entries());
}

#[test]
fn interrupted_rotation_recovers_only_committed_entries_and_clear_stays_empty() {
    let card = Card::new();
    let mut book = card.load();
    book.add(mark(5, None)).unwrap();
    let path = card.path();
    let backup = path.with_extension("bak");
    // Complete but unpublished write, then power loss between renames.
    let stage = path.with_extension("tmp0");
    let pending = record::encode(id(), [mark(77, None)].iter()).unwrap();
    fs::write(&stage, &pending).unwrap();
    assert_eq!(card.load().entries(), book.entries());
    fs::rename(&path, &backup).unwrap();
    let mut recovered = card.load();
    assert!(!path.exists());
    assert_eq!(recovered.entries(), book.entries());
    recovered.remove(0).unwrap();
    assert!(card.load().entries().is_empty());
    assert_eq!(fs::read(&stage).unwrap(), pending);
    assert!(backup.is_file());
    assert!(book.remove(0).is_err());
    assert_eq!(book.entries(), [mark(5, None)]);
    assert!(card.load().entries().is_empty());
}

#[test]
fn foreign_truncated_or_corrupt_records_cannot_be_replaced() {
    let card = Card::new();
    let mut book = card.load();
    book.add(mark(5, None)).unwrap();
    book.add(mark(8, None)).unwrap();
    let path = card.path();
    let backup = path.with_extension("bak");
    let old = fs::read(&backup).unwrap();
    let valid = fs::read(&path).unwrap();
    let mut damaged = valid.clone();
    damaged[25] ^= 1;
    let foreign = record::encode(
        BookId::from_key("0000000000000000").unwrap(),
        book.entries().iter(),
    )
    .unwrap();
    for bad in [
        damaged,
        foreign,
        vec![],
        valid[..valid.len() - 1].to_vec(),
        vec![0; record::MAX_BYTES + 1],
    ] {
        fs::write(&path, &bad).unwrap();
        assert!(matches!(Marks::load(&card.0, id()), Err(e) if e.kind() == ErrorKind::InvalidData));
        assert!(book.remove(1).is_err());
        assert_eq!(book.entries().len(), 2);
        assert_eq!(fs::read(&path).unwrap(), bad);
        assert_eq!(fs::read(&backup).unwrap(), old);
        fs::write(&path, &valid).unwrap();
        fs::write(&backup, &bad).unwrap();
        assert_eq!(card.load().entries(), book.entries());
        assert!(book.add(mark(9, None)).is_err());
        assert_eq!(fs::read(&backup).unwrap(), bad);
        fs::write(&backup, &old).unwrap();
    }
}

#[test]
fn failed_staging_and_stale_handles_do_not_lose_edits() {
    let card = Card::new();
    let mut book = card.load();
    let mut stale = card.load();
    book.add(mark(12, None)).unwrap();
    assert!(stale.add(mark(2, None)).is_err());
    assert!(stale.entries().is_empty());
    let path = card.path();
    for i in 0..8 {
        fs::write(path.with_extension(format!("tmp{i}")), b"partial").unwrap();
    }
    assert!(book.remove(0).is_err());
    assert!(book.add(mark(7, None)).is_err());
    assert_eq!(book.entries(), [mark(12, None)]);
    assert_eq!(card.load().entries(), book.entries());
    fs::remove_file(path.with_extension("tmp7")).unwrap();
    book.remove(0).unwrap();
    assert!(card.load().entries().is_empty());
}

#[cfg(unix)]
#[test]
fn linked_directory_or_record_cannot_redirect_a_save() {
    use std::os::unix::fs::symlink;
    let card = Card::new();
    let mut book = card.load();
    let unrelated = card.0.join("progress.position");
    fs::write(&unrelated, b"personal").unwrap();
    let dir = card.0.join("annotations");
    symlink(&card.0, &dir).unwrap();
    assert!(book.add(mark(1, None)).is_err());
    fs::remove_file(&dir).unwrap();
    book.add(mark(2, None)).unwrap();
    let backup = card.path().with_extension("bak");
    symlink(&unrelated, &backup).unwrap();
    assert!(book.remove(0).is_err());
    fs::remove_file(&backup).unwrap();
    fs::hard_link(&unrelated, &backup).unwrap();
    assert!(book.remove(0).is_err());
    assert_eq!(fs::read(unrelated).unwrap(), b"personal");
    assert_eq!(card.load().entries(), book.entries());
}

#[test]
fn exchange_copies_only_new_ranges_in_one_rotation_and_rejects_stale_writes() {
    let card = Card::new();
    let mut target = card.load();
    target.add(mark(4, None)).unwrap();
    let mut source = Marks::load(&card.0.join("reader"), id()).unwrap();
    let mut other_caption = mark(4, None);
    other_caption.excerpt = "different page".into();
    source.add(other_caption).unwrap();
    source.add(mark(4, Some(9))).unwrap();
    source.add(mark(1, None)).unwrap();
    assert_eq!(target.additions_from(&source).unwrap(), 2);
    assert!(!card.path().with_extension("bak").exists());
    let mut stale = card.load();
    assert_eq!(target.import_from(&source).unwrap(), 2);
    let expected = [mark(1, None), mark(4, None), mark(4, Some(9))];
    assert_eq!(card.load().entries(), expected);
    assert_eq!(
        stale.import_from(&source).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(target.import_from(&source).unwrap(), 0);
    assert_eq!(
        record::decode(id(), &fs::read(card.path().with_extension("bak")).unwrap()).unwrap(),
        [mark(4, None)]
    );
    let wrong = Marks::load(&card.0, BookId::for_text("different")).unwrap();
    assert_eq!(
        target.import_from(&wrong).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    for i in 0..MAX_MARKS - 1 {
        source.add(mark(10 + i as u64, None)).unwrap();
        if source.entries().len() == MAX_MARKS {
            break;
        }
    }
    target.add(mark(100, None)).unwrap();
    let before = fs::read(card.path()).unwrap();
    assert_eq!(
        target.import_from(&source).unwrap_err().kind(),
        ErrorKind::StorageFull
    );
    assert_eq!(fs::read(card.path()).unwrap(), before);
    assert_eq!(card.load().entries(), target.entries());
}

#[test]
fn reviewed_replacement_checks_capacity_duplicates_and_stale_records_before_writing() {
    let card = Card::new();
    let mut target = card.load();
    let mut stale = card.load();
    let entries = [mark(7, Some(8)), mark(7, None)];
    target.replace_with(&entries).unwrap();
    assert_eq!(target.entries(), [entries[1].clone(), entries[0].clone()]);
    let before = fs::read(card.path()).unwrap();
    assert!(stale.replace_with([&entries[0]]).is_err());
    assert!(target.replace_with([&entries[0], &entries[0]]).is_err());
    assert!(target.replace_with([&mark(7, Some(3))]).is_err());
    let many = (0..=MAX_MARKS)
        .map(|i| mark(i as u64, None))
        .collect::<Vec<_>>();
    assert_eq!(
        target.replace_with(&many).unwrap_err().kind(),
        ErrorKind::StorageFull
    );
    assert_eq!(fs::read(card.path()).unwrap(), before);
    target.replace_with([]).unwrap();
    assert!(card.load().entries().is_empty());
}

#[test]
fn empty_highlight_is_rejected_before_storage() {
    let frame = sinopia_core::Frame::new(480, 800, 384000).unwrap();
    let reader = TextReader::new(
        "A short passage.",
        sinopia_fonts::SERIF,
        &frame,
        sinopia_core::TextStyle::new(20),
    )
    .unwrap();
    let anchor = reader.position();
    assert!(super::mark(&reader, anchor, Some(anchor.byte_offset)).is_none());
    assert!(super::mark(&reader, anchor, None).is_some());
}
