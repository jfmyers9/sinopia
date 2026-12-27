use super::*;
use crate::library::tests::{EPUB, TEXT};

fn epub_id() -> BookId {
    Publication::open(EPUB).unwrap().book_id()
}

#[test]
fn keeps_the_original_and_reuses_existing_or_renamed_copies_of_either_format() {
    for (name, bytes, id) in [
        ("Marée.EPUB", EPUB, epub_id()),
        (
            "日記.txt",
            TEXT,
            BookId::for_text(str::from_utf8(TEXT).unwrap()),
        ),
    ] {
        let downloads = tempfile::tempdir().unwrap();
        let library = tempfile::tempdir().unwrap();
        let root = library.path();
        let source = downloads.path().join(name);
        fs::write(&source, bytes).unwrap();
        let saved = copy_book(&source, id, root).unwrap();
        assert_eq!(saved, root.join(name));
        assert_eq!(fs::read(&saved).unwrap(), bytes);
        assert_eq!(fs::read(&source).unwrap(), bytes);
        assert_eq!(copy_book(&saved, id, root).unwrap(), saved);
        let renamed = root
            .join("other")
            .with_extension(source.extension().unwrap());
        fs::rename(&saved, &renamed).unwrap();
        assert_eq!(copy_book(&source, id, root).unwrap(), renamed);
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    }
}

#[test]
fn never_replaces_an_unrelated_file_or_leaves_a_partial_copy() {
    let downloads = tempfile::tempdir().unwrap();
    let library = tempfile::tempdir().unwrap();
    let source = downloads.path().join("Diary.txt");
    let id = BookId::for_text("my day");
    fs::write(&source, "my day").unwrap();
    let root = library.path();
    let other = root.join("Diary.txt");
    fs::write(&other, "my dog").unwrap();
    let saved = copy_book(&source, id, root).unwrap();
    assert_eq!(fs::read_to_string(&saved).unwrap(), "my day");
    assert_eq!(fs::read_to_string(&other).unwrap(), "my dog");
    fs::write(&saved, "my cat").unwrap();
    assert!(copy_book(&source, id, root).is_err());
    assert_eq!(fs::read_to_string(&saved).unwrap(), "my cat");
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
}

#[test]
fn rejects_replaced_or_invalid_downloads_and_distinct_archives_with_the_same_key() {
    let downloads = tempfile::tempdir().unwrap();
    let library = tempfile::tempdir().unwrap();
    let root = library.path();
    let source = downloads.path().join("Story.epub");
    fs::write(&source, b"not a zip").unwrap();
    assert!(copy_book(&source, epub_id(), root).is_err());
    fs::write(&source, EPUB).unwrap();
    assert!(copy_book(&source, BookId::for_text("other"), root).is_err());
    let text = downloads.path().join("Story.txt");
    fs::write(&text, [255]).unwrap();
    assert!(copy_book(&text, BookId::for_text("other"), root).is_err());
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);

    let mut other = EPUB.to_vec();
    let end = other.len();
    other[end - 2] = 1;
    other.push(b'x'); // Change only the ZIP comment.
    assert_eq!(
        Publication::open(other.as_slice()).unwrap().book_id(),
        epub_id()
    );
    let existing = root.join("KOReader.epub");
    fs::write(&existing, &other).unwrap();
    assert!(copy_book(&source, epub_id(), root).is_err());
    assert_eq!(fs::read(existing).unwrap(), other);
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn refuses_symlinked_sources_and_roots_and_never_overwrites_a_link() {
    use std::os::unix::fs::symlink;
    let downloads = tempfile::tempdir().unwrap();
    let library = tempfile::tempdir().unwrap();
    let root = library.path();
    let source = downloads.path().join("Story.epub");
    let link = downloads.path().join("link.epub");
    let other = downloads.path().join("folder");
    fs::write(&source, EPUB).unwrap();
    symlink(&source, &link).unwrap();
    symlink(root, &other).unwrap();
    assert!(copy_book(&link, epub_id(), root).is_err());
    assert!(copy_book(&source, epub_id(), &other).is_err());
    symlink(&source, root.join("Story.epub")).unwrap();
    let copy = copy_book(&source, epub_id(), root).unwrap();
    assert!(copy.symlink_metadata().unwrap().is_file());
    assert_eq!(fs::read_link(root.join("Story.epub")).unwrap(), source);
}

