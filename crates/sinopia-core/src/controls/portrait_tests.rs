use super::{Frame, PortraitLibrary, PortraitRow};
use crate::PixelFormat;

const FONT: &[u8] = include_bytes!("../../tests/fixtures/LiberationSerif-Regular.ttf");

#[test]
fn imported_book_ids_are_never_substituted_for_missing_metadata() {
    let key = "abcde023456789ff";
    let filename = "abcde023456789ff.epub";
    let mut row = PortraitRow {
        title: "The Tide Clock",
        filename,
        ..Default::default()
    };
    assert_eq!(row.labels(), ("The Tide Clock", ""));
    for title in ["", key, filename] {
        row.title = title;
        assert_eq!(row.labels(), ("Untitled book", ""));
    }
    row.author = "An author";
    assert_eq!(row.labels(), ("Untitled book", "An author"));
    row.filename = "The Tide Clock.epub";
    row.title = row.filename;
    assert_eq!(row.labels(), ("The Tide Clock", "An author"));
    row.author = "";
    assert_eq!(row.labels(), ("The Tide Clock", ""));
    row.title = "A different title";
    assert_eq!(row.labels(), ("A different title", "The Tide Clock.epub"));
}

#[test]
fn two_line_title_is_legible_in_the_last_slot_without_moving_the_footer() {
    let library = PortraitLibrary {
        folder: "2/4",
        page: "Page 12",
        hint: "Message",
        previous: true,
        next: false,
    };
    let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
    let ptr = frame.pixels().as_ptr();
    let mut rows = [PortraitRow {
        title: "A short story",
        author: "A long author name that should fit beside the status",
        filename: "",
        status: "Resume · Copies",
    }; 5];
    library.draw(&mut frame, FONT, &rows, Some(0)).unwrap();
    let before = frame.pixels().to_vec();
    rows[4].title = "Beyond the edge of this unknown world and back again";
    library.draw(&mut frame, FONT, &rows, Some(0)).unwrap();
    let top = crate::touch::ROW_TOP + 4 * crate::touch::ROW_PITCH;
    for (start, end) in [
        (top + 12, top + 31),
        (top + 56, top + 72),
        (top + 81, top + 112),
    ] {
        assert!(
            frame.pixels()[start * 60..end * 60]
                .iter()
                .any(|&b| b != 255)
        );
    }
    for title in [
        "L’île mystérieuse ".repeat(60),
        "W".repeat(192),
        "e\u{301}".repeat(95),
    ] {
        let mut rows = rows;
        rows[4].title = &title;
        library.draw(&mut frame, FONT, &rows, Some(0)).unwrap();
        assert_eq!(frame.pixels().as_ptr(), ptr);
        assert!(frame.pixels()[..top * 60] == before[..top * 60]);
        assert!(frame.pixels()[688 * 60..] == before[688 * 60..]);
    }
}

#[test]
fn small_jacket_handles_long_titles_without_ink_outside_the_cover() {
    let mut frame = Frame::with_format(80, 112, PixelFormat::Mono1, 1120).unwrap();
    let labels = super::bookshelf::Labels::new(FONT).unwrap();
    labels.jacket(&mut frame, 12, 12, "L’île mystérieuse and the mountains");
    assert_eq!(frame.gray_at(12, 12), 0);
    assert_eq!(frame.gray_at(67, 99), 0);
    for y in 0..112 {
        for x in 0..80 {
            if !(12..68).contains(&x) || !(12..100).contains(&y) {
                assert_eq!(frame.gray_at(x, y), 255);
            }
        }
    }
}
