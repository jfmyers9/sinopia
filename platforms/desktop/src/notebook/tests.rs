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

// An interrupted edit with private text in both versions, a removed pair,
// an unchanged local row and a fresh, unrelated exchange list.
fn conflict(root: &Path) -> [PathBuf; 4] {
    let mut unchanged = entry(1);
    unchanged.shared = false;
    let mut saved = Notebook::load(root, id()).unwrap();
    saved.add(unchanged).unwrap();
    saved.add(entry(2)).unwrap();
    saved.add(entry(3)).unwrap();
    saved.add(entry(4)).unwrap();
    let mut changed = entry(4);
    changed.color = Color::Green;
    changed.note = "New private text".into();
    let notes = root.join(format!("notebook-v1/{}.notes", id()));
    let pending = notes.with_extension("pending");
    let mut marks = Marks::load(root, id()).unwrap();
    let data = record::encode(
        id(),
        marks.entries(),
        &[saved.entries()[0].clone(), changed, entry(6)],
    )
    .unwrap();
    fs::write(&pending, data).unwrap();
    let shared = root.join(format!("annotations/{}.marks", id()));
    marks
        .replace_with([&entry(4).mark, &entry(7).mark])
        .unwrap();
    assert!(Notebook::load(root, id()).is_err());
    [notes, pending, shared.clone(), shared.with_extension("bak")]
}

#[test]
fn recovery_compares_each_version_preserves_originals_and_resolves_independently() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(Recovery::review(root, id()).unwrap().is_none());
    let paths = conflict(root);
    let before = paths.each_ref().map(|p| fs::read(p).unwrap());
    let mut plan = Recovery::review(root, id()).unwrap().unwrap();
    assert_eq!((plan.len(), plan.conflicts(), plan.damaged()), (6, 5, 0));
    assert_eq!(plan.row(5).unwrap().saved.unwrap().mark, entry(1).mark);
    assert!(plan.row(6).is_none());
    assert!(plan.choose(0, Choice::Exchanged).is_err());
    assert!(plan.choose(1, Choice::Pending).is_err());
    assert_eq!(plan.row(0).unwrap().choice, Choice::Saved);
    assert_eq!(plan.row(0).unwrap().saved.unwrap().mark, entry(2).mark);
    assert_eq!(plan.row(1).unwrap().saved.unwrap().mark, entry(3).mark);
    plan.choose(1, Choice::Remove).unwrap();
    let row = plan.row(2).unwrap();
    assert_eq!(row.choice, Choice::Pending);
    assert_eq!(row.saved.unwrap().note, entry(4).note);
    assert_eq!(row.pending.unwrap().note, "New private text");
    assert_eq!(row.exchanged.unwrap(), &entry(4).mark);
    plan.choose(2, Choice::Saved).unwrap();
    plan.choose(2, Choice::Pending).unwrap();
    assert_eq!(plan.row(4).unwrap().choice, Choice::Exchanged);
    assert_eq!(paths.each_ref().map(|p| fs::read(p).unwrap()), before);
    assert_eq!(fs::read_dir(root.join("notebook-v1")).unwrap().count(), 2);
    let archived = plan.apply().unwrap();
    assert!(plan.apply().is_err());
    assert_eq!(
        paths
            .each_ref()
            .map(|p| fs::read(archived.join(p.file_name().unwrap())).unwrap()),
        before
    );
    assert!(!paths[1].exists());
    assert_eq!(book_ids(root).unwrap(), [id()]);
    assert!(Recovery::review(root, id()).unwrap().is_none());
    let mut book = Notebook::load(root, id()).unwrap();
    let rows = book.entries();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[1].mark, entry(2).mark);
    assert!(!rows[1].shared);
    assert_eq!(rows[1].note, entry(2).note);
    assert_eq!(rows[2].color, Color::Green);
    assert_eq!(rows[2].note, "New private text");
    assert_eq!(rows[2].quote, entry(4).quote);
    assert!(rows[2].shared);
    assert_eq!(rows[3].mark, entry(6).mark);
    assert!(!rows[3].shared);
    assert_eq!(rows[4].mark, entry(7).mark);
    assert_eq!(fs::read(&paths[2]).unwrap(), before[2]);
    book.update(1, "After recovery", Color::Pink, false)
        .unwrap();
    assert_eq!(
        Notebook::load(root, id()).unwrap().entries()[1].note,
        "After recovery"
    );
}

