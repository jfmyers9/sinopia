use super::*;
use crate::library::{
    catalog::{Catalog, Order},
    marks::{self, Mark},
};
use sinopia_core::{Frame, Input};
use winit::keyboard::Key;

const EPUB: &[u8] = include_bytes!("../../../tests/fixtures/the-tide-clock.epub");

fn catalog(root: &Path) -> Catalog {
    let mut shelf = Catalog::new(root.join("books"), Some(root.join("state")));
    while shelf.advance() {}
    shelf
}

fn frame() -> Frame {
    Frame::new(480, 800, 384_000).unwrap()
}

#[test]
fn named_membership_survives_renames_copies_and_search_without_opening_a_book() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("books");
    fs::create_dir(&folder).unwrap();
    let frame = frame();
    fs::write(folder.join("a.txt"), "An unopened book").unwrap();
    fs::write(folder.join("original.epub"), EPUB).unwrap();
    fs::write(folder.join("copy.epub"), EPUB).unwrap();
    let mut shelf = catalog(root.path());
    let empty = shelf.create_collection("Later", false, &frame).unwrap();
    let current = shelf
        .create_collection("  Été 東京  ", true, &frame)
        .unwrap();
    assert_eq!(shelf.collections()[current].name(), "Été 東京");
    assert!(shelf.in_collection(current, shelf.selected().unwrap()));
    assert!(shelf.step(Input::Next));
    assert_eq!(shelf.selected().unwrap().locations.len(), 2);
    assert!(shelf.toggle_collection(current, &frame).unwrap());
    assert!(!shelf.is_recent(shelf.selected().unwrap()));
    assert!(!root.path().join("state/library-recent-v1").exists());
    drop(shelf);

    fs::rename(folder.join("a.txt"), folder.join("z.txt")).unwrap();
    fs::rename(folder.join("original.epub"), folder.join("new.epub")).unwrap();
    let mut shelf = catalog(root.path());
    shelf.set_collection(Some(current));
    assert_eq!(shelf.len(), 2);
    shelf.step(Input::Next);
    assert_eq!(shelf.selected().unwrap().title, "z.txt");
    shelf.search.focus();
    shelf.search.edit(&Key::Character("new.epub".into()));
    shelf.refilter();
    assert_eq!(shelf.len(), 1);
    assert_eq!(shelf.selected().unwrap().title, "The Tide Clock");
    shelf.rename_collection(current, "Revisit").unwrap();
    shelf.delete_collection(empty).unwrap();
    assert_eq!(shelf.active_collection(), Some(0));
    assert_eq!(shelf.collections()[0].name(), "Revisit");
    shelf.clear_filters();
    assert!(!shelf.search.focused());
    assert_eq!(shelf.selected().unwrap().title, "z.txt");
    shelf.set_collection(Some(0));
    assert!(!shelf.toggle_collection(0, &frame).unwrap());
    assert_eq!(shelf.len(), 1);
    assert_eq!(shelf.selected().unwrap().title, "The Tide Clock");
    assert!(!shelf.toggle_collection(0, &frame).unwrap());
    assert_eq!(shelf.len(), 0);
    assert!(shelf.create_collection("No book", true, &frame).is_err());
    assert_eq!(catalog(root.path()).collections()[0].len(), 0);
    shelf.delete_collection(0).unwrap();
    assert_eq!(shelf.active_collection(), None);
    assert_eq!(shelf.len(), 2);
    assert_eq!(shelf.selected().unwrap().title, "The Tide Clock");
    assert!(catalog(root.path()).collections().is_empty());
    assert_eq!(fs::read(folder.join("new.epub")).unwrap(), EPUB);
}

