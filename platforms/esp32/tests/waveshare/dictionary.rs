use super::{
    super::card::rewrite_epub, Button::Tools, Card, Change, DOWN, EPUB, HoldMiddle, Middle,
    Simulator, UP, checksum, framebuffer, saves,
};
use sinopia_core::{
    controls::Command,
    dictionary::{DictionaryOverlay, StarDict},
};
use sinopia_fonts::SERIF;
use sinopia_storage::MemoryReader;
use std::{fs, path::Path};

// Pad the two sorted headwords so validation needs three 64-record steps.
fn install(root: &Path, slot: &str, entries: [(&str, &str); 2]) {
    fs::create_dir_all(root).unwrap();
    let mut index = Vec::new();
    let mut data = Vec::new();
    let mut add = |word: &str, body: &str| {
        index.extend(word.as_bytes());
        index.push(0);
        index.extend((data.len() as u32).to_be_bytes());
        index.extend((body.len() as u32).to_be_bytes());
        data.extend_from_slice(body.as_bytes());
    };
    for i in 0..128 {
        add(&format!("a{i:03}"), "Padding");
    }
    for (word, body) in entries {
        add(word, body);
    }
    let info = format!(
        "StarDict's dict ifo file\nversion=3.0.0\nbookname={slot}\nwordcount=130\nidxfilesize={}\nsametypesequence=m\n",
        index.len()
    );
    let base = root.join(slot);
    fs::write(base.with_extension("ifo"), info).unwrap();
    fs::write(base.with_extension("idx"), index).unwrap();
    fs::write(base.with_extension("dict"), data).unwrap();
}

fn visit(
    sim: &mut Simulator<'_>,
    state: &Path,
    publish_index: Option<u8>,
    lookup: impl FnOnce(&mut Simulator<'_>),
) {
    let pixels = sim.frame.pixels().as_ptr();
    let page = checksum(&sim.frame);
    let anchor = sim.session.screen().anchor();
    let settings = sim.session.screen().settings();
    let turns = sim.session.tools().totals().turns;
    let position = state.join(format!("{}.position", sim.session.reader().book_id()));
    let saved = fs::read(&position).unwrap();
    assert_eq!(sim.press(Tools), Change::Opened);
    // Hiding the page can legitimately checkpoint the visible interval.
    let before = saves(state);
    let hidden = sim.session.tools().totals();
    assert_eq!(hidden.turns, turns);
    assert_eq!(sim.press(DOWN), Change::Redraw);
    assert_eq!(sim.press(Middle), Change::Redraw);
    lookup(sim);
    assert_eq!(sim.press(HoldMiddle), Change::Closed);
    assert!(!sim.session.tools().active());
    assert!(!sim.session.tools().loading());
    assert_eq!(sim.poll(), Change::None);
    assert_eq!(sim.session.tools().totals(), hidden);
    let mut after = saves(state);
    if let Some(slot) = publish_index {
        let cache = after
            .remove(&state.join(format!("word-index-{slot}.bin")))
            .unwrap();
        assert!(cache.starts_with(b"SINOIDX1") && cache.len() < 128);
    }
    assert_eq!(after, before);
    assert_eq!(fs::read(position).unwrap(), saved);
    assert_eq!(sim.session.screen().anchor(), anchor);
    assert_eq!(sim.session.screen().settings(), settings);
    assert_eq!(sim.frame.pixels().as_ptr(), pixels);
    assert_eq!(checksum(&sim.frame), page);
}

fn validate(sim: &mut Simulator<'_>) {
    let checking = checksum(&sim.frame);
    for _ in 0..2 {
        assert!(sim.session.tools().loading());
        assert_eq!(sim.poll(), Change::None);
        assert_eq!(checksum(&sim.frame), checking);
    }
    assert_eq!(sim.poll(), Change::Redraw);
    assert!(!sim.session.tools().loading());
    assert_ne!(checksum(&sim.frame), checking);
}

// Render independently of discovery, filesystem lookup and normalization.
fn definition(sim: &mut Simulator<'_>, index: usize, word: &str, body: &str) {
    let mut reference = framebuffer().unwrap();
    let reader = sim.session.reader();
    let mut overlay = DictionaryOverlay::default();
    overlay.open(reader);
    for _ in 0..index {
        overlay.command(Command::Down, reader, &reference, SERIF, |_| unreachable!());
    }
    assert_eq!(overlay.selected_word(reader), Some(word));
    overlay.command(Command::Select, reader, &reference, SERIF, |_| {
        Ok(Some(body.into()))
    });
    assert!(overlay.draw(reader, &mut reference, SERIF).unwrap());
    assert_eq!(sim.press(Middle), Change::Redraw);
    assert!(
        sim.frame.pixels() == reference.pixels(),
        "wrong definition for {word}"
    );
}

#[test]
fn lone_dictionary_cancels_between_batches_and_restarts_from_the_beginning() {
    let card = Card::new();
    let state = card.0.join("Sinopia");
    fs::write(card.0.join("book.epub"), EPUB).unwrap();
    install(
        &state,
        "dictionary",
        [("harbour", "Port"), ("the", "Article")],
    );
    let mut sim = Simulator::boot(&card);
    assert_eq!(sim.press(DOWN), Change::Turned);
    assert_eq!(sim.press(UP), Change::Turned);
    visit(&mut sim, &state, None, |sim| {
        assert!(sim.session.tools().loading());
        assert_eq!(sim.poll(), Change::None);
        assert!(sim.session.tools().loading());
    });
    visit(&mut sim, &state, Some(1), |sim| {
        validate(sim);
        definition(sim, 0, "The", "Article");
    });
}

#[test]
fn dictionary_chooser_uses_the_second_sd_set_and_returns_to_the_selected_word() {
    let card = Card::new();
    let state = card.0.join("Sinopia");
    fs::write(card.0.join("book.epub"), EPUB).unwrap();
    install(
        &state,
        "dictionary",
        [("green", "First colour"), ("the", "First article")],
    );
    install(
        &state,
        "dictionary2",
        [("green", "Second colour"), ("the", "Second article")],
    );
    let mut sim = Simulator::boot(&card);
    assert_eq!(sim.press(DOWN), Change::Turned);
    let choose_second = |sim: &mut Simulator<'_>| {
        assert!(!sim.session.tools().loading());
        let chooser = checksum(&sim.frame);
        assert_eq!(sim.press(DOWN), Change::Redraw);
        assert_ne!(checksum(&sim.frame), chooser);
        assert_eq!(sim.press(Middle), Change::Redraw);
        assert!(sim.session.tools().loading());
    };
    visit(&mut sim, &state, None, |sim| {
        choose_second(sim);
        assert_eq!(sim.poll(), Change::None);
        assert!(sim.session.tools().loading());
    });
    visit(&mut sim, &state, Some(2), |sim| {
        choose_second(sim);
        validate(sim);
        let first = checksum(&sim.frame);
        definition(sim, 0, "The", "Second article");
        assert_eq!(sim.press(Middle), Change::Redraw);
        assert_eq!(checksum(&sim.frame), first);
        assert_eq!(sim.press(DOWN), Change::Redraw);
        let second = checksum(&sim.frame);
        assert_ne!(second, first);
        definition(sim, 1, "Green", "Second colour");
        assert_eq!(sim.press(Middle), Change::Redraw);
        assert_eq!(checksum(&sim.frame), second);
    });
}

