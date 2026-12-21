use super::{
    Button::{HoldMiddle, Middle, Tools},
    Card, Change, DOWN, EPUB, Simulator, UP, another_epub, checksum, saves,
};
use sinopia_core::{ProgressStore, ReadingPosition};
use sinopia_storage::{FileProgressStore, record};
use std::fs;

const SYNC_INFO: usize = 7;

#[test]
fn offline_position_transfer_restores_the_exact_passage_without_a_turn() {
    let card = Card::new();
    let books = card.0.join("Books");
    fs::create_dir(&books).unwrap();
    let epub = books.join("tide.epub");
    fs::write(&epub, EPUB).unwrap();
    let state = card.0.join("Sinopia");

    let mut sim = Simulator::boot(&card);
    let id = sim.session.reader().book_id();
    let position = state.join(format!("{id}.position"));
    let backup = position.with_extension("bak");
    let history = state.join(format!("statistics/{id}.txt"));
    assert_eq!(sim.press(Middle), Change::Opened);
    assert_eq!(sim.press(DOWN), Change::Redraw);
    assert_eq!(sim.press(Middle), Change::Reflow);
    let settings = sim.session.screen().settings();
    let first_page = checksum(&sim.frame);
    for _ in 0..3 {
        assert_eq!(sim.press(DOWN), Change::Turned);
    }
    let local = sim.session.screen().anchor();
    assert_eq!(local.chapter, Some(1));
    assert_eq!(sim.session.tools().totals().turns, 3);
    drop(sim);

    // Model only the host's local commit after review. The device is off
    // and no service, credentials or XPointer mapping are involved.
    let saved_history = fs::read(&history).unwrap();
    let target = ReadingPosition {
        chapter: Some(0),
        byte_offset: 54,
    };
    {
        let mut host = FileProgressStore::on_fat(&state);
        assert_eq!(host.load(id).unwrap(), Some(local));
        host.save(id, target).unwrap();
    }
    assert_eq!(
        fs::read_to_string(&position).unwrap(),
        record::encode(target)
    );
    assert_eq!(fs::read_to_string(&backup).unwrap(), record::encode(local));
    assert!(!position.with_extension("new").exists());

    let mut sim = Simulator::boot(&card);
    assert_eq!(sim.session.path(), Some(epub.as_path()));
    assert_eq!(sim.session.screen().settings(), settings);
    assert_eq!(sim.session.screen().anchor(), target);
    let reader = sim.session.reader();
    assert_ne!(reader.position(), target);
    let offset = target.byte_offset as usize - reader.page_range().start;
    assert!(reader.page_text()[offset..].starts_with("sea went missing"));
    assert_eq!(checksum(&sim.frame), first_page);
    assert_eq!(sim.session.tools().totals().turns, 3);
    assert_eq!(fs::read(&history).unwrap(), saved_history);
    assert_eq!(
        fs::read_to_string(&position).unwrap(),
        record::encode(target)
    );
    assert_eq!(fs::read_to_string(&backup).unwrap(), record::encode(local));

    assert_eq!(sim.press(DOWN), Change::Turned);
    assert_eq!(sim.session.tools().totals().turns, 4);
    let next = sim.session.screen().anchor();
    assert_ne!(next, target);
    assert_eq!(fs::read_to_string(&position).unwrap(), record::encode(next));
    assert_eq!(fs::read_to_string(&backup).unwrap(), record::encode(target));
}

#[test]
fn sync_info_reads_the_highlighted_fat_save_without_opening_or_repairing_it() {
    let card = Card::new();
    let state = card.0.join("Sinopia");
    let current = card.0.join("current.epub");
    let other = card.0.join("other.epub");
    fs::write(&current, EPUB).unwrap();
    another_epub(&current, &other);
    let mut sim = Simulator::boot(&card);
    assert_eq!(sim.press(HoldMiddle), Change::Opened);
    sim.select_book(&current);
    assert_eq!(sim.press(DOWN), Change::Turned);
    let anchor = sim.session.screen().anchor();
    let page = checksum(&sim.frame);
    assert_eq!(sim.press(HoldMiddle), Change::Opened);
    sim.focus_book(&other);
    let id = sim.session.shelf().unwrap().selected().unwrap().id.unwrap();
    assert_ne!(id, sim.session.reader().book_id());
    drop(sim);

    // Change the highlighted book's save only while the reader is off.
    // Keep the shelf identical when comparing different saved anchors.
    let inspect = |dismiss| {
        let mut sim = Simulator::boot(&card);
        assert_eq!(sim.session.path(), Some(current.as_path()));
        assert_eq!(sim.press(HoldMiddle), Change::Opened);
        sim.focus_book(&other);
        let before = saves(&state);
        let shelf = checksum(&sim.frame);
        let panel = sim.shelf_action(SYNC_INFO);
        assert_ne!(panel, shelf);
        for key in [UP, DOWN] {
            assert_eq!(sim.press(key), Change::None);
        }
        sim.shelf_key(dismiss);
        assert_eq!(checksum(&sim.frame), shelf);
        assert_eq!(saves(&state), before);
        assert_eq!(sim.press(HoldMiddle), Change::Closed);
        assert_eq!(sim.session.screen().anchor(), anchor);
        assert_eq!(sim.session.tools().totals().turns, 1);
        assert_eq!(checksum(&sim.frame), page);
        (shelf, panel)
    };

    let path = state.join(format!("{id}.position"));
    let (empty_shelf, missing) = inspect(Middle);
    fs::write(&path, b"broken").unwrap();
    let (shelf, damaged) = inspect(HoldMiddle);
    assert_eq!(shelf, empty_shelf);
    assert_ne!(damaged, missing);

    let save = |chapter, byte_offset| {
        FileProgressStore::on_fat(&state)
            .save(
                id,
                ReadingPosition {
                    chapter: Some(chapter),
                    byte_offset,
                },
            )
            .unwrap();
        inspect(Tools)
    };
    let (shelf, first) = save(0, 54);
    let (same_shelf, new_byte) = save(0, 55);
    assert_eq!(same_shelf, shelf);
    assert_ne!(new_byte, first);
    let (same_shelf, new_chapter) = save(1, 55);
    assert_eq!(same_shelf, shelf);
    assert_ne!(new_chapter, new_byte);

    // The SD reader would recover the previous published anchor here.
    // Sync info must also prefer .bak over the unpublished .new.
    fs::rename(&path, path.with_extension("new")).unwrap();
    assert_eq!(inspect(HoldMiddle), (shelf, new_byte));
    fs::write(&path, b"broken").unwrap();
    assert_eq!(inspect(Middle), (shelf, new_byte));
}
