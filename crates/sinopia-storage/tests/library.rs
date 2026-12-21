#![cfg(feature = "filesystem")]

use sinopia_core::{Frame, ProgressStore, Publication, ReadingPosition, TextReader, TextStyle};
use sinopia_storage::{
    FileProgressStore,
    library::{Availability, Book, Folder},
};
use std::{
    env, fs,
    num::NonZeroUsize,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const SAMPLE: &[u8] = include_bytes!("fixtures/the-tide-clock.epub");
const FONT: &[u8] = include_bytes!("fixtures/LiberationSerif-Regular.ttf");
const ONE: NonZeroUsize = NonZeroUsize::MIN;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = env::temp_dir().join(format!(
            "sinopia-library-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn rescan(folder: &mut Folder) {
    while !folder.advance(ONE).unwrap() {}
}

fn books(folder: &Folder) -> &[Book<PathBuf>] {
    folder.library().page(0, usize::MAX)
}

#[test]
fn pages_are_visible_before_commit_and_bad_files_do_not_stop_the_scan() {
    let temp = TempDir::new();
    let path = &temp.0;
    fs::write(path.join("a.epub"), SAMPLE).unwrap();
    fs::write(path.join("copy.EPUB"), SAMPLE).unwrap();
    fs::write(path.join("notes.TXT"), "Café").unwrap();
    fs::write(path.join("broken.epub"), b"not a zip").unwrap();
    fs::write(path.join("ignore.pdf"), b"").unwrap();
    fs::create_dir(path.join("subfolder.epub")).unwrap();
    fs::write(path.join("subfolder.epub/nested.txt"), b"").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(path.join("a.epub"), path.join("link.epub")).unwrap();

    let mut folder = Folder::new(path);
    let mut rows = 0;
    while !folder.advance(ONE).unwrap() {
        let preview = folder.preview().unwrap();
        assert!(folder.library().is_empty());
        assert!((rows..=rows + 1).contains(&preview.len()));
        if preview.len() > rows {
            assert_eq!(preview.page(rows, 1).len(), 1);
        }
        rows = preview.len();
    }
    assert_eq!(rows, 3);
    assert!(folder.preview().is_none());
    let index = folder.library();
    assert_eq!(index.len(), 3);
    let [book, bad] = index.page(0, 2) else {
        panic!()
    };
    assert_eq!(book.title, "The Tide Clock");
    assert_eq!(book.author, "Sinopia");
    assert_eq!(book.availability, Availability::Available);
    assert_eq!(book.id, Some(Publication::open(SAMPLE).unwrap().book_id()));
    assert_eq!(
        book.locations,
        [path.join("a.epub"), path.join("copy.EPUB")]
    );
    assert_eq!(bad.id, None);
    assert_eq!(bad.title, "broken.epub");
    assert!(matches!(&bad.availability, Availability::Unreadable(e) if !e.is_empty()));
    let [text] = index.page(1, 2) else { panic!() };
    assert_eq!(text.title, "notes.TXT");
    assert_eq!(text.id, None);
    assert_eq!(text.availability, Availability::Unchecked);
    assert!(index.page(2, 2).is_empty());
    assert!(index.page(0, 0).is_empty());
    assert!(index.page(usize::MAX, 2).is_empty());
}

#[test]
fn rename_removal_and_recovery_preserve_the_readers_progress_key() {
    let temp = TempDir::new();
    let path = &temp.0;
    let original = path.join("original.epub");
    let copy = path.join("second.epub");
    let renamed = path.join("renamed.epub");
    fs::write(&original, SAMPLE).unwrap();
    fs::write(&copy, SAMPLE).unwrap();
    let mut folder = Folder::new(path);
    rescan(&mut folder);
    let id = books(&folder)[0].id.unwrap();
    let saved = ReadingPosition {
        chapter: Some(1),
        byte_offset: 12,
    };
    let progress = path.join("progress");
    FileProgressStore::new(&progress).save(id, saved).unwrap();

    fs::remove_file(copy).unwrap();
    fs::rename(&original, &renamed).unwrap();
    rescan(&mut folder);
    let [book] = books(&folder) else { panic!() };
    assert_eq!(book.id, Some(id));
    assert_eq!(&book.locations, std::slice::from_ref(&renamed));
    fs::remove_file(&renamed).unwrap();
    rescan(&mut folder);
    rescan(&mut folder);
    let [missing] = books(&folder) else { panic!() };
    assert_eq!(missing.id, Some(id));
    assert_eq!(missing.availability, Availability::Missing);

    fs::write(&original, SAMPLE).unwrap();
    rescan(&mut folder);
    let [back] = books(&folder) else { panic!() };
    assert_eq!(back.availability, Availability::Available);
    assert_eq!(back.id, Some(id));
    assert_eq!(
        FileProgressStore::new(progress)
            .load(back.id.unwrap())
            .unwrap(),
        Some(saved)
    );
    fs::write(original, b"damaged replacement").unwrap();
    rescan(&mut folder);
    let [bad] = books(&folder) else { panic!() };
    assert_eq!(bad.id, None);
    assert!(matches!(bad.availability, Availability::Unreadable(_)));
}

#[test]
fn cancellation_and_directory_loss_leave_the_last_snapshot_intact() {
    let temp = TempDir::new();
    let root = temp.0.join("books");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("first.epub"), SAMPLE).unwrap();
    let mut folder = Folder::new(&root);
    rescan(&mut folder);
    let id = books(&folder)[0].id;
    fs::write(root.join("second.txt"), "new").unwrap();
    assert!(!folder.advance(ONE).unwrap());
    folder.cancel();
    assert!(folder.preview().is_none());
    assert_eq!(folder.library().len(), 1);

    assert!(!folder.advance(ONE).unwrap());
    let moved = temp.0.join("moved");
    fs::rename(&root, &moved).unwrap();
    assert!(folder.advance(ONE).is_err());
    assert!(folder.preview().is_none());
    assert!(folder.advance(ONE).is_err());
    let [book] = books(&folder) else { panic!() };
    assert_eq!(book.id, id);
    assert_eq!(book.availability, Availability::Available);
    fs::rename(moved, root).unwrap();
    rescan(&mut folder);
    assert_eq!(folder.library().len(), 2);
}

#[test]
fn chapter_damage_is_deferred_until_reading() {
    // The fixture has stored XHTML. Break its CRC without changing the OPF
    // or ZIP descriptors used to build the local book key.
    let mut damaged = SAMPLE.to_vec();
    let i = damaged.windows(6).position(|s| s == b"<body>").unwrap();
    damaged[i] = 0xff;
    let publication = Publication::open(&damaged[..]).unwrap();
    assert!(publication.open_chapter(0).is_err());
    let temp = TempDir::new();
    fs::write(temp.0.join("damaged.epub"), damaged.as_slice()).unwrap();
    let mut folder = Folder::new(&temp.0);
    rescan(&mut folder);
    let [book] = books(&folder) else { panic!() };
    assert_eq!(book.availability, Availability::Available);
    assert_eq!(book.id, Some(publication.book_id()));
}

#[test]
fn text_identity_and_utf8_errors_are_resolved_on_open() {
    let temp = TempDir::new();
    let first = temp.0.join("a.txt");
    let second = temp.0.join("b.txt");
    let invalid = temp.0.join("c.txt");
    fs::write(&first, "Été").unwrap();
    fs::copy(&first, &second).unwrap();
    fs::write(&invalid, [0xff]).unwrap();
    let mut folder = Folder::new(&temp.0);
    rescan(&mut folder);
    assert_eq!(folder.library().len(), 3);
    let frame = Frame::new(480, 800, 384000).unwrap();
    let open = |path: &PathBuf| {
        fs::read_to_string(path)
            .map(|text| {
                TextReader::new(text, FONT, &frame, TextStyle::new(24))
                    .unwrap()
                    .book_id()
            })
            .map_err(|e| e.to_string())
    };
    for path in [&second, &first, &invalid] {
        assert!(folder.library_mut().resolve_text(path, open(path)));
    }
    let [text, bad] = books(&folder) else {
        panic!()
    };
    let id = text.id.unwrap();
    assert_eq!(text.title, "a.txt");
    assert_eq!(text.locations, [first.clone(), second.clone()]);
    assert!(matches!(bad.availability, Availability::Unreadable(_)));

    let renamed = temp.0.join("moved.txt");
    fs::remove_file(second).unwrap();
    fs::rename(first, &renamed).unwrap();
    rescan(&mut folder);
    assert!(folder.library_mut().resolve_text(&renamed, open(&renamed)));
    assert_eq!(folder.library().len(), 2);
    let text = &books(&folder)[1];
    assert_eq!(text.id, Some(id));
    assert_eq!(text.locations, [renamed]);
}

#[test]
fn bounded_shelf_groups_only_the_visible_copies_and_recovers_a_missing_selection() {
    use sinopia_core::Input;
    use sinopia_storage::library::EpubShelf;

    let temp = TempDir::new();
    let dir = &temp.0;
    for i in 0..13 {
        fs::write(dir.join(format!("copy-{i}.EPUB")), SAMPLE).unwrap();
    }
    fs::write(dir.join(".hidden.epub"), SAMPLE).unwrap();
    fs::write(dir.join("unrelated.txt"), "notes").unwrap();
    fs::create_dir(dir.join("skip.epub")).unwrap();
    let mut shelf = EpubShelf::<5>::open(dir, Some(&dir.join("missing.epub"))).unwrap();
    let mut files = Vec::new();
    for (i, count) in [5, 5, 3].into_iter().enumerate() {
        assert_eq!(shelf.page_number(), i + 1);
        assert_eq!(shelf.has_next_page(), i != 2);
        let [book] = shelf.books() else { panic!() };
        assert_eq!(book.title, "The Tide Clock");
        assert_eq!(book.locations.len(), count);
        files.extend(book.locations.iter().cloned());
        assert_eq!(shelf.step(Input::Next).unwrap(), i != 2);
    }
    assert!(shelf.step(Input::Previous).unwrap());
    assert_eq!(&shelf.selected().unwrap().locations, &files[5..10]);
    files.sort();
    files.dedup();
    assert_eq!(files.len(), 13);
}

#[test]
fn shelf_defers_metadata_until_entry_and_does_not_read_chapters() {
    use sinopia_core::Input;
    use sinopia_storage::library::{EpubFiles, EpubShelf};

    let temp = TempDir::new();
    let dir = temp.0.join("Books");
    fs::create_dir(&dir).unwrap();
    for name in ["one.epub", "two.epub"] {
        fs::write(dir.join(name), b"broken").unwrap();
    }
    let second = EpubFiles::open(&dir).unwrap().nth(1).unwrap().unwrap();
    let mut shelf = EpubShelf::<1>::open(&dir, None).unwrap();
    assert!(matches!(
        shelf.selected().unwrap().availability,
        Availability::Unreadable(_)
    ));
    let mut damaged = SAMPLE.to_vec();
    let i = damaged.windows(6).position(|s| s == b"<body>").unwrap();
    damaged[i] = 0xff;
    fs::write(&second, damaged).unwrap();
    assert!(shelf.step(Input::Next).unwrap());
    assert_eq!(
        shelf.selected().unwrap().availability,
        Availability::Available
    );
    assert_eq!(shelf.selected().unwrap().title, "The Tide Clock");
    // A backward step reopens the directory. A failed scan keeps the
    // displayed page usable, and a retry can resume when the path returns.
    let moved = temp.0.join("moved");
    fs::rename(&dir, &moved).unwrap();
    assert!(shelf.step(Input::Previous).is_err());
    assert_eq!(shelf.page_number(), 2);
    assert_eq!(shelf.selected().unwrap().title, "The Tide Clock");
    fs::rename(moved, dir).unwrap();
    assert!(shelf.step(Input::Previous).unwrap());
    assert_eq!(shelf.page_number(), 1);
}
