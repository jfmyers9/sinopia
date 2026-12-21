//! The only trust override is a simulated, in-memory client capture in these tests.
use super::{BOOK, Fake, LOCAL, REMOTE, record, sample};
use sinopia_core::{
    BookId, Frame, ProgressStore, Publication, ReadingPosition, TextReader, TextStyle,
    controls::ReaderScreen,
};
use sinopia_kosync::{Error, Evidence, Local, Passage, Passages, RestoreError, Service, Undo};
use sinopia_storage::FileProgressStore;
use std::{fs, path::Path, rc::Rc};

const FONT: &[u8] =
    include_bytes!("../../../../../platforms/desktop/assets/fonts/LiberationSerif-Regular.ttf");
const TARGET: ReadingPosition = ReadingPosition {
    chapter: Some(0),
    byte_offset: 54,
};

fn book_id() -> BookId {
    Publication::open(BOOK).unwrap().book_id()
}

fn incoming(map: &mut Passages) -> &mut Passage {
    map.entries
        .iter_mut()
        .find(|p| p.pointer == REMOTE)
        .unwrap()
}

fn simulated_capture() -> (Local, Passages) {
    let (local, mut map) = sample();
    incoming(&mut map).evidence = Evidence::ClientVerified;
    (local, map)
}

fn reopen(
    directory: &Path,
    size: u16,
    expected: ReadingPosition,
    passage: &str,
) -> ReadingPosition {
    let mut store = FileProgressStore::new(directory);
    let book = Publication::open(BOOK).unwrap();
    let saved = book.saved_position(&mut store).unwrap().unwrap();
    assert_eq!(saved, expected);
    let frame = Frame::new(480, 800, 384000).unwrap();
    let reader =
        TextReader::from_publication(Rc::new(book), 0, FONT, &frame, TextStyle::new(size)).unwrap();
    let mut screen = ReaderScreen::new(reader, FONT, size);
    assert!(screen.restore(saved).unwrap());
    check_passage(&screen, expected, passage);
    screen.anchor()
}

fn check_passage(screen: &ReaderScreen<'_>, expected: ReadingPosition, passage: &str) {
    assert_eq!(screen.anchor(), expected);
    let reader = screen.reader();
    assert_eq!(reader.chapter_index(), expected.chapter.map(|i| i as usize));
    let byte = expected.byte_offset as usize;
    assert!(reader.page_range().contains(&byte));
    let offset = byte - reader.page_range().start;
    assert!(reader.page_text()[offset..].starts_with(passage));
}

