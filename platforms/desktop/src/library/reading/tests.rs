use super::*;
use sinopia_storage::FileProgressStore;

const SAMPLE: &[u8] = include_bytes!("../../../tests/fixtures/the-tide-clock.epub");

fn position(chapter: Option<u32>, byte_offset: u64) -> ReadingPosition {
    ReadingPosition {
        chapter,
        byte_offset,
    }
}

fn inspect_saved(path: &Path, id: Option<BookId>, store: &FileProgressStore) -> Reading {
    inspect_in(path, id, || false, |_| None::<()>, Some(store)).0
}

#[test]
fn cold_library_reads_the_latest_verified_epub_position_without_creating_a_save() {
    let files = tempfile::tempdir().unwrap();
    let path = files.path().join("book.EPUB");
    let progress = files.path().join("progress");
    fs::write(&path, SAMPLE).unwrap();
    let id = Publication::open(SAMPLE).unwrap().book_id();
    let mut store = FileProgressStore::new(&progress);

    let (new, art) = inspect_in(
        &path,
        Some(id),
        || false,
        |book| Some(book.book_id()),
        Some(&store),
    );
    assert_eq!(new.id, Some(id));
    assert_eq!(new.chapters, Some(3));
    assert_eq!(new.percent, None);
    assert_eq!(new.chapter, None);
    assert_eq!(art, Some(id));
    assert!(!progress.exists());

    // The Tide Clock has 1880 normalized scalars. 1055 precede this
    // position, including all earlier chapters and multibyte punctuation.
    store.save(id, position(Some(1), 439)).unwrap();
    let reopened = inspect_saved(&path, None, &FileProgressStore::new(&progress));
    assert_eq!(reopened.chapter, Some(2));
    assert_eq!(reopened.percent, Some(56));
    assert!(
        reopened
            .location
            .as_ref()
            .is_some_and(|s| !s.is_empty() && s.chars().count() <= EXCERPT_CHARS)
    );
    store.save(id, position(Some(2), 472)).unwrap();
    let last = inspect_saved(&path, Some(id), &store);
    assert_eq!(last.chapter, Some(3));
    assert_eq!(last.percent, Some(99));
    assert_eq!(store.load(id).unwrap(), Some(position(Some(2), 472)));
}

#[test]
fn invalid_records_and_replaced_books_never_inherit_a_percentage() {
    let files = tempfile::tempdir().unwrap();
    let path = files.path().join("book.epub");
    fs::write(&path, SAMPLE).unwrap();
    let id = Publication::open(SAMPLE).unwrap().book_id();
    let mut store = FileProgressStore::new(files.path());
    for pos in [
        position(None, 0),
        position(Some(3), 0),
        position(Some(1), u64::MAX),
    ] {
        store.save(id, pos).unwrap();
        let reading = inspect_saved(&path, Some(id), &store);
        assert_eq!(reading.chapters, Some(3));
        assert_eq!(reading.percent, None);
        assert_eq!(reading.chapter, None);
        assert_eq!(reading.location, None);
    }
    let record = files.path().join(format!("{id}.position"));
    fs::write(&record, "invalid").unwrap();
    assert_eq!(inspect_saved(&path, Some(id), &store).percent, None);
    assert_eq!(fs::read_to_string(record).unwrap(), "invalid");
    let bad_store = FileProgressStore::new(&path);
    assert_eq!(inspect_saved(&path, Some(id), &bad_store).percent, None);

    let (wrong, art) = inspect_in(
        &path,
        Some(BookId::for_text("other")),
        || false,
        |_| Some(()),
        Some(&store),
    );
    assert_eq!(wrong.id, None);
    assert_eq!(art, None);
    let (changed, art) = inspect_in(
        &path,
        Some(id),
        || false,
        |_| {
            fs::write(&path, b"replaced").unwrap();
            Some(())
        },
        Some(&store),
    );
    assert_eq!(changed.id, None);
    assert_eq!(art, None);
}

#[test]
fn plain_text_uses_unicode_scalars_and_a_content_key_after_rename() {
    let files = tempfile::tempdir().unwrap();
    let path = files.path().join("first.txt");
    let renamed = files.path().join("renamed.TXT");
    let source = "船😀éab\n  cd";
    fs::write(&path, source).unwrap();
    let id = BookId::for_text(source);
    let mut store = FileProgressStore::new(files.path());
    store
        .save(id, position(None, "船😀é".len() as u64))
        .unwrap();
    fs::rename(&path, &renamed).unwrap();
    let reading = inspect_saved(&renamed, None, &store);
    assert_eq!(reading.id, Some(id));
    assert_eq!(reading.percent, Some(30));
    assert_eq!(reading.chapter, None);
    assert_eq!(reading.chapters, None);
    assert_eq!(reading.location.as_deref(), Some("ab cd"));
    for pos in [
        position(Some(0), 0),
        position(None, 1),
        position(None, source.len() as u64),
    ] {
        store.save(id, pos).unwrap();
        assert_eq!(inspect_saved(&renamed, Some(id), &store).percent, None);
    }
    fs::write(&renamed, "different").unwrap();
    assert_eq!(inspect_saved(&renamed, Some(id), &store).id, None);
    fs::write(&renamed, [255, 0]).unwrap();
    assert_eq!(inspect_saved(&renamed, None, &store).id, None);
}

#[test]
fn cancellation_discards_partial_results_and_interrupts_source_reads() {
    let files = tempfile::tempdir().unwrap();
    let path = files.path().join("book.epub");
    fs::write(&path, SAMPLE).unwrap();
    let checks = Cell::new(0);
    let (reading, art) = inspect_in(
        &path,
        None,
        || {
            checks.set(checks.get() + 1);
            checks.get() >= 3
        },
        |_| Some(()),
        None::<&sinopia_storage::FileProgressStore>,
    );
    assert!(checks.get() >= 3);
    assert_eq!(reading.id, None);
    assert_eq!(art, None);
    let source = Source {
        file: File::open(&path).unwrap().into(),
        remaining: Cell::new(2),
        cancelled: &|| false,
    };
    assert!(source.read_exact_at(0, &mut [0; 2]).is_ok());
    assert!(source.read_exact_at(2, &mut [0; 1]).is_err());
}

#[test]
fn bounded_sample_preview_and_oversize_text_rejection() {
    let files = tempfile::tempdir().unwrap();
    let epub = files.path().join("book.epub");
    let txt = files.path().join("sparse.txt");
    fs::write(&epub, SAMPLE).unwrap();
    File::create(&txt)
        .unwrap()
        .set_len(MAX_TEXT_BYTES as u64 + 1)
        .unwrap();
    let mut store = FileProgressStore::new(files.path());
    let id = Publication::open(SAMPLE).unwrap().book_id();
    store.save(id, position(Some(1), 439)).unwrap();
    // Thread-local heap only. Excludes the worker stack, OS buffers,
    // thumbnail decoding, the catalog, frame and fixture preparation.
    let usage = allocation_counter::measure(|| {
        assert_eq!(inspect_saved(&epub, Some(id), &store).percent, Some(56));
        assert_eq!(inspect_saved(&txt, None, &store).id, None);
    });
    assert!(usage.bytes_max < 1024 * 1024, "{usage:?}");
}