#[test]
fn dictionary_matches_unicode_case_and_curly_apostrophe_in_an_sd_epub() {
    let card = Card::new();
    let state = card.0.join("Sinopia");
    let template = card.0.join("template.zip");
    fs::write(&template, EPUB).unwrap();
    rewrite_epub(
        &template,
        &card.0.join("book.epub"),
        "The Green Buoy",
        "ÉCOLE Reader’s",
    );
    let generator =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/dictionaries/sample.py");
    assert!(
        std::process::Command::new("python3")
            .arg(generator)
            .arg(&state)
            .status()
            .unwrap()
            .success()
    );
    // Compare the rendered variants with exact headwords in the first
    // generated set, independent of the wording of the sample definitions.
    let file = |ext| MemoryReader(fs::read(state.join(format!("dictionary.{ext}"))).unwrap());
    let words = StarDict::open(file("ifo"), file("idx"), file("dict")).unwrap();
    let school = words.lookup("école").unwrap().unwrap();
    let possessive = words.lookup("reader's").unwrap().unwrap();
    drop(words);
    let mut sim = Simulator::boot(&card);
    assert_eq!(sim.press(DOWN), Change::Turned);
    visit(&mut sim, &state, None, |sim| {
        assert_eq!(sim.press(Middle), Change::Redraw);
        assert!(sim.session.tools().loading());
        assert_eq!(sim.poll(), Change::Redraw);
        assert!(!sim.session.tools().loading());
        definition(sim, 0, "ÉCOLE", &school);
        assert_eq!(sim.press(Middle), Change::Redraw);
        assert_eq!(sim.press(DOWN), Change::Redraw);
        definition(sim, 1, "Reader’s", &possessive);
    });
}