#[test]
fn continue_filter_excludes_finished_unopened_and_missing_preserving_focus() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("books");
    fs::create_dir(&folder).unwrap();
    let frame = frame();
    for i in 0..12 {
        fs::write(folder.join(format!("{i:02}.txt")), format!("Story {i}")).unwrap();
    }
    let mut shelf = catalog(root.path());
    shelf.set_page_size(12);
    for index in [8, 10, 11] {
        assert!(shelf.focus_row(index));
        let book = shelf.selected().unwrap();
        let (id, _) = marks::identity(book, &frame).unwrap();
        shelf.opened(&book.locations[0].clone(), id);
    }
    assert_eq!(shelf.selected().unwrap().title, "11.txt");
    shelf.toggle_mark(Mark::Finished, &frame);
    assert_eq!(shelf.selected().unwrap().title, "11.txt");
    shelf.set_page_size(3);
    assert_eq!(shelf.navigation().page_number(), 4);
    assert_eq!(shelf.selected().unwrap().title, "11.txt");
    shelf.toggle_continue();
    assert_eq!(shelf.len(), 2);
    assert_eq!(shelf.selected().unwrap().title, "10.txt");
    shelf.toggle_mark(Mark::Favourite, &frame);
    shelf.toggle_filter(Mark::Favourite);
    assert_eq!(shelf.len(), 1);
    shelf.toggle_mark(Mark::Finished, &frame);
    assert_eq!(shelf.len(), 0);
    shelf.clear_filters();
    assert!(shelf.order == Order::Continue);
    assert_eq!(shelf.len(), 12);
    assert_eq!(shelf.selected().unwrap().title, "10.txt");
    let mut shelf = catalog(root.path());
    assert_eq!(shelf.selected().unwrap().title, "08.txt");
    shelf.toggle_continue();
    assert_eq!(shelf.len(), 1);
    fs::rename(folder.join("08.txt"), folder.join("renamed.txt")).unwrap();
    shelf.rescan();
    while shelf.advance() {}
    assert_eq!(shelf.len(), 1);
    assert_eq!(shelf.selected().unwrap().title, "renamed.txt");
    fs::remove_file(folder.join("renamed.txt")).unwrap();
    shelf.rescan();
    while shelf.advance() {}
    assert_eq!(shelf.len(), 0);
}

#[test]
fn stale_or_failed_mutations_leave_saved_and_visible_collections_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let mut first = Collections::default();
    first.edit(Some(dir), |c| c.create("旅行")).unwrap();
    let mut stale = Collections::load(dir).unwrap();
    first
        .edit(Some(dir), |c| c.rename(0, "Favourites 2"))
        .unwrap();
    let saved = fs::read(dir.join(FILE)).unwrap();
    assert_eq!(stale.edit(Some(dir), |c| c.delete(0)), Err(CHANGED));
    assert_eq!(stale.entries()[0].name(), "旅行");
    assert!(
        first
            .edit(Some(dir), |c| c.create(" favourites 2 "))
            .is_err()
    );
    assert!(first.edit(Some(dir), |c| c.rename(0, "Bad\nname")).is_err());
    let staged = dir
        .join(FILE)
        .with_extension(format!("{}.tmp", std::process::id()));
    fs::create_dir(staged).unwrap();
    assert_eq!(first.edit(Some(dir), |c| c.delete(0)), Err(SAVE));
    assert_eq!(first.entries()[0].name(), "Favourites 2");
    assert_eq!(fs::read(dir.join(FILE)).unwrap(), saved);
}

#[test]
fn reject_oversized_and_truncated_records_before_any_rewrite() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let path = dir.join(FILE);
    File::create(&path)
        .unwrap()
        .set_len(MAX_BYTES as u64 + 1)
        .unwrap();
    assert!(Collections::load(dir).is_err());
    for bad in [
        "+ Library\n",
        "+ A\n+ a\nend\n",
        "+ Books\nxxxx \nend\n",
        "0000000000000000 \nend\n",
    ] {
        fs::write(&path, bad).unwrap();
        assert!(
            Collections::default()
                .edit(Some(dir), |c| c.create("New"))
                .is_err()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), bad);
    }
    let mut c = Collections::default();
    assert!(c.create(&"界".repeat(49)).is_err());
    for i in 0..MAX_COLLECTIONS {
        c.create(&format!("Group {i}")).unwrap();
    }
    assert_eq!(c.create("One too many"), Err(FULL));
    for i in 0..MAX_MEMBERS {
        c.toggle(0, BookId::from_key(&format!("{i:016x}")).unwrap(), None)
            .unwrap();
    }
    let first = BookId::from_key("0000000000000000").unwrap();
    assert_eq!(c.toggle(1, first, None), Err(FULL));
    assert_eq!(c.toggle(0, first, None), Ok(false));
    assert_eq!(c.toggle(1, first, None), Ok(true));
}
