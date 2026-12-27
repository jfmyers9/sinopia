use super::*;
use crate::ProgressStore;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "sinopia-progress-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn store(&self) -> FileProgressStore {
        FileProgressStore::new(&self.0)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn anchor(byte_offset: u64) -> ReadingPosition {
    ReadingPosition {
        chapter: Some(1),
        byte_offset,
    }
}

#[test]
fn stale_retry_never_replaces_a_competing_save_or_recreates_a_removed_record() {
    let root = Fixture::new();
    let mut store = root.store();
    let id = BookId::for_text("A");
    let path = store.path(id);
    assert_eq!(store.load_checked(id).unwrap(), None);
    store.save_if_unchanged(id, None, anchor(0)).unwrap();
    let first = store.load_checked(id).unwrap();

    let mut second = root.store();
    second.save_if_unchanged(id, first, anchor(33)).unwrap();
    for expected in [None, first] {
        let error = store
            .save_if_unchanged(id, expected, anchor(99))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&path).unwrap(), "2:1:33");
    }

    // The earlier attempt published but did not receive confirmation.
    let mtime = fs::metadata(&path).unwrap().modified().unwrap();
    store.save_if_unchanged(id, first, anchor(33)).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), mtime);
    fs::remove_file(&path).unwrap();
    assert_eq!(
        store
            .save_if_unchanged(id, first, anchor(99))
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    assert!(!path.exists());
}

#[test]
fn malformed_and_future_records_cannot_authorize_a_new_save() {
    let root = Fixture::new();
    let mut store = root.store();
    let id = BookId::for_text("B");
    let path = store.path(id);
    for bytes in [b"".as_slice(), b"2:1:", b"3:1:42", &[0xff; 65]] {
        fs::write(&path, bytes).unwrap();
        assert_eq!(store.load(id).unwrap(), None);
        assert_eq!(
            store.load_checked(id).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(
            store
                .save_if_unchanged(id, None, anchor(0))
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    fs::write(&path, "1:1:42").unwrap();
    assert_eq!(store.load_checked(id).unwrap(), Some(anchor(42)));
    store
        .save_if_unchanged(id, Some(anchor(42)), anchor(43))
        .unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "2:1:43");
}
