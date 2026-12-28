use super::*;
use crate::{
    library::tests::{EPUB, LibraryDir, TEXT},
    notebook::{Color, Notebook},
    window::{Shortcut, WindowView},
};
use sinopia_core::{BookId, ProgressStore, Publication, ReadingPosition};
use sinopia_device::annotations::{Mark, Marks};
use sinopia_storage::FileProgressStore;
use std::{
    fs,
    time::{Duration, Instant},
};

fn settle(view: &mut dyn WindowView) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let changed = view.advance();
        if !changed && !view.pending_work() {
            break;
        }
        assert!(Instant::now() < deadline);
        if !changed {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
fn highlight(chapter: Option<u32>, start: usize, end: usize) -> Mark {
    Mark {
        start: ReadingPosition {
            chapter,
            byte_offset: start as u64,
        },
        end: Some(end as u64),
        excerpt: "Short preview".into(),
    }
}
#[test]
fn search_complete_quote_and_note_export_only_matches_then_jump() {
    let dir = LibraryDir::new();
    let progress = dir.books().parent().unwrap().join("progress");
    fs::write(dir.books().join("Letter.txt"), TEXT).unwrap();
    fs::write(dir.books().join("Other.epub"), EPUB).unwrap();
    let text = std::str::from_utf8(TEXT).unwrap();
    let id = BookId::for_text(text);
    let start = text.find("Dad,").unwrap();
    let end = text.floor_char_boundary(start + 1800);
    let mark = highlight(None, start, end);
    let mut notes = Notebook::load(&progress, id).unwrap();
    notes
        .add(Entry {
            mark: mark.clone(),
            quote: text[start..end].into(),
            note: "Check the harbour bell".into(),
            color: Color::Blue,
            shared: false,
        })
        .unwrap();
    let epub = Publication::open(EPUB).unwrap();
    let chapter = epub.open_chapter(0).unwrap().unwrap();
    let range = &chapter.text()[..chapter.text().floor_char_boundary(128)];
    Marks::load(&progress, epub.book_id())
        .unwrap()
        .add(highlight(Some(0), 0, range.len()))
        .unwrap();
    let frame = Frame::new(640, 480, 640 * 480).unwrap();
    let mut app = dir.browser();
    app.layout_shelf(&frame, 100);
    assert_eq!(app.shortcut(Shortcut::Notebook, &frame), Change::Opened);
    settle(&mut app);
    assert_eq!(app.notebook.as_ref().unwrap().data.len, 2);
    let target = progress.join("out.md");
    let export = |app: &dyn WindowView| {
        let mut file = File::create(&target).unwrap();
        let n = app.notebook_export(&mut file).unwrap();
        (n, fs::read_to_string(&target).unwrap())
    };
    let (n, all) = export(&app);
    assert_eq!(n, 2);
    assert!(all.contains("The Tide Clock") && all.contains(range.lines().last().unwrap()));
    app.shortcut(Shortcut::Search, &frame);
    app.paste_text("CHECK THE HARBOUR", &frame);
    settle(&mut app);
    let (n, filtered) = export(&app);
    assert_eq!(n, 1);
    assert!(filtered.contains("Letter.txt") && filtered.contains("Check the harbour bell"));
    assert!(filtered.contains(text[start..end].lines().last().unwrap()));
    app.search_key(&Key::Named(NamedKey::Tab), &frame);
    let mut rgb = vec![0; 640 * 480];
    app.paint_shelf(&mut rgb, 640, 0xffffff, 0x151515);
    assert!(rgb.contains(&0x4994cc));
    #[cfg(target_os = "macos")]
    {
        app.touch(Gesture::Tap(510, 26), &frame);
        assert!(app.take_notebook_export());
        assert!(!app.take_notebook_export());
    }
    assert_eq!(app.notebook.as_ref().unwrap().detail, 0);
    app.command(Command::Right, &frame);
    assert!(app.notebook.as_ref().unwrap().detail > 0);
    let store = FileProgressStore::new(&progress);
    assert_eq!(store.load(id).unwrap(), None);
    app.touch(Gesture::Tap(575, 446), &frame);
    assert!(!app.notebook_open());
    assert_eq!(store.load(id).unwrap(), Some(mark.start));
}

#[test]
fn cancelling_and_replaced_text_never_publish_a_position() {
    let dir = LibraryDir::new();
    let progress = dir.books().parent().unwrap().join("progress");
    let path = dir.books().join("old.txt");
    fs::write(&path, TEXT).unwrap();
    let text = std::str::from_utf8(TEXT).unwrap();
    let id = BookId::for_text(text);
    Marks::load(&progress, id)
        .unwrap()
        .add(highlight(None, 16, 260))
        .unwrap();
    let frame = Frame::new(480, 800, 384000).unwrap();
    let mut app = dir.browser();
    app.shortcut(Shortcut::Notebook, &frame);
    while app.advance() {}
    assert_eq!(app.command(Command::Back, &frame), Change::Closed);
    assert!(!app.notebook_open());
    app.shortcut(Shortcut::Notebook, &frame);
    settle(&mut app);
    app.shortcut(Shortcut::Search, &frame);
    app.paste_text("brass teeth", &frame);
    settle(&mut app);
    assert_eq!(app.notebook.as_ref().unwrap().data.len, 1);
    fs::write(&path, "replacement book").unwrap();
    app.search_key(&Key::Named(NamedKey::Enter), &frame);
    assert!(app.notebook_open());
    assert!(app.reader.is_none());
    assert_eq!(FileProgressStore::new(&progress).load(id).unwrap(), None);
}

#[test]
fn long_quote_search_is_batched_and_cancelled_by_edits() {
    let dir = LibraryDir::new();
    let progress = dir.books().parent().unwrap().join("progress");
    let text = "École\n\nharbour ".repeat(3500);
    let id = BookId::for_text(&text);
    let entries: Vec<_> = (0..8)
        .map(|i| Entry {
            mark: highlight(None, i, i + text.len()),
            quote: text.clone(),
            note: "My note".into(),
            color: Color::Pink,
            shared: false,
        })
        .collect();
    Notebook::seed(&progress, id, &entries);
    let mut app = dir.browser();
    let frame = Frame::new(480, 800, 384000).unwrap();
    app.shortcut(Shortcut::Notebook, &frame);
    app.shortcut(Shortcut::Search, &frame);
    app.paste_text("ÉCOLE harbour", &frame);
    settle(&mut app);
    assert_eq!(app.notebook.as_ref().unwrap().data.len, 8);
    app.paste_text(" missing", &frame);
    assert!(!app.advance());
    assert!(app.pending_work());
    let mut out = tempfile::tempfile().unwrap();
    assert!(app.notebook_export(&mut out).is_err());
    assert_eq!(out.metadata().unwrap().len(), 0);
    // Coalesce edits while the old worker has yet to publish its result.
    app.search_key(&Key::Named(NamedKey::Clear), &frame);
    app.paste_text("my NOTE", &frame);
    settle(&mut app);
    assert_eq!(app.notebook.as_ref().unwrap().data.len, 8);
    app.paste_text(" missing", &frame);
    settle(&mut app);
    assert_eq!(app.notebook.as_ref().unwrap().data.len, 0);
}

#[test]
fn find_and_export_the_16385th_annotation_above_32_mib() {
    let dir = LibraryDir::new();
    let progress = dir.books().parent().unwrap().join("progress");
    let id = |i| BookId::from_key(&format!("{i:016x}")).unwrap();
    let mut entries: Vec<_> = (0..1024)
        .map(|i| Entry {
            mark: highlight(Some(0), i, i + 2048),
            quote: "a".repeat(2048),
            note: "Unrelated".into(),
            color: Color::Pink,
            shared: false,
        })
        .collect();
    for i in 0..16 {
        Notebook::seed(&progress, id(i), &entries);
    }
    entries[0].note = "Last lighthouse".into();
    Notebook::seed(&progress, id(16), &entries[..1]);
    // Count scanning, anonymous result staging, paging and row decoding.
    // Excludes fixtures, stack, OS buffers and disk usage.
    let usage = allocation_counter::measure(|| {
        let mut data = scan::load(&progress, vec![], "", || false).unwrap();
        assert_eq!(data.len, 16_385);
        for i in [1023, 1024, 16_384, 0, 16_384] {
            data.focus(i).unwrap();
            let (book, entry) = data.row(i).unwrap();
            assert_eq!(book.id, id(i / 1024));
            assert_eq!(entry.mark.start.byte_offset, (i % 1024) as u64);
        }
    });
    assert!(usage.bytes_max < 8 << 20, "{usage:?}");
    let mut app = dir.browser();
    let frame = Frame::new(480, 800, 384000).unwrap();
    app.shortcut(Shortcut::Notebook, &frame);
    app.shortcut(Shortcut::Search, &frame);
    app.paste_text("last LIGHTHOUSE", &frame);
    settle(&mut app);
    assert_eq!(app.notebook.as_ref().unwrap().status(), "1 of 1");
    // A concurrent edit cannot change the rows being exported.
    Notebook::seed(&progress, id(16), &[]);
    let target = progress.join("result.md");
    assert_eq!(crate::notebook_export::save(&app, &target).unwrap(), 1);
    // The small export fits entirely in the buffer. A failed final flush
    // must propagate before the caller can publish anything.
    assert!(
        app.notebook_export(&mut File::open(&target).unwrap())
            .is_err()
    );
    let export = fs::read_to_string(target).unwrap();
    assert!(export.contains("Last lighthouse"));
    assert!(!export.contains("Unrelated"));
}

#[test]
fn stale_first_location_does_not_hide_a_duplicate_or_its_full_quote() {
    let dir = LibraryDir::new();
    let progress = dir.books().parent().unwrap().join("progress");
    for name in ["first.epub", "second.epub"] {
        fs::write(dir.books().join(name), EPUB).unwrap();
    }
    let epub = Publication::open(EPUB).unwrap();
    let chapter = epub.open_chapter(0).unwrap().unwrap();
    let quote = &chapter.text()[..chapter.text().floor_char_boundary(256)];
    Marks::load(&progress, epub.book_id())
        .unwrap()
        .add(highlight(Some(0), 0, quote.len()))
        .unwrap();
    let mut app = dir.browser();
    while app.catalog.advance() {}
    let paths = &app.catalog.books()[0].locations;
    assert_eq!(paths.len(), 2);
    let second = paths[1].clone();
    fs::remove_file(&paths[0]).unwrap();
    let frame = Frame::new(480, 800, 384000).unwrap();
    app.shortcut(Shortcut::Notebook, &frame);
    settle(&mut app);
    let (book, entry) = app.notebook.as_ref().unwrap().row(0).unwrap();
    assert_eq!(book.path.as_ref(), Some(&second));
    assert_eq!(entry.quote, quote);
    app.command(Command::Select, &frame);
    assert!(app.reader.is_some());
}

#[test]
fn notebook_jump_rechecks_copies_when_the_file_changes_after_search() {
    let dir = LibraryDir::new();
    let progress = dir.books().parent().unwrap().join("progress");
    let paths = ["a.epub", "b.epub", "c.epub"].map(|name| dir.books().join(name));
    for path in &paths {
        fs::write(path, EPUB).unwrap();
    }
    let id = Publication::open(EPUB).unwrap().book_id();
    let mark = highlight(Some(0), 8, 16);
    Marks::load(&progress, id)
        .unwrap()
        .add(mark.clone())
        .unwrap();
    let mut app = dir.browser();
    let frame = Frame::new(480, 800, 384000).unwrap();
    app.shortcut(Shortcut::Notebook, &frame);
    settle(&mut app);
    let (book, _) = app.notebook.as_ref().unwrap().row(0).unwrap();
    assert_eq!(book.path.as_ref(), Some(&paths[0]));
    fs::remove_file(&paths[0]).unwrap();
    let replacement = include_bytes!("../../../../tests/fixtures/navigation.epub");
    fs::write(&paths[1], replacement).unwrap();
    app.command(Command::Select, &frame);
    let (path, _, actual) = app.active_book.as_ref().unwrap();
    assert_eq!((path, *actual), (&paths[2], id));
    let store = FileProgressStore::new(progress);
    assert_eq!(store.load(id).unwrap(), Some(mark.start));
    let other = Publication::open(&replacement[..]).unwrap().book_id();
    assert_eq!(store.load(other).unwrap(), None);
}

#[cfg(target_os = "macos")]
#[test]
fn accessible_notebook_mirrors_visible_rows_and_only_open_can_jump() {
    use crate::window::accessibility::Action;
    use sinopia_appkit::accessibility::Role;
    let dir = LibraryDir::new();
    let progress = dir.books().parent().unwrap().join("progress");
    fs::write(dir.books().join("Letter.txt"), TEXT).unwrap();
    let text = std::str::from_utf8(TEXT).unwrap();
    let id = BookId::for_text(text);
    let entries: Vec<_> = (0..6)
        .map(|index| {
            let start = text.char_indices().nth(index * 10).unwrap().0;
            let end = text.floor_char_boundary(start + 1800);
            Entry {
                mark: highlight(None, start, end),
                quote: text[start..end].into(),
                note: format!("Harbour {index}"),
                color: Color::Green,
                shared: false,
            }
        })
        .collect();
    Notebook::seed(&progress, id, &entries);
    let frame = Frame::new(1280, 960, 1280 * 960).unwrap();
    let mut app = dir.browser();
    app.layout_shelf(&frame, 200);
    app.shortcut(Shortcut::Notebook, &frame);
    settle(&mut app);
    let mut rgb = vec![0; 1280 * 960];
    app.paint_shelf(&mut rgb, 1280, 0xffffff, 0x151515);
    let page = app.notebook.as_ref().unwrap().accessible();
    assert!(page.items[page.selected].contains("Harbour 0"));
    assert!(page.items.iter().any(|it| it == "Note, Harbour 0"));
    assert!(!page.items.iter().any(|it| it.contains("Harbour 4")));
    assert!(page.actions.contains(&Some(Action::Export)));
    assert!(
        page.actions
            .contains(&Some(Action::Command(Command::Select)))
    );
    assert!(
        page.actions
            .contains(&Some(Action::Command(Command::Right)))
    );
    assert!(!page.items.iter().any(|it| it.contains(&entries[0].quote)));
    let row = page
        .items
        .iter()
        .position(|it| it.contains("Harbour 1"))
        .unwrap();
    let Some(Action::Tap(x, y)) = page.actions[row] else {
        panic!()
    };
    app.touch(Gesture::Tap(x, y), &frame);
    app.paint_shelf(&mut rgb, 1280, 0xffffff, 0x151515);
    let page = app.notebook.as_ref().unwrap().accessible();
    assert_eq!(page.anchor, Some((id, entries[1].mark.start)));
    assert_eq!(page.selected, row);
    assert_eq!(FileProgressStore::new(&progress).load(id).unwrap(), None);
    app.command(Command::Right, &frame);
    app.paint_shelf(&mut rgb, 1280, 0xffffff, 0x151515);
    let page = app.notebook.as_ref().unwrap().accessible();
    assert!(page.actions.contains(&Some(Action::Command(Command::Left))));
    assert!(!page.items.iter().any(|it| it.starts_with("Note,")));
    app.shortcut(Shortcut::Search, &frame);
    app.paste_text("brass", &frame);
    let page = app.notebook.as_ref().unwrap().accessible();
    assert_eq!(
        page.roles[page.selected],
        Role::Input {
            value: "brass".into(),
            selection: 5..5,
        }
    );
    assert!(!page.actions.contains(&Some(Action::Export)));
    assert!(
        !page
            .actions
            .contains(&Some(Action::Command(Command::Select)))
    );
    assert!(page.actions.contains(&Some(Action::Key(NamedKey::Clear))));
    assert!(page.heading.contains("Searching"));
    let page = Panel::new(None).accessible();
    assert!(page.heading.contains("Local storage unavailable"));
}

#[test]
fn exporting_an_immutable_snapshot_allows_navigation_and_escape() {
    let dir = LibraryDir::new();
    let progress = dir.books().parent().unwrap().join("progress");
    let id = BookId::for_text("long diary");
    let entries = (0..1024)
        .map(|i| Entry {
            mark: highlight(None, i, i + 4096),
            quote: "a".repeat(4096),
            note: format!("Personal entry {i}"),
            color: Color::Green,
            shared: false,
        })
        .collect::<Vec<_>>();
    Notebook::seed(&progress, id, &entries);
    let frame = Frame::new(640, 800, 512_000).unwrap();
    let mut app = dir.browser();
    app.layout_shelf(&frame, 100);
    app.shortcut(Shortcut::Notebook, &frame);
    settle(&mut app);
    let export = tempfile::tempdir().unwrap();
    let target = export.path().join("private.md");
    fs::write(&target, b"previous").unwrap();
    // The disk notebook changes after search. Export must use the displayed matches.
    Notebook::seed(&progress, id, &[]);
    assert_eq!(app.start_notebook_export(&target).unwrap(), None);
    assert!(app.start_notebook_export(&target).is_err());
    assert!(app.pending_work());
    let deadline = Instant::now() + Duration::from_secs(8);
    while app
        .notebook
        .as_ref()
        .unwrap()
        .job
        .as_ref()
        .unwrap()
        .completed()
        < 64
    {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(fs::read(&target).unwrap(), b"previous");
    app.paint_shelf(&mut vec![0; 512_000], 640, 0xffffff, 0);
    #[cfg(target_os = "macos")]
    {
        let page = app.accessible_page(&frame);
        assert!(page.heading.contains("Exporting"));
        assert!(page.items.iter().any(|s| s == "Stop export"));
        assert!(!page.items.iter().any(|s| s == "Export results"));
    }
    assert_eq!(
        crate::window::handle_key(&mut app, &Key::Named(NamedKey::Escape), &frame),
        Change::Redraw
    );
    assert!(app.notebook_open());
    assert!(!app.exporting_notebook());
    assert_eq!(app.notebook.as_ref().unwrap().status(), "Export cancelled");
    assert_eq!(fs::read(&target).unwrap(), b"previous");
    assert_eq!(fs::read_dir(export.path()).unwrap().count(), 1);

    // Exercise the worker loop itself with a deterministic stop point. Measure
    // encoder heap only, excluding the snapshot, stack, filesystem and UI.
    let panel = app.notebook.as_ref().unwrap();
    let rows = panel.data.rows();
    let mut partial = tempfile::tempfile().unwrap();
    let usage = allocation_counter::measure(|| {
        let result = rows.write(&mut partial, |n| {
            if n == 64 {
                return Err(io::ErrorKind::Interrupted.into());
            }
            Ok(())
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
    });
    assert!(usage.bytes_max < 256 << 10, "{usage:?}");
    assert!(partial.metadata().unwrap().len() < 512 << 10);

    // Cross multiple cache windows while the worker has its own read cursor.
    app.start_notebook_export(&target).unwrap();
    for _ in 0..128 {
        app.command(Command::Down, &frame);
    }
    let panel = app.notebook.as_ref().unwrap();
    assert_eq!(
        panel.row(panel.selected).unwrap().1.note,
        "Personal entry 128"
    );
    settle(&mut app);
    assert_eq!(
        app.notebook.as_ref().unwrap().status(),
        "Exported 1024 passages"
    );
    let text = fs::read_to_string(&target).unwrap();
    assert_eq!(text.matches("Personal entry ").count(), 1024);
    assert!(text.contains("Personal entry 1023"));
}

#[test]
fn changing_query_or_destination_never_publishes_a_stale_export() {
    let dir = LibraryDir::new();
    let progress = dir.books().parent().unwrap().join("progress");
    let id = BookId::for_text("entry");
    Notebook::seed(
        &progress,
        id,
        &[Entry {
            mark: highlight(None, 0, 5),
            quote: "entry".into(),
            note: "Saved note".into(),
            color: Color::Pink,
            shared: false,
        }],
    );
    let mut app = dir.browser();
    let frame = Frame::new(480, 800, 384_000).unwrap();
    app.shortcut(Shortcut::Notebook, &frame);
    settle(&mut app);
    let target = progress.join("result.md");
    assert!(
        app.start_notebook_export(&target.with_extension("epub"))
            .is_err()
    );
    #[cfg(target_os = "macos")]
    {
        app.start_notebook_export(&target).unwrap();
        let page = app.accessible_page(&frame);
        let stop = page
            .items
            .iter()
            .position(|name| name == "Stop export")
            .unwrap();
        assert_eq!(
            page.action(&mut app, &frame, "ax-open", &stop.to_string()),
            Change::Redraw
        );
        assert!(!app.exporting_notebook());
        assert!(!target.exists());
        // Replaying a stale Stop must not close the notebook.
        assert_eq!(
            page.action(&mut app, &frame, "ax-open", &stop.to_string()),
            Change::None
        );
        assert!(app.notebook_open());
    }
    for newer in ["New document", "Changed"] {
        app.start_notebook_export(&target).unwrap();
        fs::write(&target, newer).unwrap();
        settle(&mut app);
        assert_eq!(fs::read_to_string(&target).unwrap(), newer);
        assert!(
            app.notebook
                .as_ref()
                .unwrap()
                .status()
                .contains("File changed")
        );
    }
    app.start_notebook_export(&target).unwrap();
    app.shortcut(Shortcut::Search, &frame);
    app.paste_text("unknown", &frame);
    assert!(!app.exporting_notebook());
    settle(&mut app);
    assert_eq!(fs::read_to_string(&target).unwrap(), "Changed");
    assert_eq!(app.notebook.as_ref().unwrap().status(), "No matches");
}
