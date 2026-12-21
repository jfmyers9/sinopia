use super::{
    Device, Display,
    Key::{self, *},
    run,
};
use sinopia_core::{Frame, PixelFormat};
use sinopia_device::overview::OverviewScan;
use sinopia_esp32::checksum;
use std::{fs, io, path::Path};
use tempfile::TempDir;

#[cfg(feature = "networking")]
mod shelf;
mod touch;

const EPUB: &[u8] = include_bytes!("../../../../../examples/the-tide-clock.epub");
const POSITION: &str = "9ad7e5a436520384.position";

fn card() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("Books")).unwrap();
    fs::write(root.path().join("Books/tide.epub"), EPUB).unwrap();
    root
}

struct Panel {
    size: (usize, usize),
    buffer: Option<*const u8>,
    frames: Vec<u32>,
    fail_at: Option<usize>,
}

impl Panel {
    fn new(device: Device) -> Self {
        Self {
            size: if device == Device::X4Pro {
                (480, 800)
            } else {
                (800, 480)
            },
            buffer: None,
            frames: Vec::new(),
            fail_at: None,
        }
    }
}

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!((frame.width(), frame.height()), self.size);
        assert_eq!(frame.format(), PixelFormat::Mono1);
        assert_eq!(frame.pixels().len(), 48_000);
        let ptr = frame.pixels().as_ptr();
        assert_eq!(*self.buffer.get_or_insert(ptr), ptr);
        if self.fail_at == Some(self.frames.len()) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.frames.push(checksum(frame));
        Ok(())
    }
}

fn turns(state: &Path) -> u64 {
    let mut scan = OverviewScan::open(state).unwrap();
    assert!(scan.advance(16).unwrap());
    scan.overview().totals.turns
}

#[test]
fn x4_sleep_blocks_turns_and_repaints_the_retained_menu_before_accepting_input() {
    let root = card();
    let state = root.path().join("Sinopia");
    let mut panel = Panel::new(Device::X4Pro);
    let keys = [
        Right,
        Select,
        Sleep,
        Sleep,
        Right,
        Back,
        Wake,
        Wake,
        Back,
        Sleep,
        Touch(sinopia_core::touch::Gesture::Tap(470, 400)),
        Left,
        Wake,
    ];
    run(Device::X4Pro, root.path(), &mut panel, keys.into_iter()).unwrap();
    assert_eq!(panel.frames.len(), 6);
    assert_ne!(panel.frames[1], panel.frames[2]);
    assert_eq!(panel.frames[2], panel.frames[3]);
    assert_eq!(panel.frames[1], panel.frames[4]);
    assert_eq!(panel.frames[1], panel.frames[5]);
    assert_eq!(fs::read_to_string(state.join(POSITION)).unwrap(), "2:1:0");
    assert_eq!(turns(&state), 1);
}

#[test]
fn turn_reflow_and_restart() {
    // At 24 px the portrait turn opens "The Green Buoy". In landscape
    // the next page starts at "been, a narrow road" in the opening chapter.
    for (device, expected, opening) in [
        (Device::X4Pro, "2:1:0", 0x221c_2c74),
        (Device::Waveshare, "2:0:519", 0xe25c_794c),
    ] {
        let root = card();
        let state = root.path().join("Sinopia");
        let mut panel = Panel::new(device);
        let keys = [Up, Left, Right, Select, Down, Select];
        run(device, root.path(), &mut panel, keys.into_iter()).unwrap();
        assert_eq!(panel.frames.len(), 5);
        assert_eq!(panel.frames[0], opening);
        assert_ne!(panel.frames[0], panel.frames[1]);
        assert_ne!(panel.frames[1], panel.frames[4]);
        let position = state.join(POSITION);
        assert_eq!(fs::read_to_string(&position).unwrap(), expected);
        assert!(!position.with_extension("bak").exists());
        assert_eq!(
            fs::read_to_string(state.join("sizes/9ad7e5a436520384.txt")).unwrap(),
            "25"
        );
        assert_eq!(turns(&state), 1);
        let mut resumed = Panel::new(device);
        run(device, root.path(), &mut resumed, std::iter::empty()).unwrap();
        assert_eq!(resumed.frames, [panel.frames[4]]);
        assert_eq!(fs::read_to_string(position).unwrap(), expected);
        assert_eq!(turns(&state), 1);
    }
}

fn interrupt(root: &Path, keys: &[Key], after: usize) -> Vec<u32> {
    let mut panel = Panel::new(Device::X4Pro);
    panel.fail_at = Some(after);
    let input = keys.iter().copied().chain(std::iter::once_with(|| {
        panic!("read another key after a rejected presentation")
    }));
    let error = run(Device::X4Pro, root, &mut panel, input).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert_eq!(panel.frames.len(), after);
    panel.frames
}

