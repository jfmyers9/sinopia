use super::{
    Button::{self, HoldMiddle, Middle, Tools},
    Card, Change, DOWN, EPUB, Simulator, UP, another_epub, checksum,
};
use sinopia_core::ProgressStore;
use sinopia_device::overview::OverviewScan;
use sinopia_storage::FileProgressStore;
use std::{collections::BTreeMap, fs, path::Path};

impl Simulator<'_> {
    // Every action is local to the library, including Select and Back.
    fn shelf_key(&mut self, key: Button) {
        let totals = self.session.tools().totals();
        let anchor = self.session.screen().anchor();
        let selected = self.session.shelf().unwrap().selected().unwrap().id;
        assert_eq!(self.press(key), Change::Redraw);
        assert_eq!(
            self.session.shelf().unwrap().selected().unwrap().id,
            selected
        );
        assert!(!self.session.tools().active());
        assert_eq!(self.session.tools().totals(), totals);
        assert_eq!(self.session.screen().anchor(), anchor);
    }

    fn shelf_action(&mut self, index: usize) -> u32 {
        self.shelf_key(Tools);
        for _ in 0..index {
            self.shelf_key(DOWN);
        }
        let menu = checksum(&self.frame);
        self.shelf_key(Middle);
        let panel = checksum(&self.frame);
        assert_ne!(panel, menu);
        panel
    }
}

const STATISTICS: usize = 2;
const ALL_BOOKS: usize = 6;

// Include rotated files, last-book hints, positions and statistics. Only
// the test host takes these snapshots, never the firmware.
fn saves(root: &Path) -> BTreeMap<std::path::PathBuf, Vec<u8>> {
    [root.to_owned(), root.join("statistics")]
        .into_iter()
        .flat_map(|dir| fs::read_dir(dir).unwrap())
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .map(|path| {
            let bytes = fs::read(&path).unwrap();
            (path, bytes)
        })
        .collect()
}

fn check_history(root: &Path, turns: u64) {
    let mut scan = OverviewScan::open(root).unwrap();
    assert!(scan.advance(16).unwrap());
    assert_eq!(scan.overview().books, 2);
    assert_eq!(scan.overview().totals.turns, turns);
    assert_eq!(scan.skipped(), 0);
}

#[test]
fn all_books_tracks_turns_outside_the_highlight_and_survives_rename() {
    let card = Card::new();
    let root = card.0.join("Sinopia");
    let progress = FileProgressStore::on_fat(&root);
    let first = card.0.join("first.epub");
    let second = card.0.join("second.epub");
    fs::write(&first, EPUB).unwrap();
    let mut sim = Simulator::boot(&card);
    another_epub(&first, &second);
    assert_eq!(sim.press(DOWN), Change::Turned);
    let a = sim.session.reader().book_id();
    let first_anchor = sim.session.screen().anchor();
    assert_eq!(sim.press(HoldMiddle), Change::Opened);
    sim.select_book(&second);
    let b = sim.session.reader().book_id();
    assert_ne!(a, b);

    // Keep the same book highlighted and change only the other book's
    // activity. The summary must change while the individual panel stays put.
    let mut turn_and_inspect = |turns| {
        assert_eq!(sim.press(DOWN), Change::Turned);
        let page = checksum(&sim.frame);
        assert_eq!(sim.press(HoldMiddle), Change::Opened);
        sim.focus_book(&first);
        let shelf = checksum(&sim.frame);
        let before = saves(&root);
        let book = sim.shelf_action(STATISTICS);
        sim.shelf_key(Middle);
        let all = sim.shelf_action(ALL_BOOKS);
        assert_ne!(all, book);
        sim.shelf_key(Middle);
        assert_eq!(checksum(&sim.frame), shelf);
        assert_eq!(saves(&root), before);
        check_history(&root, turns + 1);
        assert_eq!(sim.press(HoldMiddle), Change::Closed);
        assert_eq!(sim.session.tools().totals().turns, turns);
        assert_eq!(checksum(&sim.frame), page);
        (shelf, book, all)
    };
    let (shelf, book, all) = turn_and_inspect(1);
    let (same_shelf, same_book, updated_all) = turn_and_inspect(2);
    assert_eq!(same_shelf, shelf);
    assert_eq!(same_book, book);
    assert_ne!(updated_all, all);
    let second_anchor = sim.session.screen().anchor();
    drop(sim);

    let renamed = card.0.join("renamed.epub");
    fs::rename(second, &renamed).unwrap();
    let mut sim = Simulator::boot(&card);
    assert_eq!(sim.session.path(), Some(renamed.as_path()));
    assert_eq!(sim.session.reader().book_id(), b);
    assert_eq!(sim.session.screen().anchor(), second_anchor);
    assert_eq!(sim.session.tools().totals().turns, 2);
    assert_eq!(sim.press(HoldMiddle), Change::Opened);
    sim.focus_book(&first);
    let before = saves(&root);
    sim.shelf_action(ALL_BOOKS);
    sim.shelf_key(HoldMiddle);
    check_history(&root, 3);
    assert_eq!(saves(&root), before);
    assert_eq!(progress.load(a).unwrap(), Some(first_anchor));
    assert_eq!(progress.load(b).unwrap(), Some(second_anchor));
    sim.select_book(&first);
    assert_eq!(sim.session.screen().anchor(), first_anchor);
    assert_eq!(sim.session.tools().totals().turns, 1);
}

