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

// Always finish the scan. A late decode or CRC error invalidates the total.
fn measure(book: &Publication<'_>, anchor: Option<(usize, usize)>) -> Option<(u64, Option<u64>)> {
    let mut total = 0u64;
    let mut before = None;
    for index in 0..book.spine().len() {
        chapter(book, index, |base, text| {
            if let Some((item, byte)) = anchor
                && item == index
                && (base..base + text.len()).contains(&byte)
            {
                before = Some(total.checked_add(text.get(..byte - base)?.chars().count() as u64)?);
            }
            total = total.checked_add(text.chars().count() as u64)?;
            Some(())
        })?;
    }
    (total != 0).then_some((total, before))
}

fn anchor(book: &Publication<'_>, position: ReadingPosition) -> Option<(usize, usize)> {
    let index = usize::try_from(position.chapter?).ok()?;
    book.spine().get(index)?;
    Some((index, usize::try_from(position.byte_offset).ok()?))
}

/// Fraction of normalized Unicode scalars strictly before a valid scalar
/// start, including whitespace and final newlines. Empty chapters keep their
/// spine indices. Like KOSync's whole_book_fraction, this is always below 1.
pub fn fraction(book: &Publication<'_>, position: ReadingPosition) -> Option<f64> {
    let (total, before) = measure(book, Some(anchor(book, position)?))?;
    Some(before? as f64 / total as f64)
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

    const SAMPLE: &[u8] = include_bytes!("../tests/fixtures/the-tide-clock.epub");

    fn at(chapter: u32, byte_offset: u64) -> ReadingPosition {
        ReadingPosition {
            chapter: Some(chapter),
            byte_offset,
        }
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
        assert_eq!(approximate(&book, 3.0 / 1880.0), Some(at(0, 4)));
        assert_eq!(approximate(&book, 641.0 / 1880.0), Some(at(1, 0)));
        assert_eq!(approximate(&book, 1055.0 / 1880.0), Some(at(1, 439)));
        assert_eq!(approximate(&book, 1.0), Some(at(2, 469)));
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
