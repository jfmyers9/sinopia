use sinopia_core::{EpubError, EpubLimits, Publication, ReadingPosition};
use sinopia_kosync::{ProgressError, whole_book_fraction};
use std::process::Command;

const BOOK: &[u8] = include_bytes!("../../../../examples/the-tide-clock.epub");

fn at(chapter: u32, byte_offset: u64) -> ReadingPosition {
    ReadingPosition {
        chapter: Some(chapter),
        byte_offset,
    }
}

// Replace the three linear bodies, preserving the non-linear navigation item
// and the original package order. Use the same Python standard library as the
// binary compatibility fixtures, with the archive kept entirely in memory.
fn with_bodies(bodies: [&str; 3]) -> Vec<u8> {
    let output = Command::new("python3")
        .current_dir("..")
        .args([
            "-c",
            r#"
import io, sys, zipfile
from compat import SAMPLE
out = io.BytesIO()
bodies = {f"OPS/text/part {i}.xhtml": body for i, body in enumerate(sys.argv[1:], 1)}
with zipfile.ZipFile(SAMPLE) as src, zipfile.ZipFile(out, "w") as dst:
    for name in src.namelist():
        data = src.read(name)
        if name in bodies:
            body = bodies[name]
            data = f'<html xmlns="http://www.w3.org/1999/xhtml"><body>{body}</body></html>'.encode()
        dst.writestr(name, data)
sys.stdout.buffer.write(out.getvalue())
"#,
        ])
        .args(bodies)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn unequal_chapters_and_normalized_boundaries() {
    let book = Publication::open(BOOK).unwrap();
    // Lengths including terminal newlines are 642, 777 and 461 scalars.
    for (chapter, byte, before) in [
        (0, 0, 0),
        (0, 54, 54),
        (0, 641, 641),
        (1, 0, 642),
        (1, 439, 1055),
        (1, 804, 1418),
        (2, 0, 1419),
        (2, 472, 1879),
    ] {
        assert_eq!(
            whole_book_fraction(&book, at(chapter, byte)),
            Ok(before as f64 / 1880.0)
        );
    }
}

#[test]
fn unicode_scalars_and_empty_spine_items_preserve_normalized_offsets() {
    let bytes = with_bodies(["<p> A   🦀e&#x301; </p>", "<p>   </p>", "<p>界</p>"]);
    let book = Publication::open(bytes.as_slice()).unwrap();
    // "A 🦀é\n", empty, "界\n". The combining mark counts separately.
    for (byte, before) in [(0, 0), (1, 1), (2, 2), (6, 3), (7, 4), (9, 5)] {
        assert_eq!(
            whole_book_fraction(&book, at(0, byte)),
            Ok(before as f64 / 8.0)
        );
    }
    assert_eq!(whole_book_fraction(&book, at(2, 0)), Ok(6.0 / 8.0));
    assert_eq!(whole_book_fraction(&book, at(2, 3)), Ok(7.0 / 8.0));
    for invalid in [at(0, 3), at(0, 8), at(0, 10), at(1, 0), at(2, 2), at(2, 4)] {
        assert_eq!(
            whole_book_fraction(&book, invalid),
            Err(ProgressError::InvalidPosition)
        );
    }
}

#[test]
fn empty_book_has_no_fraction() {
    let bytes = with_bodies(["", "  ", "<script>ignored</script>"]);
    let book = Publication::open(bytes.as_slice()).unwrap();
    assert_eq!(
        whole_book_fraction(&book, at(0, 0)),
        Err(ProgressError::EmptyBook)
    );
}

#[test]
fn invalid_positions_are_never_clamped_or_moved_to_a_different_item() {
    let book = Publication::open(BOOK).unwrap();
    for invalid in [
        ReadingPosition {
            chapter: None,
            byte_offset: 0,
        },
        at(0, 642),
        at(1, 17),
        at(2, 473),
        at(3, 0),
        at(u32::MAX, 0),
        at(0, u64::MAX),
    ] {
        assert_eq!(
            whole_book_fraction(&book, invalid),
            Err(ProgressError::InvalidPosition)
        );
    }
}

#[test]
fn later_collection_error_does_not_yield_partial_progress() {
    let limits = EpubLimits {
        collected_chapter_bytes: 900,
        ..EpubLimits::default()
    };
    let book = Publication::with_limits(BOOK, limits).unwrap();
    assert!(book.open_chapter(0).unwrap().is_some());
    assert_eq!(
        whole_book_fraction(&book, at(0, 54)),
        Err(ProgressError::Publication(EpubError::Limit))
    );
}
