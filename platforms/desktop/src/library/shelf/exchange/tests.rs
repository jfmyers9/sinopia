use super::*;
use crate::library::tests::{EPUB, LibraryDir};
use sinopia_core::{ReadingPosition, controls::Cause};
use sinopia_device::annotations::Marks;
use sinopia_device::{Tools, annotations::Mark};
use std::{
    fs,
    time::{Duration, Instant},
};

fn settle(view: &mut impl WindowView) {
    let start = Instant::now();
    while view.advance() || view.pending_work() {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(1));
    }
}
fn bookmark(offset: u64) -> Mark {
    Mark {
        start: ReadingPosition {
            chapter: Some(0),
            byte_offset: offset,
        },
        end: None,
        excerpt: "Tide".into(),
    }
}

#[test]
fn shelf_reviews_one_title_then_separately_copies_and_imports_activity() {
    let temp = LibraryDir::new();
    let card = tempfile::tempdir().unwrap();
    fs::write(temp.books().join("a.epub"), EPUB).unwrap();
    let frame = Frame::new(320, 400, 128000).unwrap();
    let mut app = temp.browser();
    app.layout_shelf(&frame, 100);
    settle(&mut app);
    let id = app.catalog.selected().unwrap().id.unwrap();
    let local = app.shelf.cache.progress.clone().unwrap();
    Marks::load(&local, id).unwrap().add(bookmark(0)).unwrap();
    let mut mark = bookmark(8);
    mark.end = Some(12);
    Marks::load(card.path(), id)
        .unwrap()
        .add(mark.clone())
        .unwrap();
    let mut tools = Tools::new(Some(card.path()));
    tools.event(id, bookmark(0).start, Cause::Open);
    tools.event(id, mark.start, Cause::Turn);
    tools.event(id, mark.start, Cause::Close);
    assert_eq!(app.shortcut(Shortcut::Devices, &frame), Change::Redraw);
    app.shelf.exchange.picking = Some(Kind::X4);
    app.review_reader(card.path());
    settle(&mut app);
    let mut pixels = vec![0; 128000];
    app.paint_shelf(&mut pixels, 320, 0xffffff, 0);
    let hits = app.shelf.hits.borrow();
    assert_eq!(hits.len(), 5);
    assert!(hits.iter().all(|(r, _)| r.1 + r.3 <= 400));
    drop(hits);
    assert_eq!(Marks::load(&local, id).unwrap().entries(), [bookmark(0)]);
    assert_eq!(
        Marks::load(card.path(), id).unwrap().entries(),
        [mark.clone()]
    );
    for action in [
        Action::Marks,
        Action::ApplyMarks(passages::Choice::Import),
        Action::Back,
        Action::Marks,
        Action::ApplyMarks(passages::Choice::Export),
        Action::Back,
        Action::Statistics,
        Action::ApplyStatistics,
        Action::Back,
        Action::Statistics,
        Action::Back,
    ] {
        let index = app
            .shelf
            .exchange
            .rows()
            .iter()
            .position(|row| row.1 == action)
            .unwrap_or_else(|| panic!("missing action {action:?}"));
        for _ in 0..index {
            app.command(Command::Down, &frame);
        }
        app.command(Command::Select, &frame);
        settle(&mut app);
    }
    let mut scan = app.statistics.overview().unwrap().unwrap();
    while !scan.advance(1).unwrap() {}
    assert_eq!(scan.overview().totals.turns, 1);
    assert_eq!(scan.overview().books, 1);
    for dir in [card.path(), &local] {
        assert_eq!(
            Marks::load(dir, id).unwrap().entries(),
            [bookmark(0), mark.clone()]
        );
    }
    assert_eq!(app.command(Command::Back, &frame), Change::Redraw);
    assert_eq!(app.command(Command::Back, &frame), Change::Closed);
    assert!(!app.menu_open());
    assert_eq!(app.catalog.selected().unwrap().id, Some(id));
}

#[test]
fn changed_source_rejects_previously_reviewed_copy() {
    let local = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let id = sinopia_core::BookId::for_text("a");
    let mut saved = Marks::load(card.path(), id).unwrap();
    saved.add(bookmark(0)).unwrap();
    let preview = passages::Plan::preview(
        local.path(),
        card.path(),
        &local.path().join("baseline"),
        id,
    )
    .unwrap();
    saved.add(bookmark(2)).unwrap();
    assert!(preview.apply(passages::Choice::Import).is_err());
    assert!(!local.path().join("annotations").exists());
    assert!(profile::separate(card.path(), card.path()).is_err());
}

