#![cfg(feature = "filesystem")]

use sinopia_core::{Display, Frame, ProgressStore, ReadingPosition, controls::Command::*};
use sinopia_kindle::{
    Error, Host, Profile,
    filesystem::{FileHost, Library},
};
use sinopia_reader::Limits;
use std::{
    fs, io,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

const FONT: &[u8] = include_bytes!("../../desktop/assets/fonts/LiberationSerif-Regular.ttf");
const EPUB: &[u8] = include_bytes!("../../../examples/the-tide-clock.epub");
const PROFILE: Profile = Profile {
    width: 480,
    height: 800,
    font_size: 44,
};

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "sinopia-kindle-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn state(&self) -> PathBuf {
        self.0.join("state")
    }

    fn open(&self) -> Library {
        Library::open(&self.0, &self.state()).unwrap()
    }

    fn books(&self) {
        fs::write(self.0.join("a.epub"), EPUB).unwrap();
        // Repack the local fixture with a distinct title and publication ID.
        assert!(
            Command::new("python3")
                .current_dir(&self.0)
                .args([
                    "-c",
                    r#"
import zipfile
with zipfile.ZipFile("a.epub") as src, zipfile.ZipFile("b.epub", "w") as dst:
    for entry in src.infolist():
        dst.writestr(entry, src.read(entry).replace(b"The Tide Clock", b"Another Clock"))
"#
                ])
                .status()
                .unwrap()
                .success()
        );
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[derive(Default)]
struct Panel {
    frames: Vec<Vec<u8>>,
    fail_at: usize,
    buffer: Option<*const u8>,
}

impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        let pixels = frame.pixels();
        assert_eq!(*self.buffer.get_or_insert(pixels.as_ptr()), pixels.as_ptr());
        if self.frames.len() + 1 == self.fail_at {
            return Err(io::Error::other("refresh failed"));
        }
        self.frames.push(pixels.to_vec());
        Ok(())
    }
}

#[test]
fn two_books_keep_separate_sizes_and_interior_anchors_across_rename() {
    let dir = Directory::new();
    dir.books();
    let mut library = dir.open();
    let ids: Vec<_> = library
        .shelf()
        .books()
        .iter()
        .map(|b| b.id.unwrap())
        .collect();
    assert_eq!(ids.len(), 2);
    let mut panel = Panel::default();
    let mut commands = [
        Up, Select, Right, Menu, Right, Select, Back, Down, Select, Right, Right, Menu, Left,
        Select, Back, Back, Down,
    ]
    .into_iter();
    let last = library
        .run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut panel,
            &mut commands,
        )
        .unwrap();
    assert_eq!(commands.next(), Some(Down));
    assert_eq!(library.shelf().focus(), 1);
    assert_eq!(panel.frames.len(), 15);
    drop(library);
    fs::rename(dir.0.join("a.epub"), dir.0.join("renamed.EPUB")).unwrap();

    let host = FileHost::new(&dir.state());
    let anchors = [
        host.load(ids[0]).unwrap().unwrap(),
        host.load(ids[1]).unwrap().unwrap(),
    ];
    assert!(anchors[0].byte_offset > 0);
    assert_ne!(anchors[0], anchors[1]);
    assert_eq!(last, Some(anchors[1]));
    for (i, size, frame) in [(0, 45, 5), (1, 43, 13)] {
        assert_eq!(host.load_size(ids[i]).unwrap(), Some(size));
        let mut reopened = dir.open();
        // Native ordering can change on rename.
        let offset = usize::from(reopened.shelf().selected().unwrap().id != Some(ids[i]));
        let commands = [Down, Select].into_iter().skip(1 - offset);
        let mut resumed = Panel::default();
        let actual = reopened
            .run(PROFILE, FONT, &Limits::embedded(), &mut resumed, commands)
            .unwrap();
        assert_eq!(actual, Some(anchors[i]));
        assert!(resumed.frames.last().unwrap() == &panel.frames[frame]);
    }
}

#[test]
fn failed_turn_and_failed_apply_leave_prior_records_intact() {
    let dir = Directory::new();
    fs::write(dir.0.join("book.epub"), EPUB).unwrap();
    let mut library = dir.open();
    let id = library.shelf().selected().unwrap().id.unwrap();
    let mut host = FileHost::new(&dir.state());
    let start = ReadingPosition {
        chapter: Some(0),
        byte_offset: 0,
    };
    host.save(id, start).unwrap();
    host.save_size(id, 42).unwrap();

    for (fail_at, input) in [
        (3, &[Select, Right][..]),
        (5, &[Select, Menu, Right, Select][..]),
    ] {
        let mut panel = Panel {
            fail_at,
            ..Panel::default()
        };
        let result = library.run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut panel,
            input.iter().copied(),
        );
        assert!(matches!(result, Err(Error::Display(_))));
        assert_eq!(host.load(id).unwrap(), Some(start));
        assert_eq!(host.load_size(id).unwrap(), Some(42));
    }

    // Make just the staging path unwritable, including for privileged test runners.
    fs::create_dir(dir.state().join("sizes").join(format!("{id}.new"))).unwrap();
    let result = library.run(
        PROFILE,
        FONT,
        &Limits::embedded(),
        &mut Panel::default(),
        [Select, Right, Menu, Right, Select, Right],
    );
    assert!(matches!(result, Err(Error::Store(_))));
    assert_ne!(host.load(id).unwrap(), Some(start));
    assert_eq!(host.load_size(id).unwrap(), Some(42));
}

#[test]
fn empty_broken_and_replaced_rows_never_open_a_different_book() {
    let dir = Directory::new();
    for expected in [1, 2] {
        let mut panel = Panel::default();
        let anchor = dir
            .open()
            .run(
                PROFILE,
                FONT,
                &Limits::embedded(),
                &mut panel,
                [Select, Back],
            )
            .unwrap();
        assert_eq!(anchor, None);
        assert_eq!(panel.frames.len(), expected);
        fs::write(dir.0.join("bad.epub"), b"bad").unwrap();
    }
    fs::remove_file(dir.0.join("bad.epub")).unwrap();
    dir.books();
    let mut library = dir.open();
    let books = library.shelf().books();
    fs::copy(&books[1].locations[0], &books[0].locations[0]).unwrap();
    let mut panel = Panel::default();
    let anchor = library
        .run(
            PROFILE,
            FONT,
            &Limits::embedded(),
            &mut panel,
            [Select, Back],
        )
        .unwrap();
    assert_eq!(anchor, None);
    assert_eq!(panel.frames.len(), 2);
    assert!(!dir.state().exists());
}

#[test]
fn progress_write_failure_after_refresh_stops_before_the_next_command() {
    let dir = Directory::new();
    fs::write(dir.0.join("book.epub"), EPUB).unwrap();
    let mut panel = Panel::default();
    let mut input = [Select, Right, Menu].into_iter();
    // The state directory becomes unavailable after the first page was read.
    let commands = input.by_ref().inspect(|command| {
        if *command == Right {
            fs::write(dir.state(), b"blocked").unwrap();
        }
    });
    let result = dir
        .open()
        .run(PROFILE, FONT, &Limits::embedded(), &mut panel, commands);
    assert!(matches!(result, Err(Error::Store(_))));
    assert_eq!(input.next(), Some(Menu));
    assert_eq!(panel.frames.len(), 3);
    assert_eq!(fs::read(dir.state()).unwrap(), b"blocked");
}
