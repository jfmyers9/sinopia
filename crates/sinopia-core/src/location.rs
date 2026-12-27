//! Locations in the linear spine's normalized text, independent of pagination.
//!
//! Scans are synchronous. Each step consumes a decoder window, discarding its
//! prefix before advancing. Hidden markup can take up to EpubLimits::chapter_bytes
//! to produce a window. One pass visits at most EpubLimits::spine_items entries,
//! including repeats. The host can cancel between calls or fail a source read.
//! Only the excerpt retains output beyond the current window.
use crate::{Publication, ReadingPosition};
use alloc::string::String;

fn chapter(
    book: &Publication<'_>,
    index: usize,
    mut visit: impl FnMut(usize, &str) -> Option<()>,
) -> Option<()> {
    let Some(mut window) = book.window(index).ok()? else {
        return Some(());
    };
    loop {
        visit(window.base, window.section.text())?;
        if window.done() {
            return Some(());
        }
        window.advance(book, window.end()).ok()?;
    }
}

/// Visit each window of normalized text in reading order. The callback
/// receives a zero-based chapter, its UTF-8 byte offset and the window.
/// Return None to cancel between windows. Treat all output as provisional
/// until the full scan succeeds, including CRC checks at chapter ends.
pub fn visit(
    book: &Publication<'_>,
    mut window: impl FnMut(usize, usize, &str) -> Option<()>,
) -> Option<()> {
    for index in 0..book.spine().len() {
        chapter(book, index, |base, text| window(index, base, text))?;
    }
    Some(())
}

// Always finish the scan. A late decode or CRC error invalidates the total.
fn measure(book: &Publication<'_>, anchor: Option<(usize, usize)>) -> Option<(u64, Option<u64>)> {
    let mut total = 0u64;
    let mut before = None;
    visit(book, |item, base, text| {
        if let Some((index, byte)) = anchor
            && item == index
            && (base..base + text.len()).contains(&byte)
        {
            before = Some(total.checked_add(text.get(..byte - base)?.chars().count() as u64)?);
        }
        total = total.checked_add(text.chars().count() as u64)?;
        Some(())
    })?;
    (total != 0).then_some((total, before))
}

fn anchor(book: &Publication<'_>, position: ReadingPosition) -> Option<(usize, usize)> {
    let index = usize::try_from(position.chapter?).ok()?;
    book.spine().get(index)?;
    Some((index, usize::try_from(position.byte_offset).ok()?))
}

/// Exact normalized scalar counts (before the anchor, whole spine).
/// Use these for consistent integer rounding at display boundaries.
pub fn counts(book: &Publication<'_>, position: ReadingPosition) -> Option<(u64, u64)> {
    let (total, before) = measure(book, Some(anchor(book, position)?))?;
    Some((before?, total))
}

/// Fraction of normalized Unicode scalars strictly before a valid scalar
/// start, including whitespace and final newlines. Empty chapters keep their
/// spine indices. Like KOSync's whole_book_fraction, this is always below 1.
pub fn fraction(book: &Publication<'_>, position: ReadingPosition) -> Option<f64> {
    let (before, total) = counts(book, position)?;
    Some(before as f64 / total as f64)
}

/// Preview only. Count once, then stream up to and including the target
/// chapter. Skip whitespace forward across chapters, falling back to the last
/// non-whitespace scalar if the requested fraction reaches trailing space.
pub fn approximate(book: &Publication<'_>, fraction: f64) -> Option<ReadingPosition> {
    if !(0.0..=1.0).contains(&fraction) {
        return None;
    }
    let (total, _) = measure(book, None)?;
    let mut target = (fraction * total as f64) as u64;
    // Recover an exact scalar boundary if the multiplication rounded down.
    if target < total && (target + 1) as f64 / total as f64 <= fraction {
        target += 1;
    }
    let mut seen = 0u64;
    let mut last = None;
    for index in 0..book.spine().len() {
        let item = u32::try_from(index).ok()?;
        let mut found = false;
        chapter(book, index, |base, text| {
            if !found {
                for (offset, ch) in text.char_indices() {
                    if !ch.is_whitespace() {
                        last = Some(ReadingPosition {
                            chapter: Some(item),
                            byte_offset: (base + offset) as u64,
                        });
                        if seen >= target {
                            found = true;
                            break;
                        }
                    }
                    seen = seen.checked_add(1)?;
                }
            }
            Some(())
        })?;
        if found {
            return last;
        }
    }
    last
}

