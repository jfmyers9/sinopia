use super::*;
use sinopia_core::ReadingPosition;
use std::fs;

fn entry(at: u64) -> Entry {
    let quote = "Beyond the reef and the turn of the tide.\n".repeat(9);
    Entry {
        mark: Mark {
            start: ReadingPosition {
                chapter: Some(2),
                byte_offset: at,
            },
            end: Some(at + quote.len() as u64),
            excerpt: "Beyond the reef".to_owned(),
        },
        quote,
        note: "Private words 🏝\nA second line".to_owned(),
        color: Color::Blue,
        shared: true,
    }
}

fn id() -> BookId {
    BookId::for_text("Northern Reach")
}

#[test]
fn larger_notebook_survives_reopening_and_changes_the_subset_only_on_request() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let load = || Notebook::load(root, id()).unwrap();
    let mut book = load();
    assert!(book_ids(root).unwrap().is_empty());
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    for i in (0..=MAX_MARKS).rev() {
        book.add(entry(i as u64)).unwrap();
    }
    assert_eq!(book.entries().len(), MAX_MARKS + 1);
    assert_eq!(book.entries(), load().entries());
    assert!(!book.entries()[0].shared);
    assert_eq!(book.add(entry(1)).unwrap_err().kind(), AlreadyExists);
    let update = book.update(0, "Should not publish", Color::Pink, true);
    assert_eq!(update.unwrap_err().kind(), StorageFull);
    assert_eq!(book.entries(), load().entries());
    book.update(1, "Save locally", Color::Green, false).unwrap();
    assert!(!load().entries()[0].shared);
    book.update(0, "Private note", Color::Pink, true).unwrap();
    let book = load();
    assert_eq!(book.entries()[0].quote, entry(0).quote);
    assert_eq!(book.entries()[1].color, Color::Green);
    assert_eq!(book.entries()[0].note, "Private note");
    let device = Marks::load(root, id()).unwrap();
    assert_eq!(device.entries().len(), MAX_MARKS);
    assert_eq!(device.entries()[0], entry(0).mark);
    assert_eq!(device.entries()[1], entry(2).mark);
    for record in fs::read_dir(root.join("annotations")).unwrap() {
        let data = fs::read(record.unwrap().path()).unwrap();
        assert!(!data.windows(7).any(|b| b == b"Private" || b == b"the tur"));
    }
    assert_eq!(book_ids(root).unwrap(), [id()]);
}

#[test]
fn legacy_backup_import_and_reviewed_deletion_preserve_private_material() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let load = || Notebook::load(root, id()).unwrap();
    let mut exchange = Marks::load(root, id()).unwrap();
    exchange.add(entry(10).mark).unwrap();
    let path = root.join(format!("annotations/{}.marks", id()));
    fs::rename(&path, path.with_extension("bak")).unwrap();
    assert_eq!(book_ids(root).unwrap(), [id()]);
    let mut book = load();
    assert_eq!(book.entries()[0].quote, "");
    assert!(!root.join("notebook-v1").exists());
    book.add(entry(2)).unwrap();
    let mut exchange = Marks::load(root, id()).unwrap();
    exchange.replace_with([&entry(7).mark]).unwrap();
    let mut book = load();
    assert_eq!(book.entries().len(), 2);
    assert!(!book.entries()[0].shared);
    assert_eq!(book.entries()[0].note, entry(2).note);
    assert_eq!(book.entries()[1].mark, entry(7).mark);
    book.update(1, "Field note", Color::Blue, false).unwrap();
    assert!(Marks::load(root, id()).unwrap().entries().is_empty());
    book.remove(0).unwrap();
    assert_eq!(load().into_entries(), book.entries());
    book.remove(0).unwrap();
    assert!(load().entries().is_empty());
}

#[test]
fn exchange_settles_pending_note_before_changing_its_commit_witness() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let load = || Notebook::load(root, id()).unwrap();
    load().add(entry(1)).unwrap();
    let pending = root.join(format!("notebook-v1/{}.pending", id()));
    let mut next = entry(2);
    next.note = "keep privately".into();
    let stage = || {
        fs::write(
            &pending,
            record::encode(id(), &[entry(1).mark], std::slice::from_ref(&next)).unwrap(),
        )
        .unwrap()
    };
    stage();
    drop(lock_for_exchange(root, id()).unwrap());
    assert!(!pending.exists());
    assert_eq!(load().entries(), &[entry(1)]);
    stage();
    let mut marks = Marks::load(root, id()).unwrap();
    marks.replace_with([&entry(3).mark]).unwrap();
    assert!(lock_for_exchange(root, id()).is_err());
    assert!(pending.exists());
    marks.replace_with([&entry(2).mark]).unwrap();
    let lock = lock_for_exchange(root, id()).unwrap();
    assert!(!pending.exists());
    assert!(lock_for_exchange(root, id()).is_err());
    marks.replace_with([&entry(3).mark]).unwrap();
    drop(lock);
    let saved = load();
    assert_eq!(saved.entries()[0].note, "keep privately");
    assert!(!saved.entries()[0].shared);
}