#[test]
fn file_store_reopens_at_the_reviewed_passage_then_the_original_after_undo() {
    let dir = std::env::temp_dir().join(format!("sinopia-kosync-restore-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for service in [Service::KoSync, Service::BookOrbit] {
        let (local, map) = simulated_capture();
        let mut fake = Fake::default();
        let mut client = fake.client(service, [record(REMOTE, 110), record(REMOTE, 110)]);
        let undo = {
            let mut store = FileProgressStore::new(&dir);
            store.save(book_id(), local.position).unwrap();
            let preview = client.pull(&local, &map).unwrap();
            assert!(
                preview
                    .incoming()
                    .unwrap()
                    .text
                    .starts_with("sea went missing")
            );
            preview
                .apply_remote(&local, book_id(), BOOK, &mut store)
                .unwrap()
                .unwrap()
        };
        let live = reopen(&dir, 32, TARGET, "sea went missing");
        undo.undo(live, BOOK, &mut FileProgressStore::new(&dir))
            .unwrap();
        reopen(&dir, 18, local.position, "need the other key");
        assert_eq!(fake.methods(), ["GET", "GET"]);
    }
    fs::remove_file(dir.join(format!("{}.position", book_id()))).unwrap();
    fs::remove_dir(dir).unwrap();
}

// Record write attempts, including failed writes. Fail before mutating a record.
struct Store {
    book: BookId,
    saved: Option<ReadingPosition>,
    writes: usize,
    fail_load: bool,
    fail_save: bool,
}

impl Store {
    fn new(local: &Local) -> Self {
        Self {
            book: book_id(),
            saved: Some(local.position),
            writes: 0,
            fail_load: false,
            fail_save: false,
        }
    }
}

impl ProgressStore for Store {
    type Error = &'static str;

    fn load(&self, book: BookId) -> Result<Option<ReadingPosition>, Self::Error> {
        assert_eq!(book, self.book);
        if self.fail_load {
            return Err("read");
        }
        Ok(self.saved)
    }

    fn save(&mut self, book: BookId, position: ReadingPosition) -> Result<(), Self::Error> {
        assert_eq!(book, self.book);
        self.writes += 1;
        if self.fail_save {
            return Err("write");
        }
        self.saved = Some(position);
        Ok(())
    }
}

type Failure = RestoreError<&'static str>;

fn apply(local: &Local, map: &Passages, store: &mut Store) -> Result<Option<Undo>, Failure> {
    let mut fake = Fake::default();
    let mut client = fake.client(Service::KoSync, [record(REMOTE, 110), record(REMOTE, 110)]);
    let preview = client.pull(local, map).unwrap();
    let result = preview.apply_remote(local, book_id(), BOOK, store);
    assert!(fake.methods().iter().all(|method| *method == "GET"));
    result
}

#[test]
fn same_anchor_synthetic_and_ambiguous_cannot_write() {
    let (local, mut map) = sample();
    let mut store = Store::new(&local);
    let mut fake = Fake::default();
    let mut client = fake.client(Service::BookOrbit, [record(LOCAL, 110)]);
    let same = client.pull(&local, &map).unwrap();
    assert!(
        same.apply_remote(&local, book_id(), BOOK, &mut store)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        apply(&local, &map, &mut store).unwrap_err(),
        Failure::Review(Error::ReviewOnly)
    );
    incoming(&mut map).evidence = Evidence::ClientVerified;
    map.entries.push(Passage {
        pointer: "other pointer".into(),
        position: TARGET,
        text: "sea went missing".into(),
        evidence: Evidence::ClientVerified,
    });
    assert_eq!(
        apply(&local, &map, &mut store).unwrap_err(),
        Failure::Review(Error::ReviewOnly)
    );
    assert_eq!(store.writes, 0);
}

#[test]
fn invalid_utf8_offsets_chapters_passages_and_undo_anchors_cannot_write() {
    let (mut local, mut map) = simulated_capture();
    let mut store = Store::new(&local);
    for (chapter, byte_offset) in [(1, 17), (0, 642), (3, 0), (1, u64::MAX)] {
        incoming(&mut map).position = ReadingPosition {
            chapter: Some(chapter),
            byte_offset,
        };
        assert_eq!(
            apply(&local, &map, &mut store).unwrap_err(),
            Failure::InvalidAnchor
        );
    }
    incoming(&mut map).position = TARGET;
    incoming(&mut map).text = "different sentence".into();
    assert_eq!(
        apply(&local, &map, &mut store).unwrap_err(),
        Failure::PassageMismatch
    );
    local.position.byte_offset = 17;
    store.saved = Some(local.position);
    assert_eq!(
        apply(&local, &map, &mut store).unwrap_err(),
        Failure::InvalidAnchor
    );
    assert_eq!(store.writes, 0);
}

#[test]
fn stale_preview_or_changed_persisted_position_never_writes() {
    let (local, map) = simulated_capture();
    let mut store = Store::new(&local);
    let mut fake = Fake::default();
    let mut client = fake.client(
        Service::BookOrbit,
        [
            record(REMOTE, 110),
            record(REMOTE, 110),
            record(REMOTE, 111),
        ],
    );
    let mut changed = local.clone();
    changed.modified += 1;
    for now in [&changed, &local] {
        let preview = client.pull(&local, &map).unwrap();
        assert_eq!(
            preview
                .apply_remote(now, book_id(), BOOK, &mut store)
                .unwrap_err(),
            Failure::Review(Error::Changed)
        );
    }
    assert_eq!(fake.methods(), ["GET"; 3]);
    for prior in [None, Some(TARGET)] {
        store.saved = prior;
        assert_eq!(
            apply(&local, &map, &mut store).unwrap_err(),
            Failure::Review(Error::Changed)
        );
        assert_eq!(store.saved, prior);
    }
    assert_eq!(store.writes, 0);
}

fn changed_archive() -> Vec<u8> {
    let mut bytes = BOOK.to_vec();
    bytes[10] ^= 1; // ZIP local header time, outside the readable book identity
    assert_eq!(
        Publication::open(bytes.as_slice()).unwrap().book_id(),
        book_id()
    );
    bytes
}

#[test]
fn matching_remote_digest_and_local_book_id_are_both_required() {
    let (local, map) = simulated_capture();
    let mut store = Store::new(&local);
    let frame = Frame::new(480, 800, 384000).unwrap();
    let other = TextReader::new("Different book", FONT, &frame, TextStyle::new(24))
        .unwrap()
        .book_id();
    let changed = changed_archive();
    for (id, bytes) in [(other, BOOK), (book_id(), changed.as_slice())] {
        let mut fake = Fake::default();
        let mut client = fake.client(Service::KoSync, [record(REMOTE, 110), record(REMOTE, 110)]);
        let preview = client.pull(&local, &map).unwrap();
        assert_eq!(
            preview
                .apply_remote(&local, id, bytes, &mut store)
                .unwrap_err(),
            Failure::Review(Error::WrongDocument)
        );
    }
    assert_eq!(store.writes, 0);
}

#[test]
fn corrupt_unsampled_chapter_blocks_restore_and_undo_even_when_ids_match() {
    let (local, mut map) = sample();
    let pointer = "/body/DocFragment[4]/body/h1/text().0";
    let pair = map
        .entries
        .iter_mut()
        .find(|p| p.pointer == pointer)
        .unwrap();
    pair.evidence = Evidence::ClientVerified;
    let target = pair.position;
    let mut damaged = BOOK.to_vec();
    damaged[2048] ^= 1; // In compressed chapter 3, outside KOReader's two samples.
    assert_eq!(
        Publication::open(damaged.as_slice()).unwrap().book_id(),
        book_id()
    );
    let mut store = Store::new(&local);
    let mut fake = Fake::default();
    let mut client = fake.client(Service::KoSync, (0..4).map(|_| record(pointer, 110)));
    let preview = client.pull(&local, &map).unwrap();
    assert!(matches!(
        preview.apply_remote(&local, book_id(), &damaged, &mut store),
        Err(Failure::Publication(_))
    ));
    assert_eq!(store.writes, 0);
    let preview = client.pull(&local, &map).unwrap();
    let undo = preview
        .apply_remote(&local, book_id(), BOOK, &mut store)
        .unwrap()
        .unwrap();
    assert!(matches!(
        undo.undo(target, &damaged, &mut store),
        Err(Failure::Publication(_))
    ));
    assert_eq!(store.writes, 1);
    assert_eq!(store.saved, Some(target));
}

#[test]
fn undo_rejects_a_different_file_or_changes_in_memory_or_on_disk() {
    let (local, map) = simulated_capture();
    let changed = changed_archive();
    for (current, saved, bytes, error) in [
        (local.position, Some(TARGET), BOOK, Error::Changed),
        (TARGET, Some(local.position), BOOK, Error::Changed),
        (TARGET, None, BOOK, Error::Changed),
        (
            TARGET,
            Some(TARGET),
            changed.as_slice(),
            Error::WrongDocument,
        ),
    ] {
        let mut store = Store::new(&local);
        let undo = apply(&local, &map, &mut store).unwrap().unwrap();
        assert_eq!(store.saved, Some(TARGET));
        store.saved = saved;
        assert_eq!(
            undo.undo(current, bytes, &mut store),
            Err(Failure::Review(error))
        );
        assert_eq!(store.writes, 1);
        assert_eq!(store.saved, saved);
    }
}

#[test]
fn failed_reads_and_writes_never_report_a_restore_or_undo() {
    let (local, map) = simulated_capture();
    for (fail_load, failure, attempts) in [(true, "read", 0), (false, "write", 1)] {
        let mut store = Store::new(&local);
        store.fail_load = fail_load;
        store.fail_save = !fail_load;
        assert_eq!(
            apply(&local, &map, &mut store).unwrap_err(),
            Failure::Store(failure)
        );
        assert_eq!(store.writes, attempts);
        assert_eq!(store.saved, Some(local.position));

        let mut store = Store::new(&local);
        let undo = apply(&local, &map, &mut store).unwrap().unwrap();
        store.fail_load = fail_load;
        store.fail_save = !fail_load;
        assert_eq!(
            undo.undo(TARGET, BOOK, &mut store),
            Err(Failure::Store(failure))
        );
        assert_eq!(store.writes, 1 + attempts);
        assert_eq!(store.saved, Some(TARGET));
    }
}

#[path = "hosts.rs"]
mod hosts;

#[path = "typography.rs"]
mod typography;

#[path = "library.rs"]
mod library;