#[test]
fn all_books_waits_for_middle_and_cancels_or_recovers_on_the_same_shelf() {
    let card = Card::new();
    let root = card.0.join("Sinopia");
    let stats = root.join("statistics");
    fs::write(card.0.join("book.epub"), EPUB).unwrap();
    let mut sim = Simulator::boot(&card);
    let pixels = sim.frame.pixels().as_ptr();
    assert_eq!(sim.press(DOWN), Change::Turned);
    let page = checksum(&sim.frame);
    assert_eq!(sim.press(HoldMiddle), Change::Opened);
    let shelf = checksum(&sim.frame);
    let hidden = sim.session.tools().totals();
    let saved = saves(&root);
    let complete = sim.shelf_action(ALL_BOOKS);
    sim.shelf_key(Middle);
    assert_eq!(checksum(&sim.frame), shelf);

    // A file where the directory should be fails even on a privileged host.
    let offline = card.0.join("offline");
    fs::rename(&stats, &offline).unwrap();
    fs::write(&stats, b"blocked").unwrap();
    let error = sim.shelf_action(ALL_BOOKS);
    assert_ne!(error, complete);
    sim.shelf_key(Middle);
    assert_eq!(checksum(&sim.frame), shelf);
    assert_eq!(fs::read(&stats).unwrap(), b"blocked");
    fs::remove_file(&stats).unwrap();
    fs::rename(offline, &stats).unwrap();
    assert_eq!(saves(&root), saved);

    // Unrelated entries consume the 16-entry budget too. The next Select
    // must finish the scan, regardless of directory order.
    for i in 0..17 {
        fs::write(stats.join(format!("extra-{i}")), []).unwrap();
    }
    let before = saves(&root);
    for cancel in [HoldMiddle, Tools] {
        let partial = sim.shelf_action(ALL_BOOKS);
        assert_ne!(partial, complete);
        assert_ne!(partial, error);
        assert_eq!(sim.poll(), Change::None);
        for key in [UP, DOWN] {
            assert_eq!(sim.press(key), Change::None);
        }
        assert_eq!(checksum(&sim.frame), partial);
        sim.shelf_key(cancel);
        assert_eq!(checksum(&sim.frame), shelf);
    }
    sim.shelf_action(ALL_BOOKS);
    sim.shelf_key(Middle);
    assert_eq!(checksum(&sim.frame), complete);
    sim.shelf_key(Middle);
    assert_eq!(checksum(&sim.frame), shelf);
    assert_eq!(saves(&root), before);
    assert_eq!(sim.session.tools().totals(), hidden);
    assert_eq!(sim.press(HoldMiddle), Change::Closed);
    assert_eq!(sim.session.tools().totals(), hidden);
    assert_eq!(sim.frame.pixels().as_ptr(), pixels);
    assert_eq!(checksum(&sim.frame), page);
}
