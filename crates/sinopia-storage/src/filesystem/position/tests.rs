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

#[test]
fn interrupted_publication_leaves_the_previous_record_authoritative() {
    let root = Fixture::new();
    let mut store = root.store();
    let id = BookId::for_text("C");
    let path = store.path(id);
    store.save_if_unchanged(id, None, anchor(0)).unwrap();
    let error = publish(&path, anchor(123), || Err(ErrorKind::Interrupted.into())).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Interrupted);
    assert_eq!(root.store().load_checked(id).unwrap(), Some(anchor(0)));
    assert!(
        fs::read_dir(&root.0)
            .unwrap()
            .all(|entry| entry.unwrap().path().extension().unwrap() != "tmp")
    );

    // Simulate termination without cleanup, including a valid-looking
    // uncommitted position. Never select a winner by mtime or filename.
    let (abandoned, mut writer) = stage(&path).unwrap();
    writer.write_all(b"2:1:123").unwrap();
    writer.sync_all().unwrap();
    drop(writer);
    fs::write(path.with_extension("new"), "2:1:456").unwrap();
    fs::write(path.with_extension("bak"), "2:1:789").unwrap();
    assert_eq!(root.store().load_checked(id).unwrap(), Some(anchor(0)));
    store
        .save_if_unchanged(id, Some(anchor(0)), anchor(55))
        .unwrap();
    assert_eq!(root.store().load_checked(id).unwrap(), Some(anchor(55)));
    assert_eq!(fs::read_to_string(abandoned).unwrap(), "2:1:123");
    assert_eq!(
        fs::read_to_string(path.with_extension("new")).unwrap(),
        "2:1:456"
    );
    assert_eq!(
        fs::read_to_string(path.with_extension("bak")).unwrap(),
        "2:1:789"
    );
}

#[test]
fn checked_saves_do_not_bypass_fat_recovery() {
    let root = Fixture::new();
    let mut store = FileProgressStore::on_fat(&root.0);
    let id = BookId::for_text("D");
    let path = store.path(id);
    fs::write(path.with_extension("bak"), "2:1:5").unwrap();
    fs::write(path.with_extension("new"), "2:1:7").unwrap();
    assert_eq!(store.load(id).unwrap(), Some(anchor(5)));
    assert_eq!(
        store.load_checked(id).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    let err = store
        .save_if_unchanged(id, Some(anchor(5)), anchor(42))
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
    assert!(!path.exists());
    assert_eq!(store.load(id).unwrap(), Some(anchor(5)));
    store.save(id, anchor(42)).unwrap();
    assert_eq!(store.load(id).unwrap(), Some(anchor(42)));
}

#[cfg(unix)]
#[test]
fn held_lock_prevents_a_second_writer_and_releases_on_drop() {
    let root = Fixture::new();
    let id = BookId::for_text("E");
    let mut store = root.store();
    let lock = File::open(&root.0).unwrap();
    lock.try_lock().unwrap();
    let err = store.save_if_unchanged(id, None, anchor(5)).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::WouldBlock);
    assert_eq!(store.load_checked(id).unwrap(), None);
    drop(lock);
    store.save_if_unchanged(id, None, anchor(5)).unwrap();
    assert_eq!(store.load_checked(id).unwrap(), Some(anchor(5)));
}

#[cfg(unix)]
#[test]
fn linked_records_are_never_replaced_by_a_retry() {
    let root = Fixture::new();
    let id = BookId::for_text("F");
    let mut store = root.store();
    let path = store.path(id);
    let other = root.0.join("external");
    fs::write(&other, "2:1:5").unwrap();
    for hard in [true, false] {
        if hard {
            fs::hard_link(&other, &path).unwrap();
        } else {
            std::os::unix::fs::symlink(&other, &path).unwrap();
        }
        let err = store
            .save_if_unchanged(id, Some(anchor(5)), anchor(6))
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert_eq!(fs::read_to_string(&path).unwrap(), "2:1:5");
        assert_eq!(fs::read_to_string(&other).unwrap(), "2:1:5");
        fs::remove_file(&path).unwrap();
    }
}

#[test]
fn first_restore_undo_rejects_a_subsequent_turn() {
    let root = Fixture::new();
    let mut store = root.store();
    let id = BookId::for_text("undo");
    store.save_if_unchanged(id, None, anchor(4)).unwrap();
    assert_eq!(
        store.remove_if_unchanged(id, anchor(3)).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(store.load_checked(id).unwrap(), Some(anchor(4)));
    store.remove_if_unchanged(id, anchor(4)).unwrap();
    assert_eq!(store.load_checked(id).unwrap(), None);
}