#[test]
fn failed_present_never_commits_an_unseen_book_turn_or_reflow() {
    let root = card();
    let state = root.path().join("Sinopia");
    interrupt(root.path(), &[], 0);
    assert!(!state.exists());

    let shown = interrupt(root.path(), &[Down, Right], 2);
    let position = state.join(POSITION);
    assert_eq!(fs::read_to_string(&position).unwrap(), "2:1:0");
    assert_eq!(turns(&state), 1);

    let retry = interrupt(root.path(), &[Select, Right, Select], 3);
    assert_eq!(retry[0], shown[1]);
    assert!(!state.join("sizes").exists());
    assert!(!state.join("typography").exists());
    assert!(!position.with_extension("bak").exists());
    assert_eq!(turns(&state), 1);

    let mut panel = Panel::new(Device::X4Pro);
    let keys = [Back, Back, Select, Down, Back, Left, Right, Up, Down];
    run(Device::X4Pro, root.path(), &mut panel, keys.into_iter()).unwrap();
    assert_eq!(panel.frames.len(), 10);
    assert_ne!(panel.frames[1], shown[1]);
    assert_eq!(panel.frames[2], shown[1]); // Leave the shelf.
    assert_eq!(panel.frames[5], shown[1]); // Cancel the size draft.
    assert_eq!(&panel.frames[6..], shown.repeat(2));
    assert_eq!(turns(&state), 5);
}

