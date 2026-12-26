//! Mounted virtual cards only. Drive the same daily gestures and key events.
#[allow(dead_code)]
mod card {
    use crate as sinopia_esp32;
    use std::format;
    include!("../../../tests/support/card.rs");
}

use super::{Session, ShelfLabels};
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

    fn view(&mut self, row: u16) {
        self.touch(HEADER);
        assert!(self.session.shelf_actions_open());
        self.touch(Tap(240, 256 + 48 * row));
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
    f.key(Middle);
    assert!(f.session.browser.as_ref().unwrap().grid.is_some());
    f.view(2);
    assert_eq!(f.selected(), original);
    assert_eq!(f.session.shelf().unwrap().books().len(), 5);
    f.touch(Tap(400, 530)); // empty sixth slot
    f.touch(Tap(400, 764));
    assert_eq!(f.selected(), card.0.join("z.epub"));
    f.touch(Tap(80, 764));
    assert_eq!(f.selected(), card.0.join("y.epub"));
    f.touch(Hold(240, 172));
    assert_eq!(f.selected(), other);
    f.touch(HEADER); // long press menu owns the whole surface
    assert!(f.session.shelf_actions_open());
    f.key(HoldMiddle);
    f.view(3);
    assert_eq!(f.selected(), other);
    f.session.refresh_shelf(&mut f.frame, &DAILY).unwrap();
    assert_eq!(f.selected(), other);
    assert_eq!(f.session.shelf().unwrap().focus(), 4);
    assert!(f.session.browser.as_ref().unwrap().grid.is_some());
    f.view(0);
    assert!(f.session.browser.as_ref().unwrap().grid.is_none());
    assert_eq!(f.selected(), other);
    f.view(0);
    f.touch(Tap(240, 510)); // row 5 of descending page 1
    assert_eq!(f.session.path(), Some(other.as_path()));
    f.session
        .present_library(&mut f.frame, &mut Panel, &DAILY)
        .unwrap();
    assert!(f.session.browser.as_ref().unwrap().grid.is_some());
    assert_eq!(f.selected(), other);
    assert_eq!(f.session.shelf().unwrap().focus(), 4);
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
        f.view(0);
        let expected = crate::x4::daily::cover::thumbnail(f.selected()).unwrap();
        for y in 0..224 {
            for x in 0..144 {
                assert_eq!(f.frame.gray_at(8 + x, 80 + y), expected.gray_at(x, y));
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
    f.view(5);
    assert!(f.session.shelf_actions_open());
    f.key(HoldMiddle);
    assert_eq!(f.selected(), first);
    assert!(!f.session.shelf_actions_open());
    f.view(6);
    f.finish_scan();
    assert!(f.session.shelf().unwrap().books().is_empty());
    f.key(PREV);
    for _ in 0..5 {
        f.key(NEXT);
    }
    f.key(Middle);
    f.finish_scan();
    assert_eq!(f.session.shelf().unwrap().books().len(), 5);
    f.view(2);
    f.touch(Tap(400, 764));
    assert_eq!(f.selected(), renamed);
    f.key(Tools);
    f.key(NEXT);
    f.key(Middle); // finished too
    f.view(6);
    f.finish_scan();
    assert_eq!(f.selected(), renamed);
    f.key(Tools);
    f.key(NEXT);
    f.key(Middle); // removing Finished prunes every copy
    assert!(f.session.shelf().unwrap().books().is_empty());
    assert!(marks::load(&card.0.join("Sinopia"), id).unwrap().favourite);
    f.view(4);
    assert_eq!(f.session.shelf().unwrap().books().len(), 5);
    assert!(f.session.displayed().is_none());
}

#[test]
fn cache_paints_pixels_and_remembers_misses_on_focus_change() {
    let card = fixture("cache");
    fs::write(card.0.join("Books/one.epub"), EPUB).unwrap();
    fs::write(card.0.join("two.epub"), EPUB).unwrap();
    let mut f = Fixture::new(&card.0);
    f.view(0);
    assert_eq!(f.frame.gray_at(8, 80), 0); // fallback spine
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
        assert_eq!(f.frame.gray_at(8, 80), 255);
        assert_eq!(f.frame.gray_at(8 + 47, 80 + 139), 0);
        assert_eq!(f.frame.gray_at(168, 80), 0);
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
    f.view(2);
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
    f.view(2); // one choice per path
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