#[test]
fn remembered_card_reconnects_and_position_conflicts_require_review() {
    use sinopia_core::ProgressStore;
    use sinopia_storage::FileProgressStore;
    let temp = LibraryDir::new();
    let card = tempfile::tempdir().unwrap();
    let root = card.path().join("Sinopia");
    fs::create_dir(&root).unwrap();
    fs::write(temp.books().join("clock.epub"), EPUB).unwrap();
    let frame = Frame::new(320, 360, 115200).unwrap();
    let mut app = temp.browser();
    app.layout_shelf(&frame, 100);
    settle(&mut app);
    let id = app.catalog.selected().unwrap().id.unwrap();
    let mut desktop = FileProgressStore::new(app.shelf.cache.progress.clone().unwrap());
    let mut reader = FileProgressStore::on_fat(&root);
    let a = bookmark(0).start;
    let b = ReadingPosition {
        chapter: Some(1),
        byte_offset: 0,
    };
    desktop.save(id, a).unwrap();
    reader.save(id, b).unwrap();
    app.shortcut(Shortcut::Devices, &frame);
    app.shelf.exchange.picking = Some(Kind::X4);
    app.review_reader(&root);
    settle(&mut app);
    drop(app);

    let mut app = temp.browser();
    app.layout_shelf(&frame, 100);
    settle(&mut app);
    app.shortcut(Shortcut::Devices, &frame);
    for action in [
        Action::Manage(Kind::X4),
        Action::Reconnect(Kind::X4),
        Action::Position,
    ] {
        assert_eq!(app.shelf.exchange.rows()[0].1, action);
        app.command(Command::Select, &frame);
        settle(&mut app);
    }
    let Page::Positions(plan) = &app.shelf.exchange.page else {
        panic!("missing position preview")
    };
    assert_eq!(plan.desktop.at, Some(a));
    assert_eq!(plan.reader.at, Some(b));
    assert!(!plan.reader.excerpt.is_empty());
    let mut pixels = vec![0; 115200];
    app.paint_shelf(&mut pixels, 320, 0xffffff, 0);
    assert!(
        app.shelf
            .hits
            .borrow()
            .iter()
            .all(|(r, _)| r.1 + r.3 <= 360)
    );
    assert_eq!(app.shelf.exchange.rows()[0].1, Action::Back);
    app.command(Command::Select, &frame);
    assert_eq!(reader.load(id).unwrap(), Some(b));
    assert_eq!(desktop.load(id).unwrap(), Some(a));
    app.exchange_action(Action::Position, &frame);
    settle(&mut app);
    let changed = ReadingPosition {
        chapter: Some(1),
        byte_offset: 10,
    };
    reader.save(id, changed).unwrap();
    app.exchange_action(Action::UseReader, &frame);
    settle(&mut app);
    assert!(app.shelf.exchange.error.is_some());
    assert_eq!(desktop.load(id).unwrap(), Some(a));
    app.exchange_action(Action::Position, &frame);
    settle(&mut app);
    app.exchange_action(Action::UseReader, &frame);
    settle(&mut app);
    assert_eq!(desktop.load(id).unwrap(), Some(changed));
    assert!(!app.shelf.exchange.busy());
    assert!(app.catalog.is_recent(app.catalog.selected().unwrap()));
    for _ in 0..3 {
        app.command(Command::Back, &frame);
    }
    settle(&mut app);
    app.command(Command::Select, &frame);
    assert_eq!(app.content().chapter_title(), Some("The Green Buoy"));
    app.command(Command::Back, &frame);
    assert_eq!(desktop.load(id).unwrap(), Some(changed));
}

#[test]
fn shelf_can_exclude_a_title_before_publication_and_reject_a_damaged_save() {
    let temp = LibraryDir::new();
    let card = tempfile::tempdir().unwrap();
    let root = card.path().join("Sinopia");
    fs::create_dir(&root).unwrap();
    fs::write(temp.books().join("clock.epub"), EPUB).unwrap();
    let frame = Frame::new(320, 360, 115200).unwrap();
    let mut app = temp.browser();
    app.layout_shelf(&frame, 100);
    settle(&mut app);
    let id = app.catalog.selected().unwrap().id.unwrap();
    app.shortcut(Shortcut::Devices, &frame);
    app.shelf.exchange.picking = Some(Kind::X4);
    app.review_reader(&root);
    settle(&mut app);
    for action in [Action::Books, Action::SendAll, Action::Titles] {
        app.exchange_action(action, &frame);
        settle(&mut app);
    }
    let rows = app.shelf.exchange.rows();
    assert!(rows[0].0.contains("The Tide Clock"));
    app.command(Command::Select, &frame);
    app.command(Command::Back, &frame);
    assert!(
        !app.shelf
            .exchange
            .rows()
            .iter()
            .any(|r| r.1 == Action::ApplyBooks)
    );
    assert!(!root.join("Books").exists());
    for action in [
        Action::Titles,
        Action::Toggle(0),
        Action::Back,
        Action::ApplyBooks,
    ] {
        app.exchange_action(action, &frame);
        settle(&mut app);
    }
    assert_eq!(
        fs::read(root.join(format!("Books/{id}.epub"))).unwrap(),
        EPUB
    );
    app.command(Command::Back, &frame);
    let save = root.join(format!("{id}.position"));
    fs::write(&save, b"truncated").unwrap();
    app.exchange_action(Action::Position, &frame);
    settle(&mut app);
    assert!(app.shelf.exchange.error.is_some());
    assert_eq!(fs::read(save).unwrap(), b"truncated");
}

