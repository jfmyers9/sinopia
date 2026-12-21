use super::{Device, Display, Key::*, PixelFormat, io};
use crate::run;
use sinopia_core::{BookId, Frame};
use sinopia_device::{overview::OverviewScan, typography};
use std::{fs, path::Path};

mod shelf;
mod touch;

const EPUB: &[u8] = include_bytes!("../../../../../examples/the-tide-clock.epub");
const PROFILES: [(Device, usize, usize, u16); 2] =
    [(Device::Pw5, 1236, 1648, 42), (Device::Pw6, 1264, 1680, 44)];

fn card() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let books = root.path().join("Books");
    fs::create_dir(&books).unwrap();
    fs::create_dir(root.path().join("Sinopia")).unwrap();
    fs::write(books.join("The Tide Clock.epub"), EPUB).unwrap();
    root
}

struct Panel {
    size: (usize, usize),
    shown: usize,
    fail_at: Option<usize>,
    last: Vec<u8>,
}

impl Panel {
    fn new(width: usize, height: usize) -> Self {
        Self {
            size: (width, height),
            shown: 0,
            fail_at: None,
            last: Vec::new(),
        }
    }
}

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!((frame.width(), frame.height()), self.size);
        assert_eq!(frame.format(), PixelFormat::Gray8);
        assert_eq!(frame.pixels().len(), self.size.0 * self.size.1);
        if self.fail_at == Some(self.shown + 1) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.shown += 1;
        self.last.clear();
        self.last.extend_from_slice(frame.pixels());
        Ok(())
    }
}

fn turns(state: &Path) -> u64 {
    let mut scan = OverviewScan::open(state).unwrap();
    assert!(scan.advance(16).unwrap());
    scan.overview().totals.turns
}

#[cfg(feature = "networking")]
#[test]
fn connected_book_starts_in_reading_and_returns_to_the_shelf() -> io::Result<()> {
    use super::run_book;
    use sinopia_core::touch::{Direction, Gesture};
    use sinopia_storage::library::{EpubFiles, marks};

    for (device, width, height, _) in PROFILES {
        let root = card();
        let state = root.path().join("Sinopia");
        // Choose the last of six entries in native order, outside the first
        // shelf window. Only the requested file is a readable publication.
        let books = root.path().join("Books");
        for n in 0..5 {
            fs::write(books.join(format!("{n}.epub")), b"incomplete")?;
        }
        fs::write(books.join("The Tide Clock.epub"), b"incomplete")?;
        let book = EpubFiles::open(&books)?.last().unwrap()?.canonicalize()?;
        fs::write(&book, EPUB)?;
        let mut imported = Panel::new(width, height);
        run_book(
            device,
            root.path(),
            &book,
            &mut imported,
            [Touch(Gesture::Swipe(Direction::Left))].into_iter(),
        )?;
        assert_eq!(imported.shown, 2); // The book is the very first frame.
        let recent = fs::read_to_string(state.join("recent.ids"))?;
        let id = BookId::from_key(&recent).unwrap();
        let saved = state.join(format!("{id}.position"));
        assert_eq!(fs::read(&saved)?, b"2:1:0");
        assert_eq!(turns(&state), 1);

        // The host reviewed a position with the previous session stopped.
        fs::write(&saved, b"2:2:0")?;
        let mut reviewed = Panel::new(width, height);
        run_book(
            device,
            root.path(),
            &book,
            &mut reviewed,
            std::iter::empty(),
        )?;
        assert_eq!(reviewed.shown, 1);
        assert!(reviewed.last != imported.last);
        let mut normal = Panel::new(width, height);
        run(device, root.path(), &mut normal, [Select].into_iter())?;
        assert!(reviewed.last == normal.last);
        let mut keys = [Back, Menu, Select, Back, Right].into_iter();
        run_book(device, root.path(), &book, &mut reviewed, &mut keys)?;
        assert_eq!(keys.next(), Some(Right));
        assert!(marks::load(&state, id)?.favourite);
        assert_eq!(fs::read(saved)?, b"2:2:0");
        assert_eq!(turns(&state), 1);
    }
    Ok(())
}

