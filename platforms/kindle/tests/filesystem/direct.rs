use super::*;
use sinopia_storage::library::EpubFiles;

#[test]
fn direct_open_finds_the_exact_copy_in_a_later_window_and_keeps_the_reviewed_byte() {
    let dir = Directory::new();
    for i in 0..8 {
        fs::write(dir.0.join(format!("Copy {i}.EPUB")), EPUB).unwrap();
    }
    let target = EpubFiles::open(&dir.0).unwrap().last().unwrap().unwrap();
    let id = dir.open().shelf().selected().unwrap().id.unwrap();
    let reviewed = ReadingPosition {
        chapter: Some(1),
        byte_offset: 439,
    };
    FileHost::new(&dir.state()).save(id, reviewed).unwrap();

    let mut library = Library::open_book(&dir.0, &dir.state(), &target).unwrap();
    assert_eq!(library.shelf().page_number(), 2);
    assert!(
        library
            .shelf()
            .selected()
            .unwrap()
            .locations
            .contains(&target)
    );
    assert!(!dir.state().join("recent.ids").exists());
    let trace = observe(&mut library);
    let mut panel = Panel::default();
    let last = library
        .run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut panel,
            [Back, Menu, Back, Select],
        )
        .unwrap();
    assert_eq!(last, Some(reviewed));
    assert_eq!(
        *trace.borrow(),
        [
            (id, reviewed, Cause::Open),
            (id, reviewed, Cause::Hidden),
            (id, reviewed, Cause::Shown),
            (id, reviewed, Cause::Close),
        ]
    );
    assert_eq!(library.shelf().page_number(), 2);
    assert!(panel.frames[0] == *panel.frames.last().unwrap());
    assert_eq!(
        FileHost::new(&dir.state()).load(id).unwrap(),
        Some(reviewed)
    );
}

#[test]
fn a_changed_target_never_falls_back_to_a_grouped_copy() {
    let dir = Directory::new();
    dir.books();
    fs::copy(dir.0.join("a.epub"), dir.0.join("copy.epub")).unwrap();
    let shelf = dir.open();
    let copies = shelf
        .shelf()
        .books()
        .iter()
        .find(|row| row.locations.len() == 2)
        .unwrap();
    let target = &copies.locations[1];
    let mut library = Library::open_book(&dir.0, &dir.state(), target).unwrap();
    // A different valid publication replaces the requested file after discovery.
    fs::copy(dir.0.join("b.epub"), target).unwrap();
    let mut panel = Panel::default();
    let trace = observe(&mut library);
    let mut keys = [Right].into_iter();
    assert!(
        library
            .run(PROFILE, FONT, &Limits::embedded(), &mut panel, &mut keys)
            .is_err()
    );
    assert_eq!(keys.next(), Some(Right));
    assert!(panel.frames.is_empty());
    assert!(trace.borrow().is_empty());
    assert!(!dir.state().exists());
}

#[test]
fn only_regular_visible_epub_children_are_eligible_for_direct_open() {
    let dir = Directory::new();
    let books = dir.0.join("Books");
    fs::create_dir_all(books.join("nested")).unwrap();
    fs::write(books.join("good.epub"), EPUB).unwrap();
    for name in [
        "nested/book.epub",
        "../outside.epub",
        "book.part",
        ".hidden.epub",
    ] {
        let path = books.join(name);
        fs::write(&path, EPUB).unwrap();
        assert!(Library::open_book(&books, &dir.state(), &path).is_err());
    }
    assert!(Library::open_book(&books, &dir.state(), &books.join("nested/../good.epub")).is_err());
    assert!(Library::open_book(&books, &dir.state(), &books.join("missing.epub")).is_err());
    #[cfg(unix)]
    {
        let outside = dir.0.join("outside.epub");
        let linked = books.join("linked.epub");
        std::os::unix::fs::symlink(&outside, &linked).unwrap();
        assert!(Library::open_book(&books, &dir.state(), &linked).is_err());
        let alias = books.join("alias.epub");
        fs::hard_link(&outside, &alias).unwrap();
        assert!(Library::open_book(&books, &dir.state(), &alias).is_err());
    }
    assert!(!dir.state().exists());
}
