use super::{Card, Change, DOWN, EPUB, Middle, Simulator, checksum};
use sinopia_core::{ProgressStore, ReadingPosition};
use sinopia_storage::{FileProgressStore, record};
use std::fs;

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