fn install_dictionary(
    state: &Path,
    stem: &str,
    entries: impl IntoIterator<Item = (&'static str, u32, u32)>,
    data: &[u8],
) {
    let mut index = Vec::new();
    let mut count = 0;
    for (word, offset, size) in entries {
        count += 1;
        index.extend_from_slice(word.as_bytes());
        index.push(0);
        index.extend(offset.to_be_bytes());
        index.extend(size.to_be_bytes());
    }
    let metadata = format!(
        "StarDict's dict ifo file\nversion=3.0.0\nbookname=Test\nwordcount={count}\nidxfilesize={}\nsametypesequence=m\n",
        index.len()
    );
    let base = state.join(stem);
    fs::write(base.with_extension("ifo"), metadata).unwrap();
    fs::write(base.with_extension("idx"), index).unwrap();
    fs::write(base.with_extension("dict"), data).unwrap();
}

#[test]
fn dictionary_finishes_before_next_key_and_stops_on_display_failure() {
    let root = card();
    let state = root.path().join("Sinopia");
    fs::create_dir(&state).unwrap();
    // Three validation batches, one completion frame. Repeated headwords
    // share their definitions and put "the" in the final batch.
    let entries = std::iter::repeat_n(("harbour", 0, 4), 129).chain([("the", 4, 7)]);
    install_dictionary(&state, "dictionary", entries, b"PortArticle");
    let loading = interrupt(root.path(), &[Menu, Down, Select], 4);
    let mut panel = Panel::new(Device::X4Pro);
    let keys = [Menu, Down, Select, Select, Select, Down, Select, Back];
    run(Device::X4Pro, root.path(), &mut panel, keys.into_iter()).unwrap();
    assert_eq!(panel.frames.len(), 10);
    assert_eq!(panel.frames[..4], loading);
    assert_ne!(panel.frames[3], panel.frames[4]); // Loading to selection.
    assert_ne!(panel.frames[4], panel.frames[5]); // Selection to definition.
    assert_eq!(panel.frames[4], panel.frames[6]);
    assert_ne!(panel.frames[6], panel.frames[7]); // Next word.
    assert_ne!(panel.frames[7], panel.frames[8]);
    assert_eq!(panel.frames[0], panel.frames[9]);
    assert!(!state.join(POSITION).exists());
    assert_eq!(turns(&state), 0);
}

#[test]
fn failed_import_does_not_masquerade_as_a_successful_sample_boot() {
    let root = card();
    fs::write(root.path().join("Books/tide.epub"), b"incomplete").unwrap();
    let mut panel = Panel::new(Device::X4Pro);
    let error = run(Device::X4Pro, root.path(), &mut panel, std::iter::empty()).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(panel.frames.is_empty());
    assert!(!root.path().join("Sinopia").exists());
}

#[cfg(not(feature = "networking"))]
#[test]
fn offline_shelf_matches_board_controls() {
    for device in [Device::X4Pro, Device::Waveshare] {
        let root = card();
        let mut simulator = Panel::new(device);
        let keys = [Back, Menu, Back, Select];
        run(device, root.path(), &mut simulator, keys.into_iter()).unwrap();

        let mut frame = super::framebuffer(device).unwrap();
        let mut board = Panel::new(device);
        let mut session = super::Session::open(Some(root.path()), &frame, |_| {}).unwrap();
        for key in keys {
            session
                .press(&mut frame, &mut board, super::button(key))
                .unwrap();
        }
        assert_eq!(simulator.frames[1..], board.frames);
    }
}

#[cfg(feature = "networking")]
#[test]
fn connect_reloads_the_reviewed_anchor_on_the_exact_copy_after_the_first_window() {
    use super::run_book;
    use sinopia_core::touch::{Direction, Gesture};
    use sinopia_core::{ProgressStore, Publication, ReadingPosition};
    use sinopia_storage::{
        FileProgressStore,
        library::{
            EpubFiles,
            marks::{self, Marks},
        },
    };

    for device in [Device::X4Pro, Device::Waveshare] {
        let root = card();
        let books = root.path().join("Books");
        let state = root.path().join("Sinopia");
        let mut original = Panel::new(device);
        run_book(
            device,
            root.path(),
            &books.join("tide.epub"),
            &mut original,
            [Touch(Gesture::Swipe(Direction::Left))].into_iter(),
        )
        .unwrap();
        let id = Publication::open(EPUB).unwrap().book_id();
        let mut progress = FileProgressStore::on_fat(&state);
        let old = fs::read(state.join(POSITION)).unwrap();
        let flags = Marks {
            favourite: true,
            finished: true,
        };
        marks::save(&state, id, flags).unwrap();

        // Connect owns the card between runs. A download can share an ID
        // with another copy. Pick its path using actual directory order.
        for i in 0..7 {
            fs::write(books.join(format!("copy {i}.EPUB")), EPUB).unwrap();
        }
        let target = EpubFiles::open(&books)
            .unwrap()
            .skip(5)
            .map(Result::unwrap)
            .find(|path| !path.ends_with("tide.epub"))
            .unwrap()
            .canonicalize()
            .unwrap();
        let reviewed = ReadingPosition {
            chapter: Some(0),
            byte_offset: 54,
        };
        progress.save(id, reviewed).unwrap();
        let mut rejected = Panel::new(device);
        rejected.fail_at = Some(0);
        let error = run_book(
            device,
            root.path(),
            &target,
            &mut rejected,
            [Down].into_iter(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(fs::read(state.join("last.txt")).unwrap(), b"tide.epub");
        assert_eq!(progress.load(id).unwrap(), Some(reviewed));

        let mut resumed = Panel::new(device);
        run_book(
            device,
            root.path(),
            &target,
            &mut resumed,
            [Back, Back].into_iter(),
        )
        .unwrap();
        assert_eq!(resumed.frames.len(), 3);
        assert_eq!(resumed.frames[0], original.frames[0]);
        assert_eq!(resumed.frames[2], original.frames[0]);
        assert_eq!(
            fs::read_to_string(state.join("last.txt")).unwrap(),
            target.file_name().unwrap().to_str().unwrap()
        );
        assert_eq!(progress.load(id).unwrap(), Some(reviewed));
        assert_eq!(
            fs::read(state.join(POSITION).with_extension("bak")).unwrap(),
            old
        );
        assert_eq!(marks::load(&state, id).unwrap(), flags);
        assert_eq!(turns(&state), 1);

        // An ordinary restart and the next real turn use the selected file.
        let mut restart = Panel::new(device);
        run(device, root.path(), &mut restart, [Down].into_iter()).unwrap();
        assert_eq!(restart.frames, original.frames);
        assert_eq!(fs::read(state.join(POSITION)).unwrap(), old);
        assert_eq!(turns(&state), 2);
        assert_eq!(marks::load(&state, id).unwrap(), flags);
    }
}

#[cfg(feature = "networking")]
#[test]
fn connect_rejects_invalid_paths_without_opening_the_previous_book() {
    let root = card();
    let books = root.path().join("Books");
    let nested = books.join("nested");
    fs::create_dir(&nested).unwrap();
    for path in [
        root.path().join("tide.epub"),
        nested.join("tide.epub"),
        books.join(".hidden.epub"),
        books.join("staged.epub.part"),
    ] {
        fs::write(path, EPUB).unwrap();
    }
    fs::create_dir(books.join("directory.epub")).unwrap();
    fs::write(books.join("broken.epub"), b"incomplete").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.path().join("tide.epub"), books.join("linked.epub"))
            .unwrap();
        fs::hard_link(root.path().join("tide.epub"), books.join("hardlink.epub")).unwrap();
    }
    let mut panel = Panel::new(Device::X4Pro);
    for name in [
        "../tide.epub",
        "nested/tide.epub",
        ".hidden.epub",
        "staged.epub.part",
        "missing.epub",
        "directory.epub",
        "broken.epub",
        "linked.epub",
        "hardlink.epub",
    ] {
        let error = super::run_book(
            Device::X4Pro,
            root.path(),
            &books.join(name),
            &mut panel,
            std::iter::empty(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(!error.to_string().contains(name));
    }
    assert!(panel.frames.is_empty());
    assert!(!root.path().join("Sinopia").exists());
}