/// One line starting at the supplied scalar, limited to its chapter and at
/// most `max_chars` Unicode scalars. Collapse whitespace and control runs.
/// Empty previews and invalid positions have no excerpt. Finish decoding
/// the chapter to verify it, even when the output limit has been reached.
pub fn excerpt(
    book: &Publication<'_>,
    position: ReadingPosition,
    max_chars: usize,
) -> Option<String> {
    if max_chars == 0 {
        return None;
    }
    let (index, byte) = anchor(book, position)?;
    let mut output = String::new();
    let mut left = max_chars;
    let mut gap = false;
    chapter(book, index, |base, text| {
        if left == 0 || byte >= base + text.len() {
            return Some(());
        }
        for ch in text.get(byte.saturating_sub(base)..)?.chars() {
            if ch.is_whitespace() || ch.is_control() {
                gap = !output.is_empty();
                continue;
            }
            let cost = 1 + usize::from(gap);
            if left < cost {
                left = 0;
                break;
            }
            output.try_reserve(ch.len_utf8() + usize::from(gap)).ok()?;
            if gap {
                output.push(' ');
                gap = false;
            }
            output.push(ch);
            left -= cost;
            if left == 0 {
                break;
            }
        }
        Some(())
    })?;
    (!output.is_empty()).then_some(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EpubError, EpubLimits};
    use alloc::{format, vec::Vec};

    const SAMPLE: &[u8] = include_bytes!("../tests/fixtures/the-tide-clock.epub");

    // Keep the sample's metadata and redirect its three directory entries to
    // stored XHTML payloads of arbitrary length, entirely in memory.
    fn with_bodies(bodies: [&str; 3]) -> Vec<u8> {
        let zip = tinyzip::Archive::open(SAMPLE).unwrap();
        let directory = SAMPLE.windows(4).position(|s| s == b"PK\x01\x02").unwrap();
        let mut bytes = SAMPLE[..directory].to_vec();
        let mut headers = SAMPLE[directory..].to_vec();
        for (i, body) in bodies.iter().enumerate() {
            let path = format!("OPS/text/part {}.xhtml", i + 1);
            let entry = zip.find_file(&path).unwrap().data_range().unwrap();
            let range = entry.local_header_range;
            let mut local = SAMPLE[range.start as usize..range.end as usize].to_vec();
            let xml = format!("<body>{body}</body>");
            let size = (xml.len() as u32).to_le_bytes();
            local[8..10].fill(0); // stored
            local[14..18].copy_from_slice(&crc32fast::hash(xml.as_bytes()).to_le_bytes());
            local[18..22].copy_from_slice(&size);
            local[22..26].copy_from_slice(&size);
            let name = headers
                .windows(path.len())
                .position(|s| s == path.as_bytes())
                .unwrap();
            let central = &mut headers[name - 46..name];
            central[10..28].copy_from_slice(&local[8..26]);
            central[42..46].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&local);
            bytes.extend_from_slice(xml.as_bytes());
        }
        let end = headers.len() - 6; // directory offset in the comment-free footer
        headers[end..end + 4].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&headers);
        bytes
    }

    fn at(chapter: u32, byte_offset: u64) -> ReadingPosition {
        ReadingPosition {
            chapter: Some(chapter),
            byte_offset,
        }
    }

    #[test]
    fn visit_keeps_empty_chapter_indices_and_propagates_cancellation() {
        let bytes = with_bodies(["<p>船</p>", "", "123"]);
        let book = Publication::open(&bytes[..]).unwrap();
        let mut calls = 0;
        assert_eq!(
            visit(&book, |index, base, text| {
                assert_eq!((index, base, text), (0, 0, "船\n"));
                calls += 1;
                None
            }),
            None
        );
        assert_eq!(calls, 1);
        assert_eq!(counts(&book, at(2, 1)), Some((3, 6)));
        assert_eq!(counts(&book, at(0, 1)), None);
    }

    #[test]
    fn matches_kosync_scalar_counts_including_terminal_newlines() {
        let book = Publication::open(SAMPLE).unwrap();
        for (item, byte, before) in [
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
                fraction(&book, at(item, byte)),
                Some(before as f64 / 1880.0)
            );
        }
        assert_eq!(approximate(&book, 0.0), Some(at(0, 0)));
        // Multiplying this reported fraction by 1880 rounds just below 15.
        assert_eq!(approximate(&book, 15.0 / 1880.0), Some(at(0, 15)));
        assert_eq!(approximate(&book, 3.0 / 1880.0), Some(at(0, 4)));
        assert_eq!(approximate(&book, 641.0 / 1880.0), Some(at(1, 0)));
        assert_eq!(approximate(&book, 1055.0 / 1880.0), Some(at(1, 439)));
        assert_eq!(approximate(&book, 1.0), Some(at(2, 469)));
    }

    #[test]
    fn empty_items_keep_indices_and_unicode_uses_scalar_starts() {
        let bytes = with_bodies(["<p> A   🦀e&#x301; </p>", " ", "<p>界</p>"]);
        let book = Publication::open(&bytes[..]).unwrap();
        // Normalized text is "A 🦀é\n", empty, "界\n".
        for (offset, ordinal) in [(0, 0), (2, 2), (6, 3), (7, 4)] {
            let pos = at(0, offset);
            let progress = ordinal as f64 / 8.0;
            assert_eq!(fraction(&book, pos), Some(progress));
            assert_eq!(approximate(&book, progress), Some(pos));
        }
        assert_eq!(fraction(&book, at(2, 0)), Some(0.75));
        assert_eq!(approximate(&book, 5.0 / 8.0), Some(at(2, 0)));
        assert_eq!(approximate(&book, 1.0), Some(at(2, 0)));
        assert_eq!(excerpt(&book, at(0, 1), 2).as_deref(), Some("🦀e"));
        for pos in [at(0, 3), at(0, 8), at(1, 0), at(2, 2)] {
            assert_eq!(fraction(&book, pos), None);
            assert_eq!(excerpt(&book, pos, 4), None);
        }
        let bytes = with_bodies(["", " ", "<script>hidden</script>"]);
        let empty = Publication::open(&bytes[..]).unwrap();
        assert_eq!(fraction(&empty, at(0, 0)), None);
        assert_eq!(approximate(&empty, 0.5), None);
        assert_eq!(excerpt(&empty, at(0, 0), 1), None);
    }

    #[test]
    fn long_item_discards_windows_and_validates_the_tail_after_a_short_preview() {
        // Split a four-byte scalar across the first 4 KiB input boundary.
        let prefix = "x".repeat(4096 - "<body>".len() - 1);
        let body = format!("{prefix}🌊\u{2028}界{}", "z".repeat(70_000));
        let mut bytes = with_bodies(["", &body, ""]);
        let limits = EpubLimits::embedded();
        let book = Publication::with_limits(&bytes[..], limits).unwrap();
        assert!(matches!(book.open_chapter(1), Err(EpubError::Limit)));
        let mut windows = 0;
        chapter(&book, 1, |_, text| {
            assert!(text.len() <= 4096 + 4);
            windows += 1;
            Some(())
        })
        .unwrap();
        assert!(windows > 16);
        let pos = at(1, prefix.len() as u64 - 1);
        assert_eq!(excerpt(&book, pos, 4).as_deref(), Some("x🌊 界"));
        let tail = at(1, body.len() as u64 - 1);
        let percent = fraction(&book, tail).unwrap();
        assert_eq!(approximate(&book, percent), Some(tail));
        drop(book);
        let zip = tinyzip::Archive::open(&bytes[..]).unwrap();
        let end = zip
            .find_file("OPS/text/part 2.xhtml")
            .unwrap()
            .data_range()
            .unwrap()
            .data_range
            .end;
        bytes[end as usize - 10] ^= 1;
        let broken = Publication::with_limits(&bytes[..], limits).unwrap();
        assert_eq!(fraction(&broken, pos), None);
        assert_eq!(approximate(&broken, 0.0), None);
        assert_eq!(excerpt(&broken, pos, 1), None);
    }

    #[test]
    fn reject_invalid_anchors_and_fractions_without_clamping() {
        let book = Publication::open(SAMPLE).unwrap();
        for pos in [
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
            assert_eq!(fraction(&book, pos), None);
            assert_eq!(excerpt(&book, pos, 50), None);
        }
        for value in [-0.1, 1.01, f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
            assert_eq!(approximate(&book, value), None);
        }
    }

    #[test]
    fn excerpts_are_one_line_and_bound_scalars_not_bytes() {
        let book = Publication::open(SAMPLE).unwrap();
        let preview = |byte, limit| excerpt(&book, at(1, byte), limit);
        assert_eq!(preview(0, 0), None);
        assert_eq!(preview(0, 15).as_deref(), Some("The Green Buoy"));
        assert_eq!(preview(0, 17).as_deref(), Some("The Green Buoy “D"));
        assert_eq!(preview(14, 1).as_deref(), Some("“"));
        assert_eq!(preview(804, 1), None);
        assert_eq!(preview(803, usize::MAX).as_deref(), Some("."));
    }

    #[test]
    fn streaming_respects_chapter_limits_and_late_failures() {
        let limits = EpubLimits {
            collected_chapter_bytes: 0,
            ..EpubLimits::embedded()
        };
        let book = Publication::with_limits(SAMPLE, limits).unwrap();
        assert!(matches!(book.open_chapter(0), Err(EpubError::Limit)));
        assert_eq!(fraction(&book, at(1, 439)), Some(1055.0 / 1880.0));
        assert_eq!(approximate(&book, 1.0), Some(at(2, 469)));
        assert_eq!(excerpt(&book, at(0, 0), 3).as_deref(), Some("The"));

        let limited = Publication::with_limits(
            SAMPLE,
            EpubLimits {
                chapter_bytes: 900,
                ..limits
            },
        )
        .unwrap();
        assert_eq!(fraction(&limited, at(0, 0)), None);
        assert_eq!(approximate(&limited, 0.0), None);
        assert_eq!(excerpt(&limited, at(1, 0), 1), None);
        assert_eq!(excerpt(&limited, at(0, 0), 3).as_deref(), Some("The"));
    }
}
