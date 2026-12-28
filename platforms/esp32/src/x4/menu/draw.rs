use super::{Action, Frame, Menu, PixelFormat, Rect, TARGETS, TextReader, io};
use alloc::format;
use sinopia_core::controls::bookshelf::Labels;

pub(crate) fn fill(frame: &mut Frame, Rect(x, y, w, h): Rect) {
    for row in y..y + h {
        for col in x..x + w {
            frame.set_gray(col, row, 0)
        }
    }
}
pub(crate) fn outline(frame: &mut Frame, Rect(x, y, w, h): Rect) {
    for top in [y, y + h - 2] {
        fill(frame, Rect(x, top, w, 2));
    }
    for left in [x, x + w - 2] {
        fill(frame, Rect(left, y, 2, h));
    }
}
pub(crate) fn invert(frame: &mut Frame, Rect(x, y, w, h): Rect) {
    for row in frame.rows_mut().skip(y).take(h) {
        for i in x..x + w {
            row[i / 8] ^= 0x80 >> (i % 8);
        }
    }
}
pub(crate) fn arrow(frame: &mut Frame, x: usize, y: usize, right: bool) {
    for d in 0..11 {
        let left = if right { x + 5 - d } else { x + d - 5 };
        fill(frame, Rect(left, y - 1 + d, 3, 3));
        fill(frame, Rect(left, y - 1 - d, 3, 3));
    }
}
pub(crate) fn sheet(frame: &mut Frame, book: Option<&Frame>, top: usize) -> io::Result<()> {
    let valid = |f: &Frame| (f.width(), f.height(), f.format()) == (480, 800, PixelFormat::Mono1);
    if !valid(frame) || book.is_some_and(|b| !valid(b)) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    frame.clear();
    if let Some(book) = book {
        // End at a blank scan line when possible so the sheet does not
        // leave half a line of body text above its top border.
        let edge = top.saturating_sub(6);
        let cutoff = (edge.saturating_sub(64)..edge)
            .rev()
            .find(|&y| {
                book.pixels()[y * book.stride()..(y + 1) * book.stride()]
                    .iter()
                    .all(|&b| b == 255)
            })
            .unwrap_or(edge);
        for (row, source) in frame
            .rows_mut()
            .zip(book.pixels().chunks_exact(book.stride()))
            .take(cutoff)
        {
            row.copy_from_slice(source);
        }
        fill(frame, Rect(0, top, 480, 3));
    }
    Ok(())
}
pub(crate) fn disk(f: &mut Frame, x: usize, y: usize, r: usize, color: u8) {
    for j in y - r..=y + r {
        for i in x - r..=x + r {
            if i.abs_diff(x).pow(2) + j.abs_diff(y).pow(2) <= r * r {
                f.set_gray(i, j, color)
            }
        }
    }
}
pub(crate) fn sun(f: &mut Frame, x: usize, y: usize) {
    disk(f, x, y, 10, 0);
    disk(f, x, y, 7, 255);
    for i in 14..20 {
        for (a, b) in [(x - i, y), (x + i, y), (x, y - i), (x, y + i)] {
            fill(f, Rect(a - 1, b - 1, 3, 3))
        }
    }
    for i in 10..14 {
        for a in [x - i, x + i] {
            for b in [y - i, y + i] {
                fill(f, Rect(a - 1, b - 1, 3, 3))
            }
        }
    }
}
pub(crate) fn paint(
    menu: &Menu,
    frame: &mut Frame,
    context: Option<(&Frame, &TextReader<'_>)>,
) -> io::Result<()> {
    sheet(frame, context.map(|(book, _)| book), menu.top())?;
    let sans = Labels::new(sinopia_fonts::SANS).map_err(io::Error::other)?;
    let serif = Labels::new(sinopia_fonts::SERIF).map_err(io::Error::other)?;
    if let Some((_, reader)) = context {
        let p = usize::from(reader.progress().book_permille.min(1000));
        let pct = if p == 1000 {
            100
        } else {
            ((p + 5) / 10).min(99)
        };
        sans.line(
            frame,
            22.,
            &format!("Chapter {} of {}  ·  {pct}%", menu.chapter + 1, menu.count),
            100..380,
            317,
            true,
        );
        let title = reader
            .chapter_label(menu.chapter)
            .unwrap_or_default()
            .trim();
        serif.line(
            frame,
            32.,
            if title.is_empty() { "Contents" } else { title },
            102..378,
            355,
            true,
        );
        for i in (24..456).step_by(5) {
            fill(frame, Rect(i, 392, 2, 5))
        }
        fill(frame, Rect(24, 392, 432 * p / 1000, 5));
    } else {
        serif.line(frame, 36., "Reading", 102..378, 340, true);
    }
    for i in 0..TARGETS {
        let Some((rect, action)) = menu.target(i) else {
            continue;
        };
        let Rect(x, y, w, h) = rect;
        let cx = x + w / 2;
        let cy = y + 34;
        outline(frame, rect);
        let label = match action {
            Action::Contents => {
                for row in [cy - 12, cy, cy + 12] {
                    fill(frame, Rect(cx - 17, row - 2, 5, 5));
                    fill(frame, Rect(cx - 6, row - 1, 24, 3));
                }
                "Contents"
            }
            Action::Marks => {
                fill(frame, Rect(cx - 13, cy - 17, 26, 3));
                for l in [cx - 13, cx + 10] {
                    fill(frame, Rect(l, cy - 17, 3, 34))
                }
                for n in 0..12 {
                    for l in [cx - n, cx + n] {
                        fill(frame, Rect(l - 1, cy + 6 + n * 3 / 4, 3, 3))
                    }
                }
                "Bookmarks"
            }
            Action::Typography => {
                serif.line(frame, 44., "Aa", x..x + w, cy, true);
                "Text"
            }
            Action::Light => {
                sun(frame, cx, cy);
                "Frontlight"
            }
            Action::Tools => {
                for col in [cx - 14, cx, cx + 14] {
                    disk(frame, col, cy, 4, 0)
                }
                "More"
            }
            Action::Stats => {
                for (dx, height) in [(0, 16), (13, 34), (26, 24)] {
                    outline(frame, Rect(cx - 17 + dx, cy + 17 - height, 9, height))
                }
                "Stats"
            }
            Action::Sync => {
                for (j, right) in [(cy - 9, true), (cy + 9, false)] {
                    fill(frame, Rect(cx - 16, j - 1, 32, 3));
                    arrow(frame, if right { cx + 11 } else { cx - 11 }, j, right)
                }
                "Sync"
            }
            Action::ReadingTime => "BookOrbit reading time",
            Action::Notes => "Notes & links",
            Action::JumpBack => "Jump back",
            Action::Library => "Library",
            Action::Sleep => "Sleep",
            Action::Close => "Resume",
            Action::Chapter(n) => {
                arrow(frame, cx, y + h / 2, n > menu.chapter);
                ""
            }
            _ => unreachable!(),
        };
        if !label.is_empty() {
            sans.line(
                frame,
                if i < 6 { 24. } else { 26. },
                label,
                x + 3..x + w - 3,
                if i < 6 { y + 81 } else { y + h / 2 },
                true,
            )
        }
        if action == Action::Close || i == menu.focus {
            invert(frame, rect);
        }
        if i == menu.focus {
            outline(frame, Rect(x - 4, y - 4, w + 8, h + 8));
        }
    }
    Ok(())
}
