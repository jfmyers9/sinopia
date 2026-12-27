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
    assert_eq!(app.notebook.as_ref().unwrap().matches.len(), 2);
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
    assert_eq!(app.notebook.as_ref().unwrap().matches.len(), 1);
    fs::write(&path, "replacement book").unwrap();
    app.search_key(&Key::Named(NamedKey::Enter), &frame);
    assert!(app.notebook_open());
    assert!(app.reader.is_none());
    assert_eq!(FileProgressStore::new(&progress).load(id).unwrap(), None);
}

#[test]
fn long_quote_search_is_batched_and_cancelled_by_edits() {
    let dir = LibraryDir::new();
    let text = "École\n\nharbour ".repeat(3500);
    let id = BookId::for_text(&text);
    let mut panel = Panel::default();
    let app = dir.browser();
    let mut catalog = app.catalog;
    let entry = Entry {
        mark: highlight(None, 0, text.len()),
        quote: text,
        note: "My note".into(),
        color: Color::Pink,
        shared: false,
    };
    panel.data.books.push(Volume {
        id,
        title: "Field Notes".into(),
        path: None,
        entries: vec![entry; 8],
    });
    panel.search.focus();
    panel.key(&Key::Character("ÉCOLE harbour".into()));
    assert!(panel.advance(&mut catalog));
    assert!(panel.searching());
    assert!(!panel.matches.is_empty());
    let mut out = tempfile::tempfile().unwrap();
    assert!(panel.write(&mut out).is_err());
    assert_eq!(out.metadata().unwrap().len(), 0);
    panel.key(&Key::Character(" missing".into()));
    while panel.advance(&mut catalog) {}
    assert!(panel.matches.is_empty());
}