#[cfg(feature = "networking")]
#[test]
fn rejected_connected_open_does_not_promote_or_save_the_book() {
    for (device, width, height, _) in PROFILES {
        let root = card();
        let state = root.path().join("Sinopia");
        let book = root.path().join("Books/The Tide Clock.epub");
        let recent = state.join("recent.ids");
        let previous = b"0000000000000001";
        fs::write(&recent, previous).unwrap();
        let mut panel = Panel::new(width, height);
        panel.fail_at = Some(1);
        let mut keys = [Right].into_iter();
        let error = super::run_book(device, root.path(), &book, &mut panel, &mut keys).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(keys.next(), Some(Right));
        assert_eq!(fs::read(recent).unwrap(), previous);
        assert_eq!(fs::read_dir(state).unwrap().count(), 1);
    }
}

#[test]
fn turn_customize_and_reopen_with_the_same_passage_and_pixels() {
    for (device, width, height, size) in PROFILES {
        let root = card();
        let state = root.path().join("Sinopia");
        let mut panel = Panel::new(width, height);
        // One turn, switch to Sans, increase the size and end input while reading.
        let keys = [Select, Right, Menu, Down, Right, Up, Right, Select];
        run(device, root.path(), &mut panel, keys.into_iter()).unwrap();
        let recent = fs::read_to_string(state.join("recent.ids")).unwrap();
        let id = BookId::from_key(&recent).unwrap();
        let position = state.join(format!("{id}.position"));
        // The Harbour Bell fits on page one. The Green Buoy starts at spine 1.
        assert_eq!(fs::read(&position).unwrap(), b"2:1:0");
        let applied = size + 1;
        assert_eq!(
            fs::read_to_string(state.join(format!("sizes/{id}.txt"))).unwrap(),
            applied.to_string()
        );
        assert_eq!(typography::load(&state, id, applied).font, 1);
        assert_eq!(turns(&state), 1);

        let mut reopened = Panel::new(width, height);
        // Visit Tools → Statistics → This session and dismiss back to the book.
        let keys = [Select, Up, Select, Down, Back];
        run(device, root.path(), &mut reopened, keys.into_iter()).unwrap();
        assert_eq!(reopened.shown, 6);
        assert!(
            reopened.last == panel.last,
            "{device:?} lost the applied layout"
        );
        assert_eq!(turns(&state), 1);
        // Left returns to the first chapter. Two Back commands exit without EOF.
        let mut keys = [Select, Left, Back, Back, Right].into_iter();
        run(device, root.path(), &mut reopened, &mut keys).unwrap();
        assert_eq!(keys.next(), Some(Right));
        assert_eq!(fs::read(&position).unwrap(), b"2:0:0");
        assert_eq!(turns(&state), 2);
    }
}

#[test]
fn missing_books_directory_fails_before_display_or_input() {
    let root = tempfile::tempdir().unwrap();
    let mut panel = Panel::new(1236, 1648);
    let mut keys = [Select].into_iter();
    let error = run(Device::Pw5, root.path(), &mut panel, &mut keys).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert_eq!(panel.shown, 0);
    assert_eq!(keys.next(), Some(Select));
}

#[test]
fn failed_first_turn_creates_no_progress() {
    for (device, width, height, _) in PROFILES {
        let root = card();
        let state = root.path().join("Sinopia");
        let mut panel = Panel::new(width, height);
        panel.fail_at = Some(3);
        let keys = [Select, Right];
        let error = run(device, root.path(), &mut panel, keys.into_iter()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        let id = fs::read_to_string(state.join("recent.ids")).unwrap();
        assert!(!state.join(format!("{id}.position")).try_exists().unwrap());
        assert_eq!(turns(&state), 0);
    }
}

#[test]
fn rejected_turn_stops_input_and_preserves_the_last_visible_page() {
    for (device, width, height, _) in PROFILES {
        let root = card();
        let state = root.path().join("Sinopia");
        let mut panel = Panel::new(width, height);
        panel.fail_at = Some(4); // Shelf, open, turn, then reject the previous page.
        let mut keys = [Select, Right, Left, Back].into_iter();
        let error = run(device, root.path(), &mut panel, &mut keys).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(keys.next(), Some(Back));
        assert_eq!(panel.shown, 3);
        let id = fs::read_to_string(state.join("recent.ids")).unwrap();
        assert_eq!(
            fs::read(state.join(format!("{id}.position"))).unwrap(),
            b"2:1:0"
        );
        assert_eq!(turns(&state), 1);
        let mut reopened = Panel::new(width, height);
        run(device, root.path(), &mut reopened, [Select].into_iter()).unwrap();
        assert!(
            reopened.last == panel.last,
            "{device:?} restored an unseen frame"
        );
        assert_eq!(turns(&state), 1);
    }
}
