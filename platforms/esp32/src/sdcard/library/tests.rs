//! Mounted virtual cards only. Drive the same daily gestures and key events.
#[allow(dead_code)]
mod card {
    use crate as sinopia_esp32;
    use std::format;
    include!("../../../tests/support/card.rs");
}

use super::{Layout, Session, ShelfLabels};
use crate::{
    sdcard::three_button_labels,
    waveshare::Button::{self, HoldMiddle, Middle, Page, Tools},
    x4::SHELF_LABELS,
};
use card::{Card, EPUB};
use sinopia_core::{
    Display, Frame, Input, PixelFormat,
    touch::Gesture::{self, Hold, Tap},
};
use sinopia_reader::Limits;
use sinopia_storage::library::marks::{self, Marks};
use std::{format, fs, io, path::Path};

const DAILY: ShelfLabels = ShelfLabels {
    daily: true,
    ..SHELF_LABELS
};
const LAYOUT: Gesture = Tap(430, 32);
const SORT: Gesture = Tap(350, 100);
const FILTER: Gesture = Tap(120, 100);
const HEADER: Gesture = Tap(240, 30);
const PREV: Button = Page(Input::Previous);
const NEXT: Button = Page(Input::Next);

struct Panel;

impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, _: &Frame) -> io::Result<()> {
        Ok(())
    }
}

struct Fixture<'a> {
    session: Session<'a>,
    frame: Frame,
}

impl<'a> Fixture<'a> {
    fn new(root: &'a Path) -> Self {
        let mut frame = Limits::embedded().frame(480, 800).unwrap();
        let mut session = Session::mounted(root, &frame, three_button_labels).unwrap();
        session
            .present_library(&mut frame, &mut Panel, &DAILY)
            .unwrap();
        Self { session, frame }
    }

    fn key(&mut self, key: Button) {
        self.session
            .press_with_shelf_labels(&mut self.frame, &mut Panel, key, &DAILY)
            .unwrap();
    }

    fn touch(&mut self, g: Gesture) {
        self.session
            .touch(&mut self.frame, &mut Panel, g, &DAILY)
            .unwrap();
    }

    fn finish_scan(&mut self) {
        assert!(self.session.collection_loading());
        self.session
            .poll_collection(&mut self.frame, &mut Panel, &DAILY)
            .unwrap();
        assert!(!self.session.collection_loading());
    }

    fn view(&mut self, menu: Gesture, row: u16) {
        self.touch(menu);
        assert!(self.session.shelf_actions_open());
        self.touch(Tap(240, 352 + 48 * row));
    }

    fn preference(&self) -> super::Preference {
        self.session.browser.as_ref().unwrap().preference()
    }

    fn selected(&self) -> &Path {
        &self.session.shelf().unwrap().selected().unwrap().locations[0]
    }
}