#[test]
fn pending_replacement_uses_exchange_as_commit_point_and_rejects_a_third_state() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let read = || Notebook::load(root, id());
    let mut book = read().unwrap();
    book.add(entry(1)).unwrap();
    let pending = root.join(format!("notebook-v1/{}.pending", id()));
    fs::write(
        &pending,
        record::encode(id(), &[entry(1).mark], &[entry(2)]).unwrap(),
    )
    .unwrap();
    assert_eq!(read().unwrap().entries(), [entry(1)]);
    let mut exchange = Marks::load(root, id()).unwrap();
    exchange.replace_with([&entry(3).mark]).unwrap();
    assert!(read().is_err());
    assert!(pending.exists());
    exchange.replace_with([&entry(2).mark]).unwrap();
    assert_eq!(read().unwrap().entries(), [entry(2)]);
    assert!(pending.exists());
    read()
        .unwrap()
        .update(0, "new", Color::Yellow, true)
        .unwrap();
    assert!(!pending.exists());
    assert_eq!(read().unwrap().entries()[0].note, "new");
}

#[test]
fn stale_handle_and_failed_device_rotation_leave_both_snapshots_intact() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let load = || Notebook::load(root, id()).unwrap();
    let mut book = load();
    book.add(entry(1)).unwrap();
    let mut stale = load();
    book.update(0, "Edited", Color::Pink, true).unwrap();
    assert_eq!(stale.remove(0).unwrap_err().kind(), InvalidData);
    assert_eq!(load().entries(), book.entries());
    for i in 0..8 {
        fs::write(
            root.join(format!("annotations/{}.tmp{i}", id())),
            "untouched",
        )
        .unwrap();
    }
    assert_eq!(book.remove(0).unwrap_err().kind(), StorageFull);
    assert_eq!(book.entries().len(), 1);
    assert_eq!(book.entries(), load().entries());
    assert_eq!(Marks::load(root, id()).unwrap().entries(), [entry(1).mark]);
}

#[test]
fn limits_malformed_data_and_foreign_notebooks_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut book = Notebook::load(root, id()).unwrap();
    let mut row = entry(1);
    row.quote = "é".repeat(MAX_QUOTE_BYTES / 2);
    row.mark.end = Some(row.mark.start.byte_offset + row.quote.len() as u64);
    row.note = "海".repeat(MAX_NOTE_BYTES / 3);
    book.add(row.clone()).unwrap();
    assert_eq!(
        book.entries(),
        Notebook::load(root, id()).unwrap().entries()
    );
    assert!(
        book.update(0, &"A".repeat(MAX_NOTE_BYTES + 1), Color::Pink, true)
            .is_err()
    );
    row.quote.push('!');
    row.mark.start.byte_offset = 2;
    assert!(book.add(row).is_err());
    let path = root.join(format!("notebook-v1/{}.notes", id()));
    let mut bytes = fs::read(&path).unwrap();
    assert!(record::decode(BookId::for_text("Other"), &bytes).is_err());
    assert!(record::decode(id(), &bytes[..bytes.len() - 1]).is_err());
    bytes[35] ^= 1;
    fs::write(&path, &bytes).unwrap();
    assert!(Notebook::load(root, id()).is_err());
    assert!(book.remove(0).is_err());
    assert_eq!(bytes, fs::read(&path).unwrap());
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len((record::MAX_BYTES + 1) as u64)
        .unwrap();
    let usage = allocation_counter::measure(|| assert!(Notebook::load(root, id()).is_err()));
    assert!(usage.bytes_max < 64 * 1024, "{usage:?}");
    eprintln!("Oversize notebook rejection peak {} bytes", usage.bytes_max);
}

#[cfg(unix)]
#[test]
fn discovery_and_updates_do_not_follow_links() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let private = root.join("unrelated");
    fs::write(&private, b"untouched").unwrap();
    let notes = root.join("notebook-v1");
    fs::create_dir(&notes).unwrap();
    let mut book = Notebook::load(root, id()).unwrap();
    std::os::unix::fs::symlink(&private, notes.join(format!("{}.notes", id()))).unwrap();
    assert!(book_ids(root).unwrap().is_empty());
    assert!(book.add(entry(4)).is_err());
    assert_eq!(fs::read(private).unwrap(), b"untouched");
}

#[test]
fn full_local_notebook_can_still_import_and_remove_device_marks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut rows = Vec::new();
    for i in 0..MAX_ENTRIES {
        let mut row = entry(i as u64);
        row.shared = false;
        rows.push(row);
    }
    let notes = root.join("notebook-v1");
    fs::create_dir(&notes).unwrap();
    let data = record::encode(id(), &[], &rows).unwrap();
    fs::write(notes.join(format!("{}.notes", id())), data).unwrap();
    let mut exchange = Marks::load(root, id()).unwrap();
    let device = (0..MAX_MARKS)
        .map(|i| entry((MAX_ENTRIES + i) as u64).mark)
        .collect::<Vec<_>>();
    exchange.replace_with(&device).unwrap();
    let mut book = Notebook::load(root, id()).unwrap();
    assert_eq!(book.entries().len(), MAX_ENTRIES + MAX_MARKS);
    assert_eq!(
        book.update(MAX_ENTRIES, "More", Color::Blue, true)
            .unwrap_err()
            .kind(),
        StorageFull
    );
    book.remove(MAX_ENTRIES).unwrap();
    assert_eq!(book.entries().len(), MAX_ENTRIES + MAX_MARKS - 1);
    book.remove(0).unwrap();
    book.update(MAX_ENTRIES - 1, "New field note", Color::Blue, true)
        .unwrap();
    assert_eq!(
        Notebook::load(root, id()).unwrap().entries(),
        book.entries()
    );
}