#[cfg(unix)]
#[test]
fn replacement_card_at_the_same_path_does_not_inherit_deletions() {
    let temp = LibraryDir::new();
    let card = tempfile::tempdir().unwrap();
    let root = card.path().join("Sinopia");
    fs::create_dir(&root).unwrap();
    fs::write(temp.books().join("clock.epub"), EPUB).unwrap();
    let frame = Frame::new(320, 360, 115200).unwrap();
    let mut app = temp.browser();
    app.layout_shelf(&frame, 100);
    settle(&mut app);
    let id = app.catalog.selected().unwrap().id.unwrap();
    let local = app.shelf.cache.progress.clone().unwrap();
    Marks::load(&local, id).unwrap().add(bookmark(0)).unwrap();
    app.shortcut(Shortcut::Devices, &frame);
    app.shelf.exchange.picking = Some(Kind::X4);
    app.review_reader(&root);
    settle(&mut app);
    let first = app.shelf.exchange.folder.as_ref().unwrap().clone();
    first
        .passages()
        .unwrap()
        .apply(passages::Choice::Export)
        .unwrap();
    Marks::load(&root, id)
        .unwrap()
        .replace_with(std::iter::empty())
        .unwrap();
    assert_eq!(first.passages().unwrap().deleted_on_reader, 1);
    fs::rename(&root, card.path().join("old")).unwrap();
    fs::create_dir(&root).unwrap();
    assert!(first.check().is_err());
    let mut second = first.clone();
    second.device = Profile::inspect(&root).unwrap();
    let review = second.passages().unwrap();
    assert_eq!(review.deleted_on_reader, 0);
    assert_eq!(review.to_reader, 1);
    assert!(!review.can_apply(passages::Choice::Delete));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
}

#[test]
fn review_individual_removals_keeps_choices_private_until_confirmed() {
    let temp = LibraryDir::new();
    let card = tempfile::tempdir().unwrap();
    let root = card.path().join("Sinopia");
    fs::create_dir(&root).unwrap();
    fs::write(temp.books().join("clock.epub"), EPUB).unwrap();
    let frame = Frame::new(320, 360, 115200).unwrap();
    let mut app = temp.browser();
    app.layout_shelf(&frame, 100);
    settle(&mut app);
    let id = app.catalog.selected().unwrap().id.unwrap();
    let local = app.shelf.cache.progress.clone().unwrap();
    let a = bookmark(10);
    let b = bookmark(20);
    Marks::load(&local, id)
        .unwrap()
        .replace_with([&a, &b])
        .unwrap();
    app.shortcut(Shortcut::Devices, &frame);
    app.shelf.exchange.picking = Some(Kind::X4);
    app.review_reader(&root);
    settle(&mut app);
    app.exchange_action(Action::Marks, &frame);
    settle(&mut app);
    app.exchange_action(Action::ApplyMarks(passages::Choice::Export), &frame);
    settle(&mut app);
    app.command(Command::Back, &frame);
    Marks::load(&local, id).unwrap().replace_with([&b]).unwrap();
    Marks::load(&root, id).unwrap().replace_with([&a]).unwrap();
    app.exchange_action(Action::Marks, &frame);
    settle(&mut app);
    let choose = |v: &mut Exchange, a| v.rows().iter().position(|r| r.1 == a).unwrap();
    let row = choose(&mut app.shelf.exchange, Action::ChooseDeletions);
    app.choose_item(row, &frame);
    let ex = &app.shelf.exchange;
    assert!(ex.lines(&app.catalog, 1)[0].contains("Desktop"));
    assert!(ex.lines(&app.catalog, 2)[0].contains("X4 Pro"));
    assert_ne!(ex.lines(&app.catalog, 1)[1], ex.lines(&app.catalog, 2)[1]);
    // Keep the first, remove the second. Both have the same caption.
    app.command(Command::Down, &frame);
    app.command(Command::Down, &frame);
    app.command(Command::Select, &frame);
    assert_eq!(app.shelf.focus, 2);
    assert!(app.shelf.exchange.rows()[2].0.starts_with("[  ]"));
    app.choose_item(0, &frame);
    assert_eq!(
        app.shelf.exchange.lines(&app.catalog, 0)[1],
        "Restore 1 · Remove 1"
    );
    app.command(Command::Back, &frame);
    assert!(app.shelf.exchange.rows()[2].0.starts_with("[  ]"));
    app.choose_item(0, &frame);
    assert_eq!(
        Marks::load(&local, id).unwrap().entries(),
        std::slice::from_ref(&b)
    );
    assert_eq!(
        Marks::load(&root, id).unwrap().entries(),
        std::slice::from_ref(&a)
    );
    let confirm = choose(
        &mut app.shelf.exchange,
        Action::ApplyMarks(passages::Choice::Custom),
    );
    app.choose_item(confirm, &frame);
    settle(&mut app);
    assert!(app.shelf.exchange.error.is_none());
    for path in [&local, &root] {
        assert_eq!(
            Marks::load(path, id).unwrap().entries(),
            std::slice::from_ref(&a)
        );
    }
}