fn fixture(name: &str) -> Card {
    // A separate namespace from the shared helper's per-module counter.
    let root = std::env::temp_dir().join(format!("sinopia-grid-{}-{name}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let card = Card(root);
    fs::create_dir(card.0.join("Books")).unwrap();
    card
}

#[test]
fn grid_preserves_exact_copy_across_sort_pager_and_modal_actions() {
    let card = fixture("copies");
    let original = card.0.join("Books/Alpha.epub");
    fs::write(&original, EPUB).unwrap();
    let other = card.0.join("alpha.epub");
    fs::write(&other, EPUB).unwrap();
    for name in ["z", "w", "x", "y"] {
        fs::write(card.0.join(format!("{name}.epub")), EPUB).unwrap();
    }
    let mut f = Fixture::new(&card.0);
    assert_eq!(f.selected(), original);
    f.key(PREV);
    assert!(f.session.shelf_actions_open());
    f.key(NEXT);
    f.key(Middle);
    assert_eq!(f.preference().layout, Layout::Grid);
    f.view(SORT, 1);
    assert_eq!(f.selected(), original);
    assert_eq!(f.session.shelf().unwrap().books().len(), 4);
    f.touch(Tap(400, 764));
    assert_eq!(f.selected(), card.0.join("y.epub"));
    f.touch(Tap(400, 530)); // empty fourth slot
    f.touch(Tap(80, 764));
    assert_eq!(f.selected(), card.0.join("x.epub"));
    f.touch(Hold(350, 180));
    assert_eq!(f.selected(), other);
    f.touch(HEADER); // long press menu owns the whole surface
    assert!(f.session.shelf_actions_open());
    f.key(HoldMiddle);
    f.view(SORT, 2);
    assert_eq!(f.selected(), other);
    f.session.refresh_shelf(&mut f.frame, &DAILY).unwrap();
    assert_eq!(f.selected(), other);
    assert_eq!(f.session.shelf().unwrap().focus(), 0);
    assert!(f.session.browser.as_ref().unwrap().grid.is_some());
    f.view(LAYOUT, 2);
    assert_eq!(f.preference().layout, Layout::Compact);
    assert!(f.session.browser.as_ref().unwrap().grid.is_none());
    assert_eq!(f.selected(), other);
    f.view(LAYOUT, 1);
    f.touch(Tap(120, 180)); // first slot of descending page 2
    assert_eq!(f.session.path(), Some(other.as_path()));
    f.session
        .present_library(&mut f.frame, &mut Panel, &DAILY)
        .unwrap();
    assert!(f.session.browser.as_ref().unwrap().grid.is_some());
    assert_eq!(f.selected(), other);
    assert_eq!(f.session.shelf().unwrap().focus(), 0);
}

#[test]
fn real_library_thumbnails_match_the_home_decoder() {
    for (name, bytes) in [
        (
            "png",
            include_bytes!("../../x4/daily/cover/transparent.epub").as_slice(),
        ),
        (
            "jpeg",
            include_bytes!("../../x4/daily/cover/progressive.epub").as_slice(),
        ),
    ] {
        let card = fixture(name);
        fs::write(card.0.join("one.epub"), bytes).unwrap();
        let mut f = Fixture::new(&card.0);
        let expected = crate::x4::daily::cover::thumbnail(f.selected()).unwrap();
        assert_eq!(f.session.library_layout(), "Cover list");
        for y in 0..88 {
            for x in 0..56 {
                assert_eq!(
                    f.frame.gray_at(26 + x, 142 + y),
                    expected.gray_at(x * 144 / 56, y * 224 / 88)
                );
            }
        }
        f.view(LAYOUT, 1);
        for y in 0..224 {
            for x in 0..144 {
                assert_eq!(f.frame.gray_at(54 + x, 137 + y), expected.gray_at(x, y));
            }
        }
    }
}

#[test]
fn collection_batches_cancel_then_find_renamed_marks_and_prune_copies() {
    let card = fixture("collections");
    let source = card.0.join("Books/original.epub");
    fs::write(&source, EPUB).unwrap();
    let mut f = Fixture::new(&card.0);
    let id = f.session.shelf().unwrap().selected().unwrap().id.unwrap();
    marks::save(
        &card.0.join("Sinopia"),
        id,
        Marks {
            favourite: true,
            finished: false,
        },
    )
    .unwrap();
    let renamed = card.0.join("moved.epub");
    fs::rename(&source, &renamed).unwrap();
    for n in 0..5 {
        fs::write(card.0.join(format!("Books/book{n}.epub")), EPUB).unwrap();
    }
    card::another_epub(&renamed, &card.0.join("different.epub"));
    f.session.refresh_shelf(&mut f.frame, &DAILY).unwrap();
    let first = f.selected().to_path_buf();
    f.view(FILTER, 1);
    assert!(f.session.shelf_actions_open());
    f.key(HoldMiddle);
    assert_eq!(f.selected(), first);
    assert!(!f.session.shelf_actions_open());
    f.view(FILTER, 2);
    f.finish_scan();
    assert!(f.session.shelf().unwrap().books().is_empty());
    f.key(PREV);
    for _ in 0..7 {
        f.key(NEXT);
    }
    f.key(Middle);
    f.finish_scan();
    assert_eq!(f.session.shelf().unwrap().books().len(), 5);
    f.view(SORT, 1);
    f.touch(Tap(400, 764));
    assert_eq!(f.selected(), renamed);
    f.key(Tools);
    f.key(NEXT);
    f.key(Middle); // finished too
    f.view(FILTER, 2);
    f.finish_scan();
    assert_eq!(f.selected(), renamed);
    f.key(Tools);
    f.key(NEXT);
    f.key(Middle); // removing Finished prunes every copy
    assert!(f.session.shelf().unwrap().books().is_empty());
    assert!(marks::load(&card.0.join("Sinopia"), id).unwrap().favourite);
    f.view(FILTER, 0);
    assert_eq!(f.session.shelf().unwrap().books().len(), 5);
    assert!(f.session.displayed().is_none());
}

#[test]
fn cache_paints_pixels_and_remembers_misses_on_focus_change() {
    let card = fixture("cache");
    fs::write(card.0.join("Books/one.epub"), EPUB).unwrap();
    fs::write(card.0.join("two.epub"), EPUB).unwrap();
    let mut f = Fixture::new(&card.0);
    f.view(LAYOUT, 1);
    assert_eq!(f.frame.gray_at(54, 137), 0); // fallback spine
    let browser = f.session.browser.as_mut().unwrap();
    let mut calls = 0;
    browser
        .grid
        .as_mut()
        .unwrap()
        .load(browser.shelf.as_ref().unwrap(), |_| {
            calls += 1;
            if calls == 2 {
                return None;
            }
            let mut art = Frame::with_format(144, 224, PixelFormat::Mono1, 4032).unwrap();
            art.set_gray(47, 139, 0);
            Some(art)
        });
    assert_eq!(calls, 2);
    for key in [NEXT, PREV] {
        f.key(key);
        assert_eq!(f.frame.gray_at(54, 137), 255);
        assert_eq!(f.frame.gray_at(54 + 47, 137 + 139), 0);
        assert_eq!(f.frame.gray_at(282, 137), 0);
    }
}

#[test]
fn index_limit_keeps_card_order_and_reader_available() {
    let card = fixture("limit");
    let original = card.0.join("Books/valid.epub");
    fs::write(&original, EPUB).unwrap();
    for n in 0..128 {
        fs::write(card.0.join(format!("{n}.epub")), b"broken").unwrap();
    }
    let mut f = Fixture::new(&card.0);
    f.view(SORT, 1);
    assert!(!f.session.shelf_actions_open());
    assert!(f.session.browser.as_ref().unwrap().message.is_some());
    assert_eq!(f.selected(), original);
    f.key(Middle);
    assert_eq!(f.session.path(), Some(original.as_path()));
}

#[cfg(not(target_os = "espidf"))]
#[test]
fn five_jackets_fit_one_cache_even_across_reloads() {
    let card = fixture("heap");
    for i in 0..5 {
        fs::write(card.0.join(format!("{i}.epub")), EPUB).unwrap();
    }
    let mut f = Fixture::new(&card.0);
    f.view(SORT, 1); // one choice per path
    let shelf = f.session.shelf().unwrap();
    let mut calls = 0;
    let used = allocation_counter::measure(|| {
        let mut grid = super::grid::Grid::default();
        for _ in 0..4 {
            grid.load(shelf, |_| {
                calls += 1;
                Some(Frame::with_format(144, 224, PixelFormat::Mono1, 4032).unwrap())
            });
        }
    });
    assert_eq!(calls, 20);
    assert_eq!(used.bytes_current, 0);
    assert!(used.bytes_max <= 21 * 1024, "{used:?}");
}

#[test]
fn all_layouts_preserve_every_copy_and_count_their_own_full_windows() {
    let card = fixture("file-rows");
    let dir = card.0.join("Books");
    for i in 0..13 {
        fs::write(dir.join(format!("edition-{i:02}.epub")), EPUB).unwrap();
    }
    fs::write(dir.join(".hidden.epub"), EPUB).unwrap();
    fs::write(dir.join("note.txt"), EPUB).unwrap();
    let mut f = Fixture::new(&card.0);
    for (menu, row, size) in [
        (LAYOUT, 0, 5usize),
        (LAYOUT, 1, 4),
        (SORT, 1, 4),
        (LAYOUT, 2, 8),
        (SORT, 2, 8),
        (LAYOUT, 0, 5),
    ] {
        f.view(menu, row);
        let total = 13_usize.div_ceil(size);
        // Changing sort retains the file, which may have moved to page 3.
        while f.session.shelf().unwrap().page_number() > 1 {
            f.touch(Tap(72, 764));
        }
        let mut seen = std::collections::BTreeSet::new();
        for page in 0..total {
            let n = (13 - page * size).min(size);
            let shelf = f.session.shelf().unwrap();
            assert_eq!(
                (shelf.page_number(), shelf.page_count()),
                (page + 1, Some(total))
            );
            assert_eq!(shelf.books().len(), n);
            for (i, book) in shelf.books().iter().enumerate() {
                assert_eq!(book.locations.len(), 1);
                assert_eq!(
                    shelf.copy_label(i),
                    (n > 1).then(|| book.locations[0].file_stem().unwrap().to_str().unwrap())
                );
                assert!(seen.insert(book.locations[0].clone()));
            }
            f.touch(Tap(402, 764));
        }
        assert_eq!(seen.len(), 13);
        assert_eq!(f.session.shelf().unwrap().page_number(), total);
        assert!(f.session.displayed().is_none());
    }
    assert_eq!(f.session.tools().totals().turns, 0);
}

#[test]
fn view_survives_restart_and_uses_the_last_committed_backup() {
    use super::views::Order;
    let card = fixture("view");
    for file in ["A.epub", "B.epub"] {
        fs::write(card.0.join(file), EPUB).unwrap();
    }
    let record = card.0.join("Sinopia/x4view.txt");
    let backup = record.with_extension("bak");
    let mut f = Fixture::new(&card.0);
    f.key(NEXT);
    f.view(SORT, 0); // already in card order
    assert!(!record.exists());
    f.view(LAYOUT, 1);
    assert!(f.preference().layout == Layout::Grid);
    f.view(SORT, 2);
    let selected = f.selected().to_path_buf();
    f.key(Middle);
    assert_eq!(f.session.path(), Some(selected.as_path()));
    f.session.checkpoint().unwrap();
    drop(f);

    let mut f = Fixture::new(&card.0);
    assert!(f.preference().layout == Layout::Grid && f.preference().order == Order::Descending);
    assert_eq!(f.selected(), selected);
    assert_eq!(
        f.session.shelf().unwrap().books()[0].locations[0],
        card.0.join("B.epub")
    );
    let previous = fs::read(&backup).unwrap();
    f.view(FILTER, 1); // collection deliberately does not survive a restart
    assert_eq!(f.session.shelf().unwrap().page_count(), Some(0));
    f.view(FILTER, 0);
    f.view(SORT, 2);
    assert_eq!(fs::read(&backup).unwrap(), previous);
    drop(f);

    fs::write(&record, b"incomplete").unwrap();
    fs::write(record.with_extension("new"), b"v1 list az\n").unwrap();
    let f = Fixture::new(&card.0);
    assert!(f.preference().layout == Layout::Grid && f.preference().order == Order::Native);
    drop(f);
    fs::write(&backup, b"bad").unwrap();
    let f = Fixture::new(&card.0);
    assert!(f.preference().layout == Layout::List && f.preference().order == Order::Native);
    assert_eq!(fs::read(&record).unwrap(), b"incomplete");
}

#[test]
fn rejected_view_change_never_publishes_a_preference() {
    struct Reject;
    impl Display for Reject {
        type Error = io::Error;
        fn present(&mut self, _: &Frame) -> io::Result<()> {
            Err(io::Error::other("panel"))
        }
    }
    let card = fixture("reject");
    fs::write(card.0.join("one.epub"), EPUB).unwrap();
    let mut f = Fixture::new(&card.0);
    f.view(SORT, 1);
    let record = card.0.join("Sinopia/x4view.txt");
    let before = fs::read(&record).unwrap();
    f.touch(LAYOUT);
    f.key(NEXT);
    assert!(
        f.session
            .press_with_shelf_labels(&mut f.frame, &mut Reject, Middle, &DAILY)
            .is_err()
    );
    drop(f);
    assert_eq!(fs::read(&record).unwrap(), before);
    assert!(!record.with_extension("bak").exists());
    assert!(Fixture::new(&card.0).preference().layout == Layout::List);
}

#[cfg(unix)]
#[test]
fn linked_view_file_is_never_followed_or_replaced() {
    use std::os::unix::fs::symlink;
    let card = fixture("alias");
    fs::write(card.0.join("one.epub"), EPUB).unwrap();
    let other = card.0.join("unrelated");
    fs::write(&other, b"v1 grid za\n").unwrap();
    fs::create_dir_all(card.0.join("Sinopia")).unwrap();
    let record = card.0.join("Sinopia/x4view.txt");
    symlink(&other, &record).unwrap();
    let mut f = Fixture::new(&card.0);
    assert!(f.preference().layout == Layout::List);
    f.view(LAYOUT, 1);
    assert!(f.preference().layout == Layout::Grid);
    assert!(f.session.browser.as_ref().unwrap().message.is_some());
    assert!(record.is_symlink());
    assert_eq!(fs::read(&other).unwrap(), b"v1 grid za\n");
    f.key(Middle);
    assert_eq!(f.session.path(), Some(card.0.join("one.epub").as_path()));
}

#[test]
fn oversized_shelf_falls_back_without_erasing_the_saved_order() {
    use super::views::Order;
    let card = fixture("oversized");
    fs::write(card.0.join("Books/read.epub"), EPUB).unwrap();
    let record = card.0.join("Sinopia/x4view.txt");
    let mut f = Fixture::new(&card.0);
    f.view(SORT, 1);
    drop(f);
    let saved = fs::read(&record).unwrap();
    for i in 0..128 {
        fs::write(card.0.join(format!("book-{i}.epub")), b"broken").unwrap();
    }
    let mut f = Fixture::new(&card.0);
    assert!(f.preference().order == Order::Native);
    assert_eq!(f.session.shelf().unwrap().page_count(), Some(26));
    f.key(NEXT);
    f.key(PREV);
    f.touch(HEADER);
    f.key(HoldMiddle);
    assert_eq!(fs::read(&record).unwrap(), saved);
    assert!(!record.with_extension("bak").exists());
    drop(f);
    fs::remove_file(card.0.join("book-127.epub")).unwrap();
    let f = Fixture::new(&card.0);
    assert!(f.preference().order == Order::Ascending);
    assert_eq!(f.session.shelf().unwrap().page_count(), Some(26));
}

#[test]
fn settings_rewindow_the_retained_shelf_and_preserve_order_during_reading() {
    let card = fixture("settings");
    let source = card.0.join("Books/00.epub");
    fs::write(&source, EPUB).unwrap();
    for (i, title) in [
        "Night Atlas",
        "High Pass",
        "A Volume with a Rather Long Name on the Cover",
        "Wild Leaves",
        "The Last Garden",
        "Northanger Abbey",
        "Fern House",
        "An Island Apart",
    ]
    .into_iter()
    .enumerate()
    {
        card::rewrite_epub(
            &source,
            &card.0.join(format!("Books/0{}.epub", i + 1)),
            "The Tide Clock",
            title,
        );
    }
    let mut f = Fixture::new(&card.0);
    assert_eq!(f.session.library_layout(), "Cover list");
    f.view(SORT, 1);
    f.touch(Tap(400, 764));
    f.touch(Tap(436, 296)); // ... on the second item of page two
    assert!(f.session.shelf_actions_open());
    let chosen = f.selected().to_path_buf();
    f.session
        .set_library_layout("Compact list", &mut f.frame)
        .unwrap();
    assert!(!f.session.shelf_actions_open());
    assert_eq!(f.selected(), chosen);
    let shelf = f.session.shelf().unwrap();
    assert_eq!(
        (shelf.page_number(), shelf.focus(), shelf.books().len()),
        (1, 6, 8)
    );
    f.touch(Tap(436, 655)); // visible action for the last compact row
    assert!(f.session.shelf_actions_open());
    assert_eq!(f.session.shelf().unwrap().focus(), 7);
    f.key(Middle);
    assert!(!f.session.shelf_actions_open());
    let id = f.session.shelf().unwrap().selected().unwrap().id.unwrap();
    assert!(marks::load(&card.0.join("Sinopia"), id).unwrap().favourite);
    f.touch(Tap(120, 655));
    assert_eq!(f.session.reader().book_id(), id);
    let before = f.frame.pixels().to_vec();
    let anchor = f.session.displayed();
    f.session
        .set_library_layout("Cover grid", &mut f.frame)
        .unwrap();
    assert_eq!(f.frame.pixels(), before);
    assert_eq!(f.session.displayed(), anchor);
    f.session
        .present_library(&mut f.frame, &mut Panel, &DAILY)
        .unwrap();
    assert_eq!(f.session.shelf().unwrap().focus(), 3);
    assert_eq!(f.session.library_layout(), "Cover grid");
    assert_eq!(
        fs::read(card.0.join("Sinopia/x4view.txt")).unwrap(),
        b"v1 grid az\n"
    );
    assert_eq!(Fixture::new(&card.0).session.library_layout(), "Cover grid");
}

#[cfg(unix)]
#[test]
fn failed_settings_write_keeps_the_original_visible_layout_and_focus() {
    let card = fixture("settings-rollback");
    fs::write(card.0.join("one.epub"), EPUB).unwrap();
    let mut f = Fixture::new(&card.0);
    let before = f.frame.pixels().to_vec();
    let selected = f.selected().to_path_buf();
    let record = card.0.join("Sinopia/x4view.txt");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&selected, &record).unwrap();
    for label in ["Unknown", "Cover grid"] {
        assert!(f.session.set_library_layout(label, &mut f.frame).is_err());
        assert_eq!(f.session.library_layout(), "Cover list");
        assert_eq!(f.preference().layout, Layout::List);
        assert_eq!(f.selected(), selected);
        assert_eq!(f.frame.pixels(), before);
    }
    assert_eq!(fs::read(selected).unwrap(), EPUB);
}

#[test]
fn details_keep_file_selection_until_a_successful_saved_passages_request() {
    let card = fixture("details");
    let path = card.0.join("Books/one.epub");
    fs::write(&path, EPUB).unwrap();
    let mut f = Fixture::new(&card.0);
    f.touch(Hold(84, 179));
    assert!(f.session.shelf_actions_open());
    for y in [588, 664, 736] {
        let before = f.frame.pixels().to_vec();
        f.touch(Tap(205, y));
        assert_ne!(before, f.frame.pixels());
        f.touch(Tap(64, 40));
        assert!(f.session.shelf_actions_open());
        assert!(!f.session.take_saved_request());
        assert_eq!(f.selected(), path);
        assert_eq!(f.session.displayed(), None);
    }
    assert!(!card.0.join("Sinopia").exists());
    f.touch(Tap(225, 512));
    assert_eq!(f.session.path(), Some(path.as_path()));
    assert!(f.session.take_saved_request());
    assert!(!f.session.take_saved_request());
}

#[test]
fn unavailable_file_cannot_forward_a_saved_passages_request() {
    let card = fixture("stale-details");
    let path = card.0.join("Books/one.epub");
    fs::write(&path, EPUB).unwrap();
    let mut f = Fixture::new(&card.0);
    f.key(Tools);
    fs::rename(&path, card.0.join("moved")).unwrap();
    f.touch(Tap(225, 512));
    assert!(f.session.library_open());
    assert!(!f.session.take_saved_request());
    assert_eq!(f.session.displayed(), None);
}

#[test]
fn continue_reading_uses_saved_progress_and_excludes_finished_copies() {
    use sinopia_core::{ProgressStore, ReadingPosition};
    let card = fixture("continue");
    let source = card.0.join("Books/one.epub");
    fs::write(&source, EPUB).unwrap();
    fs::write(card.0.join("Books/two.epub"), EPUB).unwrap();
    let mut f = Fixture::new(&card.0);
    let id = f.session.shelf().unwrap().selected().unwrap().id.unwrap();
    let anchor = ReadingPosition {
        chapter: Some(1),
        byte_offset: 0,
    };
    let mut store = sinopia_storage::FileProgressStore::on_fat(card.0.join("Sinopia"));
    store.save(id, anchor).unwrap();
    f.view(FILTER, 3);
    assert_eq!(f.session.shelf().unwrap().books().len(), 2);
    f.key(Tools);
    f.key(NEXT);
    f.key(Middle);
    assert!(f.session.shelf().unwrap().books().is_empty());
    assert_eq!(store.load(id).unwrap(), Some(anchor));
    f.view(FILTER, 2);
    assert_eq!(f.session.shelf().unwrap().books().len(), 2);
}