#[test]
fn recovery_requires_unchanged_files_and_rolls_back_a_failed_exchange() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let paths = conflict(root);
    let mut plan = Recovery::review(root, id()).unwrap().unwrap();
    let before = paths.each_ref().map(|p| fs::read(p).unwrap());
    plan.choose(4, Choice::Remove).unwrap();
    for (i, p) in paths.iter().enumerate() {
        fs::write(p, b"Changed").unwrap();
        assert!(plan.apply().is_err());
        assert_eq!(fs::read(p).unwrap(), b"Changed");
        fs::write(p, &before[i]).unwrap();
    }
    let lock = store::lock(root).unwrap();
    assert!(plan.apply().is_err());
    drop(lock);
    let stage = |i| paths[2].with_extension(format!("tmp{i}"));
    for i in 0..8 {
        fs::write(stage(i), b"in use").unwrap();
    }
    assert_eq!(plan.apply().unwrap_err().kind(), StorageFull);
    assert_eq!(paths.each_ref().map(|p| fs::read(p).unwrap()), before);
    fs::remove_file(stage(1)).unwrap();
    plan.apply().unwrap();
    assert_eq!(Marks::load(root, id()).unwrap().entries(), &[entry(4).mark]);
    assert_eq!(Notebook::load(root, id()).unwrap().entries().len(), 5);
}

#[test]
fn recovery_retains_a_damaged_version_and_fails_closed_without_a_valid_source() {
    for damaged in 0..2 {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paths = conflict(root);
        fs::write(&paths[damaged], b"unreadable").unwrap();
        let plan = Recovery::review(root, id()).unwrap().unwrap();
        assert_eq!(plan.damaged(), 1);
        let archived = plan.apply().unwrap();
        assert_eq!(
            fs::read(archived.join(paths[damaged].file_name().unwrap())).unwrap(),
            b"unreadable"
        );
        let book = Notebook::load(root, id()).unwrap();
        assert!(
            book.entries()
                .iter()
                .any(|row| row.note == "Private words 🏝\nA second line")
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let paths = conflict(root);
    fs::write(&paths[2], b"bad exchange").unwrap();
    assert!(Recovery::review(root, id()).is_err());
    fs::remove_file(&paths[2]).unwrap();
    fs::remove_file(&paths[3]).unwrap();
    fs::write(&paths[0], b"bad").unwrap();
    fs::write(&paths[1], b"bad").unwrap();
    assert!(Recovery::review(root, id()).is_err());
    fs::File::options()
        .write(true)
        .open(&paths[1])
        .unwrap()
        .set_len(record::MAX_BYTES as u64 + 1)
        .unwrap();
    // Peak live Rust heap on this thread excludes the fixtures, OS cache and stack.
    let usage = allocation_counter::measure(|| assert!(Recovery::review(root, id()).is_err()));
    assert!(usage.bytes_max < 65536, "{usage:?}");
}

#[test]
fn oversized_recovery_union_requires_trimming_before_archiving_or_publishing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let paths = conflict(root);
    let mut large = entry(10);
    large.quote = "q".repeat(MAX_QUOTE_BYTES);
    large.shared = false;
    let batch = |start| {
        (start..start + 70)
            .map(|offset| {
                let mut row = large.clone();
                row.mark.start.byte_offset = offset;
                row.mark.end = Some(offset + row.quote.len() as u64);
                row
            })
            .collect::<Vec<_>>()
    };
    for (path, start) in paths.iter().zip([100, 200]) {
        fs::write(path, record::encode(id(), &[], &batch(start)).unwrap()).unwrap();
    }
    let mut plan = Recovery::review(root, id()).unwrap().unwrap();
    assert_eq!(plan.len(), 142);
    assert_eq!(plan.apply().unwrap_err().kind(), StorageFull);
    assert_eq!(fs::read_dir(root.join("notebook-v1")).unwrap().count(), 2);
    assert!(Notebook::load(root, id()).is_err());
    for i in 2..22 {
        plan.choose(i, Choice::Remove).unwrap();
    }
    plan.apply().unwrap();
    assert_eq!(Notebook::load(root, id()).unwrap().entries().len(), 122);
}

#[cfg(unix)]
#[test]
fn recovery_rejects_linked_originals_even_after_review() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let paths = conflict(root);
    let plan = Recovery::review(root, id()).unwrap().unwrap();
    let linked = root.join("linked");
    fs::rename(&paths[1], &linked).unwrap();
    let before = fs::read(&linked).unwrap();
    std::os::unix::fs::symlink(&linked, &paths[1]).unwrap();
    assert!(Recovery::review(root, id()).is_err());
    assert!(plan.apply().is_err());
    fs::remove_file(&paths[1]).unwrap();
    fs::hard_link(&linked, &paths[1]).unwrap();
    assert!(Recovery::review(root, id()).is_err());
    assert!(plan.apply().is_err());
    assert_eq!(fs::read(&linked).unwrap(), before);
}