#[test]
fn oversized_text_and_exhausted_metadata_budget_fail_before_large_allocations() {
    let downloads = tempfile::tempdir().unwrap();
    let library = tempfile::tempdir().unwrap();
    let path = downloads.path().join("Large.txt");
    File::create(&path).unwrap().set_len(MAX_BYTES + 1).unwrap();
    // This thread's Rust heap only. Excludes fixture setup, stack and OS cache.
    let usage = allocation_counter::measure(|| {
        assert!(copy_book(&path, BookId::for_text(""), library.path()).is_err());
    });
    assert!(usage.bytes_max < 64 * 1024, "{usage:?}");
    assert_eq!(fs::read_dir(library.path()).unwrap().count(), 0);
    fs::write(&path, EPUB).unwrap();
    let budget = Budget {
        bytes: Cell::new(Some(8)),
        progress: &Progress::default(),
    };
    let error = budget.epub(&open(&path).unwrap()).unwrap_err();
    assert!(error.to_string().contains("2 GiB"));
}

#[test]
fn ignores_hidden_duplicates_and_never_publishes_a_hidden_name() {
    let library = tempfile::tempdir().unwrap();
    let root = library.path();
    let hidden = root.join(".hidden.txt");
    fs::write(&hidden, "an essay").unwrap();
    let id = BookId::for_text("an essay");
    let saved = copy_book(&hidden, id, root).unwrap();
    assert!(
        !saved
            .file_name()
            .unwrap()
            .as_encoded_bytes()
            .starts_with(b".")
    );
    assert_eq!(fs::read_to_string(&saved).unwrap(), "an essay");
    assert_eq!(copy_book(&hidden, id, root).unwrap(), saved);
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
}

#[test]
fn large_folder_adds_and_reuses_an_epub_without_retaining_the_listing() {
    let downloads = tempfile::tempdir().unwrap();
    let library = tempfile::tempdir().unwrap();
    let root = library.path();
    let source = downloads.path().join("Story.epub");
    fs::write(&source, EPUB).unwrap();
    let id = epub_id();
    for i in 0..5000 {
        File::create(root.join(format!("{i}.txt"))).unwrap();
    }
    // Rust heap on this worker only. Excludes setup, stack and OS buffers.
    let progress = Progress::default();
    let usage = allocation_counter::measure(|| {
        assert_eq!(
            progress.run(&source, id, root).unwrap(),
            Some(root.join("Story.epub"))
        );
    });
    assert!(progress.label().contains("5000 entries checked"));
    assert!(usage.bytes_max < 512 * 1024, "{usage:?}");
    let saved = root.join("Renamed.EPUB");
    fs::rename(root.join("Story.epub"), &saved).unwrap();
    assert_eq!(fs::read(&saved).unwrap(), EPUB);

    // At the exact watcher limit, a reuse is safe and a new file is not.
    for i in 5000..Folder::MAX_FILES - 2 {
        File::create(root.join(format!("{i}.txt"))).unwrap();
    }
    fs::write(root.join(".other.epub"), EPUB).unwrap();
    File::create(root.join("unrelated.log")).unwrap();
    fs::create_dir(root.join("folder.epub")).unwrap();
    assert_eq!(copy_book(&source, id, root).unwrap(), saved);
    let other = downloads.path().join("Other.txt");
    fs::write(&other, "other").unwrap();
    let add = || copy_book(&other, BookId::for_text("other"), root);
    let error = add().unwrap_err();
    assert!(
        error
            .replace(',', "")
            .contains(&Folder::MAX_FILES.to_string()),
        "{error}"
    );
    assert!(!root.join("Other.txt").exists());
    fs::remove_file(root.join(".other.epub")).unwrap();
    assert_eq!(add().unwrap(), root.join("Other.txt"));
}

#[test]
fn cancellation_stops_checks_and_reports_no_copy() {
    let library = tempfile::tempdir().unwrap();
    let downloads = tempfile::tempdir().unwrap();
    let source = downloads.path().join("Story.epub");
    fs::write(&source, EPUB).unwrap();
    let progress = Progress::default();
    let budget = Budget {
        bytes: Cell::new(Some(MAX_READS)),
        progress: &progress,
    };
    let input = open(&source).unwrap();
    let id = budget.epub(&input).unwrap().unwrap();
    progress.cancel();
    assert!(progress.label().contains("Cancelling"));
    assert!(budget.epub(&input).is_err());
    assert!(budget.identical(&input, &input, 1).is_err());
    assert_eq!(progress.run(&source, id, library.path()).unwrap(), None);
    assert_eq!(fs::read_dir(library.path()).unwrap().count(), 0);
    assert_eq!(fs::read(&source).unwrap(), EPUB);
}
