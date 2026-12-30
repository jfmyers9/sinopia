#![cfg(feature = "filesystem")]

use sinopia_core::{
    BookId, Frame, Input, ProgressStore, Publication, ReadingPosition, TextReader, TextStyle,
};
use sinopia_storage::{
    FileProgressStore,
    library::{Availability, Book, EpubFiles, EpubShelf, Folder},
};
use std::{
    env, fs,
    num::NonZeroUsize,
    path::{Path, PathBuf},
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
fn file_rows_keep_every_copy_selectable_and_ignore_stale_totals() {
    let temp = TempDir::new();
    let dir = &temp.0;
    for i in 0..13 {
        fs::write(dir.join(format!("copy-{i}.epub")), SAMPLE).unwrap();
    }
    let expected = files(dir);
    for total in [13, 2, 400] {
        let mut shelf = EpubShelf::<5>::open_file_rows(vec![dir.clone()], total, None).unwrap();
        let id = shelf.selected().unwrap().id.unwrap();
        for (i, path) in expected.iter().enumerate() {
            assert_eq!(shelf.page_number(), i / 5 + 1);
            assert_eq!(shelf.books().len(), (13 - i / 5 * 5).min(5));
            assert_eq!(
                shelf.selected().unwrap().locations.as_slice(),
                std::slice::from_ref(path)
            );
            assert_eq!(shelf.selected().unwrap().id, Some(id));
            if total == 13 {
                assert_eq!(shelf.page_count(), Some(3));
            } else if total == 2 || i >= 10 {
                assert_eq!(shelf.page_count(), None);
            }
            assert_eq!(shelf.step(Input::Next).unwrap(), i != 12);
        }
        let wrap = shelf.next_window().unwrap();
        assert_eq!(wrap.books().len(), 5);
        for path in expected[..12].iter().rev() {
            assert!(shelf.step(Input::Previous).unwrap());
            assert_eq!(&shelf.selected().unwrap().locations[0], path);
        }
    }
    let shelf = EpubShelf::<5>::open_file_rows(vec![dir.clone()], 13, Some(&expected[8])).unwrap();
    assert_eq!((shelf.page_number(), shelf.focus()), (2, 3));
}

#[test]
fn mixed_windows_replay_names_across_empty_folders_and_group_copies_per_folder() {
    let temp = TempDir::new();
    let dirs = ["A", "empty", "B", "C"].map(|name| temp.0.join(name));
    for (dir, count) in dirs.iter().zip([2, 0, 2, 2]) {
        fs::create_dir(dir).unwrap();
        for n in 0..count {
            fs::write(dir.join(format!("{n}.epub")), SAMPLE).unwrap();
        }
    }
    let paths: Vec<_> = dirs.iter().flat_map(|dir| files(dir)).collect();
    let mut shelf = EpubShelf::<5>::open_folders(dirs.to_vec(), Some(&paths[3])).unwrap();
    assert_eq!((shelf.page_number(), shelf.focus()), (1, 1));
    assert_eq!(shelf.books().len(), 3);
    assert_eq!(shelf.books()[0].locations, paths[..2]);
    assert_eq!(shelf.books()[1].locations, paths[2..4]);
    assert_eq!(shelf.books()[2].locations, paths[4..5]);

    // Lookahead only cached a name. The next window sees the revised book.
    let changed = revision(&paths[5], 1234);
    let mut next = shelf.next_window().unwrap();
    assert_eq!(next.selected().unwrap().id, Some(changed));
    assert_eq!(next.page_number(), 2);
    assert!(!next.has_next_page());
    let wrap = next.next_window().unwrap();
    assert_eq!(wrap.books(), shelf.books());
    drop(wrap);
    // A cancelled scan has taken the cursor. Navigation must replay the
    // same global offset across all folders, including the empty one.
    assert!(shelf.step(Input::Next).unwrap());
    assert!(shelf.step(Input::Next).unwrap());
    assert_eq!(shelf.selected().unwrap().id, Some(changed));
    assert!(shelf.step(Input::Previous).unwrap());
    assert_eq!(shelf.selected().unwrap().locations, paths[4..5]);
}

#[test]
fn missing_folder_mid_window_preserves_the_previous_page_and_retries_from_its_edge() {
    let temp = TempDir::new();
    let primary = temp.0.join("Books");
    let secondary = temp.0.join("More");
    fs::create_dir(&primary).unwrap();
    for i in 0..6 {
        fs::write(primary.join(format!("{i}.epub")), SAMPLE).unwrap();
    }
    // Only the sixth name needs to be known to display page one.
    let mut shelf = EpubShelf::<5>::open_folders(vec![primary, secondary.clone()], None).unwrap();
    let page = shelf.selected().unwrap().locations.clone();
    assert!(shelf.step(Input::Next).is_err());
    assert_eq!(shelf.page_number(), 1);
    assert_eq!(shelf.selected().unwrap().locations, page);
    fs::create_dir(&secondary).unwrap();
    let last = secondary.join("last.epub");
    fs::write(&last, SAMPLE).unwrap();
    assert!(shelf.step(Input::Next).unwrap());
    assert_eq!(shelf.page_number(), 2);
    assert_eq!(shelf.books()[1].locations, [last]);
    assert!(shelf.step(Input::Previous).unwrap());
    assert_eq!(shelf.selected().unwrap().locations, page);
}

#[test]
fn shelf_defers_metadata_until_entry_and_does_not_read_chapters() {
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

// Change the stored chapter without changing ZIP offsets. Update its CRC in
// both headers so each revision is a readable book with the same title.
fn revision(path: &Path, number: u16) -> BookId {
    fn crc(bytes: &[u8]) -> [u8; 4] {
        let mut value = !0u32;
        for &byte in bytes {
            value ^= u32::from(byte);
            for _ in 0..8 {
                value = (value >> 1) ^ if value & 1 != 0 { 0xedb88320 } else { 0 };
            }
        }
        (!value).to_le_bytes()
    }
    let find = |part: &[u8]| SAMPLE.windows(part.len()).position(|s| s == part).unwrap();
    let range = find(b"<html")..find(b"</html>") + 7;
    let old = crc(&SAMPLE[range.clone()]);
    let mut bytes = SAMPLE.to_vec();
    let at = find(b"Nell");
    bytes[at..at + 4].copy_from_slice(format!("{number:04}").as_bytes());
    let new = crc(&bytes[range]);
    for (i, _) in SAMPLE.windows(4).enumerate().filter(|(_, s)| *s == old) {
        bytes[i..i + 4].copy_from_slice(&new);
    }
    fs::write(path, &bytes).unwrap();
    let book = Publication::open(&bytes[..]).unwrap();
    book.open_chapter(0).unwrap();
    book.book_id()
}

fn files(dir: &Path) -> Vec<PathBuf> {
    EpubFiles::open(dir)
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn recent_ids_are_capped_and_reordered_only_on_reopen() {
    let temp = TempDir::new();
    let dir = &temp.0;
    let state = dir.join("state");
    for i in 0..13 {
        revision(&dir.join(format!("{i}.epub")), i);
    }
    let native = files(dir);
    let mut shelf = EpubShelf::<5>::open_recent(dir, &state).unwrap();
    assert!(!state.exists());
    for (i, path) in native.iter().enumerate() {
        let selected = shelf.selected().unwrap();
        assert_eq!(selected.locations, std::slice::from_ref(path));
        if i >= 7 {
            shelf.remember(selected.id.unwrap()).unwrap();
            assert_eq!(shelf.page_number(), 1 + i / 5);
            assert_eq!(shelf.focus(), i % 5);
        }
        assert_eq!(shelf.step(Input::Next).unwrap(), i != 12);
    }
    assert_eq!(fs::metadata(state.join("recent.ids")).unwrap().len(), 64);
    for path in native.iter().rev().skip(1) {
        assert!(shelf.step(Input::Previous).unwrap());
        assert_eq!(
            shelf.selected().unwrap().locations,
            std::slice::from_ref(path)
        );
    }
    // Move a previous ID back to the front without evicting another one.
    let mut shelf = EpubShelf::<5>::open_recent(dir, &state).unwrap();
    assert!(shelf.step(Input::Next).unwrap());
    shelf
        .remember(shelf.selected().unwrap().id.unwrap())
        .unwrap();
    let expected = [12, 11, 10, 9, 0, 1, 2, 3, 4, 5, 6, 7, 8];
    for &i in &expected[2..] {
        assert!(shelf.step(Input::Next).unwrap());
        assert_eq!(shelf.selected().unwrap().locations, [native[i].clone()]);
    }
    for &i in expected.iter().rev().skip(1) {
        assert!(shelf.step(Input::Previous).unwrap());
        assert_eq!(shelf.selected().unwrap().locations, [native[i].clone()]);
    }
    let mut shelf = EpubShelf::<1>::open_recent(dir, &state).unwrap();
    for i in [11, 12, 10, 9, 0] {
        assert_eq!(shelf.selected().unwrap().locations, [native[i].clone()]);
        assert!(shelf.step(Input::Next).unwrap());
    }
    let ordinary = EpubShelf::<5>::open(dir, Some(&native[7])).unwrap();
    assert_eq!(ordinary.page_number(), 2);
    assert_eq!(ordinary.focus(), 2);
    assert!(
        ordinary
            .remember(ordinary.selected().unwrap().id.unwrap())
            .is_err()
    );
}

#[test]
fn recent_rescan_keeps_every_copy_and_ignores_missing_or_replaced_ids() {
    let temp = TempDir::new();
    let dir = &temp.0;
    let state = dir.join("state");
    let old = dir.join("old.epub");
    let moved = dir.join("renamed.EPUB");
    let gone = dir.join("missing.epub");
    let id = revision(&old, 1);
    let missing = revision(&gone, 2);
    let shelf = EpubShelf::<5>::open_recent(dir, &state).unwrap();
    shelf.remember(id).unwrap();
    shelf.remember(missing).unwrap();
    drop(shelf);
    fs::rename(&old, &moved).unwrap();
    let replacement = revision(&old, 3);
    fs::remove_file(&gone).unwrap();
    let renamed = EpubShelf::<5>::open_recent(dir, &state).unwrap();
    assert_eq!(renamed.books()[0].id, Some(id));
    assert_eq!(renamed.books()[0].locations, std::slice::from_ref(&moved));
    assert_eq!(renamed.books()[1].id, Some(replacement));
    assert!(!renamed.has_next_page());
    drop(renamed);
    for i in 0..11 {
        fs::copy(&moved, dir.join(format!("copy-{i}.epub"))).unwrap();
    }
    fs::write(dir.join("broken.epub"), b"bad").unwrap();
    let mut shelf = EpubShelf::<5>::open_recent(dir, &state).unwrap();
    assert_eq!(shelf.selected().unwrap().id, Some(id));
    let mut seen = Vec::new();
    for (page, slots) in [5, 5, 4].into_iter().enumerate() {
        assert_eq!(shelf.page_number(), page + 1);
        let paths = shelf.books().iter().flat_map(|b| &b.locations);
        assert_eq!(paths.clone().count(), slots);
        seen.extend(paths.cloned());
        assert!(shelf.books().iter().filter(|b| b.id == Some(id)).count() <= 1);
        for book in shelf.books() {
            if book.locations.contains(&old) {
                assert_eq!(book.id, Some(replacement));
            }
        }
        for _ in 1..shelf.books().len() {
            assert!(shelf.step(Input::Next).unwrap());
        }
        assert_eq!(shelf.has_next_page(), page != 2);
        assert_eq!(shelf.step(Input::Next).unwrap(), page != 2);
    }
    let mut expected = files(dir);
    expected.sort();
    seen.sort();
    assert_eq!(seen, expected);
    revision(&gone, 2);
    let shelf = EpubShelf::<5>::open_recent(dir, &state).unwrap();
    assert_eq!(shelf.books()[0].id, Some(missing));
    assert_eq!(shelf.books()[1].id, Some(id));
}

#[test]
fn recent_state_is_optional_bounded_and_recovers_an_interrupted_write() {
    let temp = TempDir::new();
    let dir = &temp.0;
    let state = dir.join("state");
    let record = state.join("recent.ids");
    revision(&dir.join("a.epub"), 1);
    revision(&dir.join("b.epub"), 2);
    let open = || EpubShelf::<5>::open_recent(dir, &state).unwrap();
    let shelf = open();
    let first = shelf.books()[0].id.unwrap();
    let last = shelf.books()[1].id.unwrap();
    shelf.remember(last).unwrap();
    shelf.remember(first).unwrap();
    fs::write(&record, b"torn").unwrap();
    assert_eq!(open().selected().unwrap().id, Some(last));
    fs::remove_file(record.with_extension("bak")).unwrap();
    for bad in [format!("{last}").repeat(5), "../../other.epub".to_owned()] {
        fs::write(&record, bad).unwrap();
        assert_eq!(open().books(), shelf.books());
    }
    fs::write(&record, format!("{last}{last}{first}")).unwrap();
    let reopened = open();
    assert_eq!(reopened.books().len(), 2);
    assert_eq!(reopened.selected().unwrap().id, Some(last));
    fs::create_dir(record.with_extension("new")).unwrap();
    assert!(reopened.remember(first).is_err());
    assert_eq!(open().books(), reopened.books());
    fs::rename(&state, dir.join("backup")).unwrap();
    fs::write(&state, b"not a directory").unwrap();
    assert_eq!(open().books(), shelf.books());
    assert!(open().remember(first).is_err());
}

#[cfg(unix)]
#[test]
fn recent_scan_never_promotes_a_symlink_or_writes_through_a_staging_link() {
    use std::os::unix::fs::symlink;

    let temp = TempDir::new();
    let dir = temp.0.join("books");
    let state = temp.0.join("state");
    fs::create_dir(&dir).unwrap();
    let outside = temp.0.join("outside.epub");
    let missing = revision(&outside, 1);
    let original = fs::read(&outside).unwrap();
    let local = revision(&dir.join("local.epub"), 2);
    symlink(&outside, dir.join("link.epub")).unwrap();
    let open = || EpubShelf::<5>::open_recent(&dir, &state).unwrap();
    open().remember(missing).unwrap();
    let shelf = open();
    assert_eq!(shelf.books().len(), 1);
    assert_eq!(shelf.selected().unwrap().id, Some(local));
    symlink(&outside, state.join("recent.new")).unwrap();
    assert!(shelf.remember(local).is_err());
    assert_eq!(fs::read(&outside).unwrap(), original);
}

#[test]
fn bounded_layout_window_applies_to_focus_steps_and_wrap() {
    type Shelf = EpubShelf<8>;
    let dir = TempDir::new();
    for i in 0..13 {
        fs::write(dir.0.join(format!("{i}.epub")), SAMPLE).unwrap();
    }
    let paths: Vec<_> = EpubFiles::open(&dir.0)
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let mut initial = Shelf::open(&dir.0, None).unwrap();
    for path in ["", "/", ".."] {
        let bad = std::sync::Arc::from(std::path::Path::new(path));
        assert!(
            matches!(initial.origin().open(Some(vec![bad]),None), Err(e) if e.kind()==std::io::ErrorKind::InvalidInput)
        );
    }
    let selected = initial.selected().unwrap().locations[0].clone();
    assert!(!initial.revisit(2, 6).unwrap());
    assert_eq!(initial.page_number(), 1);
    assert_eq!(initial.selected().unwrap().locations[0], selected);
    assert!(initial.turn_page(Input::Next).unwrap());
    assert_eq!(initial.books().len(), 1);
    assert_eq!(initial.books()[0].locations.len(), 5);
    assert!(!initial.revisit(1, 1).unwrap());
    assert_eq!(initial.page_number(), 2);
    for size in [0, 9] {
        assert!(Shelf::open_directory_window(vec![dir.0.clone()], Some(13), None, size).is_err());
        assert!(Shelf::open_paths_window(vec![], None, size).is_err());
    }
    for size in [4, 5, 8] {
        let mut shelf =
            Shelf::open_directory_window(vec![dir.0.clone()], Some(13), Some(&paths[12]), size)
                .unwrap();
        assert_eq!(shelf.focus(), 12 % size);
        assert_eq!(shelf.page_count(), Some(13_usize.div_ceil(size)));
        assert_eq!(shelf.books().len(), 13 % size);
        shelf.focus_row(0);
        assert!(shelf.step(Input::Previous).unwrap());
        assert_eq!(shelf.focus(), size - 1);
        assert!(shelf.step(Input::Next).unwrap());
        let mut wrapped = shelf.next_window().unwrap();
        assert_eq!(wrapped.page_number(), 1);
        assert_eq!(wrapped.books().len(), size);
        assert_eq!(
            wrapped.next_window().unwrap().selected().unwrap().locations[0],
            paths[size]
        );
    }
}

#[test]
fn recursive_folders_group_copies_and_switch_scope_only_after_commit() {
    let temp = TempDir::new();
    let root = temp.0.join("Books");
    let nested = root.join("Fiction");
    let extra = temp.0.join("Downloads");
    fs::create_dir_all(nested.join("Series")).unwrap();
    fs::create_dir_all(extra.join("Notes")).unwrap();
    fs::create_dir_all(root.join(".hidden")).unwrap();
    fs::write(root.join("local.txt"), "one").unwrap();
    fs::write(nested.join("story.txt"), "two").unwrap();
    fs::write(nested.join("Series/chapter.epub"), SAMPLE).unwrap();
    fs::write(extra.join("first.epub"), SAMPLE).unwrap();
    fs::write(extra.join("Notes/new.txt"), "three").unwrap();
    fs::write(root.join(".hidden/private.txt"), "skip").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&root, nested.join("loop")).unwrap();
        std::os::unix::fs::symlink(nested.join("story.txt"), root.join("link.txt")).unwrap();
    }
    let mut shelf = Folder::new(&root);
    shelf.configure(vec![extra.clone()], false);
    rescan(&mut shelf);
    assert_eq!(books(&shelf).len(), 2);

    shelf.configure(vec![extra.clone(), nested.clone(), root.clone()], true);
    let mut rows = 0;
    while !shelf.advance(ONE).unwrap() {
        assert!(!shelf.poll_changes(ONE));
        assert_eq!(books(&shelf).len(), 2);
        let count = shelf.preview().unwrap().len();
        assert!((rows..=rows + 1).contains(&count));
        rows = count;
    }
    assert_eq!(books(&shelf).len(), 4);
    assert_eq!(
        books(&shelf)[0].locations,
        [nested.join("Series/chapter.epub"), extra.join("first.epub")]
    );
    assert!(!shelf.poll_changes(NonZeroUsize::MAX));
    shelf.configure(Vec::new(), false);
    assert!(!shelf.advance(ONE).unwrap());
    shelf.cancel();
    assert_eq!(books(&shelf).len(), 4);
    assert!(shelf.preview().is_none());
    rescan(&mut shelf);
    let [local] = books(&shelf) else { panic!() };
    assert_eq!(local.title, "local.txt");
}

#[test]
fn one_probe_at_a_time_detects_nested_additions_edits_deletions_and_reconnections() {
    let temp = TempDir::new();
    let root = temp.0.join("Books");
    let extra = temp.0.join("Removable");
    let shelf_dir = root.join("Series");
    fs::create_dir_all(&shelf_dir).unwrap();
    fs::write(root.join("local.txt"), "local").unwrap();
    let mut shelf = Folder::new(&root);
    shelf.configure(vec![extra.clone()], true);
    rescan(&mut shelf);
    assert_eq!(books(&shelf).len(), 1);
    assert!(!shelf.poll_changes(NonZeroUsize::MAX));
    let refresh = |shelf: &mut Folder| {
        assert!((0..8).any(|_| shelf.poll_changes(ONE)));
        rescan(shelf);
        assert!(!shelf.poll_changes(NonZeroUsize::MAX));
    };

    let chapter = shelf_dir.join("chapter.epub");
    fs::write(&chapter, b"damaged").unwrap();
    refresh(&mut shelf);
    assert!(
        books(&shelf)
            .iter()
            .any(|b| matches!(b.availability, Availability::Unreadable(_)))
    );
    fs::write(&chapter, SAMPLE).unwrap();
    refresh(&mut shelf);
    let id = books(&shelf)[0].id.unwrap();

    fs::create_dir(&extra).unwrap();
    fs::write(extra.join("copy.epub"), SAMPLE).unwrap();
    refresh(&mut shelf);
    assert_eq!(books(&shelf)[0].locations.len(), 2);
    fs::remove_file(&chapter).unwrap();
    refresh(&mut shelf);
    assert_eq!(books(&shelf)[0].locations, [extra.join("copy.epub")]);
    let offline = temp.0.join("offline");
    fs::rename(&extra, &offline).unwrap();
    refresh(&mut shelf);
    let [book, local] = books(&shelf) else {
        panic!()
    };
    assert_eq!(book.id, Some(id));
    assert_eq!(book.availability, Availability::Missing);
    assert_eq!(local.availability, Availability::Unchecked);
    fs::rename(offline, extra).unwrap();
    refresh(&mut shelf);
    assert_eq!(books(&shelf)[0].availability, Availability::Available);
}

#[test]
fn disconnected_primary_during_descent_keeps_snapshot_and_detects_return() {
    let temp = TempDir::new();
    let root = temp.0.join("library");
    fs::create_dir_all(root.join("shelf")).unwrap();
    fs::write(root.join("shelf/book.txt"), "hello").unwrap();
    let mut shelf = Folder::new(&root);
    shelf.configure(Vec::new(), true);
    rescan(&mut shelf);
    assert!(!shelf.advance(ONE).unwrap()); // discover shelf
    assert!(!shelf.advance(ONE).unwrap()); // finish primary
    let offline = temp.0.join("offline");
    fs::rename(&root, &offline).unwrap();
    assert!(shelf.advance(ONE).is_err());
    assert!(shelf.poll_changes(ONE));
    assert!(shelf.advance(ONE).is_err());
    assert!(!shelf.poll_changes(ONE));
    assert_eq!(books(&shelf)[0].availability, Availability::Unchecked);
    fs::rename(offline, root).unwrap();
    assert!(shelf.poll_changes(ONE));
    rescan(&mut shelf);
    assert_eq!(books(&shelf).len(), 1);
}

#[test]
fn bounded_views_preserve_the_selected_file_but_share_publication_state() {
    use sinopia_storage::library::{
        marks::Marks,
        views::{Filter, Limits, Order, Scan},
    };
    let temp = TempDir::new();
    let state = temp.0.join("state");
    fs::create_dir(&state).unwrap();
    let a = temp.0.join("a.epub");
    let b = temp.0.join("B.epub");
    let damaged = temp.0.join("bad.epub");
    fs::write(&a, SAMPLE).unwrap();
    fs::write(&b, SAMPLE).unwrap();
    fs::write(&damaged, b"broken").unwrap();
    let shelf = EpubShelf::<1>::open_recent(&temp.0, &state).unwrap();
    let origin = shelf.origin();
    let bytes = a.as_os_str().len() + b.as_os_str().len() + damaged.as_os_str().len();
    for (files, path_bytes) in [(2, bytes), (3, bytes - 1)] {
        assert_eq!(
            origin
                .names(Limits { files, path_bytes })
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::FileTooLarge
        );
    }
    let mut names = origin
        .names(Limits {
            files: 3,
            path_bytes: bytes,
        })
        .unwrap();
    Order::Ascending.sort(&mut names);
    assert_eq!(names[0].as_ref(), a);
    assert_eq!(names[1].as_ref(), b);
    let mut sorted = origin.open(Some(names.clone()), Some(&b)).unwrap();
    assert_eq!(sorted.page_number(), 2);
    let id = sorted.selected().unwrap().id.unwrap();
    assert!(sorted.turn_page(Input::Previous).unwrap());
    assert!(!sorted.turn_page(Input::Previous).unwrap());
    assert_eq!(sorted.selected().unwrap().locations[0], a);
    let progress = FileProgressStore::new(&state);
    let mut cancelled = Scan::new(names.clone(), Filter::Continue).unwrap();
    assert!(!cancelled.advance(1, &state, &progress, Some(id)).unwrap());
    assert_eq!(cancelled.remaining(), 2);
    assert!(cancelled.finish().is_none());
    assert!(!state.join("recent.ids").exists());
    let mut scan = Scan::new(names, Filter::Continue).unwrap();
    assert!(scan.advance(3, &state, &progress, Some(id)).unwrap());
    let mut collection = scan.finish().unwrap();
    let mut paths = collection.paths().unwrap();
    assert_eq!(paths.len(), 2);
    Order::Descending.sort(&mut paths);
    let view = origin.open(Some(paths), Some(&a)).unwrap();
    assert_eq!(view.page_number(), 2);
    assert_eq!(view.selected().unwrap().locations[0], a);
    view.remember(id).unwrap();
    assert_eq!(
        fs::read_to_string(state.join("recent.ids")).unwrap(),
        id.to_string()
    );
    assert!(collection.prune(
        id,
        Marks {
            finished: true,
            favourite: false
        }
    ));
    assert!(collection.paths().unwrap().is_empty());
}