#[test]
fn exchange_uses_the_visible_library_and_blocks_incomplete_receives() {
    use crate::library::sources::Edit;
    for kind in [Kind::X4, Kind::Kindle] {
        let temp = LibraryDir::new();
        let watched = tempfile::tempdir().unwrap();
        let series = watched.path().join("Series");
        fs::create_dir(&series).unwrap();
        fs::write(series.join("Clock.epub"), EPUB).unwrap();
        let card = tempfile::tempdir().unwrap();
        let (dir, books) = match kind {
            Kind::X4 => (card.path().join("Sinopia"), card.path().join("Books")),
            Kind::Kindle => (card.path().join("state"), card.path().join("books")),
        };
        fs::create_dir(&dir).unwrap();
        fs::create_dir(&books).unwrap();
        let frame = Frame::new(480, 640, 480 * 640).unwrap();
        let mut app = temp.browser();
        app.layout_shelf(&frame, 100);
        settle(&mut app);
        app.catalog
            .edit_sources(Edit::Watch(watched.path().into()))
            .unwrap();
        app.catalog.edit_sources(Edit::ToggleSubfolders).unwrap();
        settle(&mut app);
        let id = app.catalog.selected().unwrap().id.unwrap();
        app.shortcut(Shortcut::Devices, &frame);
        app.shelf.exchange.picking = Some(kind);
        app.review_reader(&dir);
        settle(&mut app);
        for action in [Action::Books, Action::Send, Action::ApplyBooks] {
            app.exchange_action(action, &frame);
            settle(&mut app);
        }
        assert_eq!(fs::read(books.join(format!("{id}.epub"))).unwrap(), EPUB);
        for action in [Action::Back, Action::Books, Action::Receive] {
            app.exchange_action(action, &frame);
            settle(&mut app);
        }
        let Page::Delivery(plan, true) = &app.shelf.exchange.page else {
            panic!("missing preview")
        };
        assert_eq!(plan.counts().unchanged, 1);
        assert_eq!(plan.counts().added, 0);
        app.command(Command::Back, &frame);
        drop(watched);
        app.exchange_action(Action::SendAll, &frame);
        settle(&mut app);
        assert!(app.shelf.exchange.lines(&app.catalog, 0)[3].contains("offline"));
        app.command(Command::Back, &frame);
        app.exchange_action(Action::Receive, &frame);
        settle(&mut app);
        assert_eq!(
            app.shelf.exchange.error,
            Some("Reconnect watched folders to receive")
        );
        assert!(!temp.books().join(format!("{id}.epub")).exists());
    }
}

#[cfg(feature = "networking")]
#[test]
fn comparison_pins_the_requested_copy_across_pages() {
    let temp = LibraryDir::new();
    for i in 0..9 {
        fs::write(temp.books().join(format!("{i}.epub")), EPUB).unwrap();
    }
    let frame = Frame::new(640, 800, 512000).unwrap();
    let mut app = temp.browser();
    app.layout_shelf(&frame, 100);
    settle(&mut app);
    app.shortcut(Shortcut::Devices, &frame);
    app.exchange_action(Action::Sync, &frame);
    assert_eq!(app.shelf.exchange.rows().len(), 9);
    app.exchange_action(Action::CopiesPage(Input::Next), &frame);
    assert_eq!(app.shelf.exchange.rows().len(), 2);
    app.exchange_action(Action::CopyFile(0), &frame);
    settle(&mut app);
    assert!(matches!(&app.shelf.exchange.page, Page::Sync(_, _, _, book)
        if book.path == temp.books().join("8.epub")));
}
