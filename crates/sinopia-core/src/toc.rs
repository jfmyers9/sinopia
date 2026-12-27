//! Modal table of contents overlay. Uses the shared list geometry and touch
//! hit areas so every host can present the same chapter picker without a
//! backing buffer or full-book allocation.
use crate::{
    Frame, TextError, TextReader, View,
    controls::{Change, Command, draw_list},
    text::line_len,
    touch::{Direction, Gesture, list_row, list_unit},
};
use ab_glyph::{Font, FontRef, PxScaleFont, ScaleFont};
use alloc::{format, string::String, vec::Vec};
use core::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// Maximum chapter rows drawn on a single page (excluding the "Back" footer).
pub const MAX_CHAPTERS_PER_PAGE: usize = 8;

const MAX_LABEL_CHARS: usize = 96;

/// Outcome of dispatching a [`Command`] to an open [`TocOverlay`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TocAction {
    /// Input was consumed while open with no visible change.
    None,
    /// Focus or visible page changed; redraw the overlay.
    Redraw,
    /// Overlay dismissed without changing the reading position.
    Closed,
    /// User chose zero-based chapter `index`; overlay is now closed.
    Jump(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Empty,
    Chapters { selected: usize, count: usize },
}

/// Paginated, button- and touch-driven table of contents modal.
/// Holds only the focused chapter index and chapter count; chapter titles are
/// formatted on demand for the visible page only.
#[derive(Default, Debug)]
pub struct TocOverlay {
    state: Option<State>,
}

impl TocOverlay {
    pub fn is_open(&self) -> bool {
        self.state.is_some()
    }

    /// Currently focused zero-based chapter index, when open on a book with chapters.
    pub fn selected_chapter(&self) -> Option<usize> {
        match self.state {
            Some(State::Chapters { selected, .. }) => Some(selected),
            _ => None,
        }
    }

    /// Total number of chapters tracked by the open overlay (0 when closed or plain text).
    pub fn chapter_count(&self) -> usize {
        match self.state {
            Some(State::Chapters { count, .. }) => count,
            _ => 0,
        }
    }

    /// Number of chapter rows shown per page for the given panel geometry.
    /// Keeps `draw_list`'s layout unit at or above its minimum legible size
    /// while leaving room for the "Back" footer row.
    pub fn page_size(frame: &Frame) -> usize {
        let max_rows = (frame.height() / 6).saturating_sub(5) / 2;
        max_rows.saturating_sub(1).clamp(1, MAX_CHAPTERS_PER_PAGE)
    }

    /// Visible zero-based chapter range for the current page, if open with chapters.
    pub fn visible(&self, frame: &Frame) -> Option<Range<usize>> {
        let State::Chapters { selected, count } = self.state? else {
            return None;
        };
        let per_page = Self::page_size(frame);
        let start = (selected / per_page) * per_page;
        let end = start.saturating_add(per_page).min(count);
        Some(start..end)
    }

    /// One-based `(page, total_pages)` for the current geometry, if open with chapters.
    pub fn page_info(&self, frame: &Frame) -> Option<(usize, usize)> {
        let State::Chapters { selected, count } = self.state? else {
            return None;
        };
        let per_page = Self::page_size(frame);
        let page = selected / per_page + 1;
        let pages = count.div_ceil(per_page).max(1);
        Some((page, pages))
    }

    /// Open the overlay focused on the active chapter. Plain text opens an
    /// informational state that dismisses cleanly without moving. A second
    /// activation while already open is a no-op.
    pub fn open(&mut self, reader: &TextReader<'_>) -> Change {
        if self.is_open() {
            return Change::None;
        }
        self.open_entries(reader.chapter_count(), reader.chapter_index().unwrap_or(0))
    }

    /// Use the same focus, hit testing and paging rules for a publisher's
    /// destinations or the links and images within one chapter.
    pub fn open_entries(&mut self, count: usize, selected: usize) -> Change {
        if self.is_open() {
            return Change::None;
        }
        self.state = Some(if count == 0 {
            State::Empty
        } else {
            let selected = selected.min(count - 1);
            State::Chapters { selected, count }
        });
        Change::Opened
    }

    /// Dismiss the overlay without jumping.
    pub fn close(&mut self) -> Change {
        if self.state.take().is_some() {
            Change::Closed
        } else {
            Change::None
        }
    }

    /// Translate a touch gesture into a command for [`Self::command`].
    /// Returns `None` when closed or when a gesture inside the modal has no action.
    pub fn touch_command(&mut self, frame: &Frame, gesture: Gesture) -> Option<Command> {
        let state = self.state.as_mut()?;
        match gesture {
            Gesture::Swipe(Direction::Left | Direction::Up) => Some(Command::Right),
            Gesture::Swipe(Direction::Right | Direction::Down) => Some(Command::Left),
            Gesture::Hold(..) => None,
            Gesture::Tap(x, y) => {
                if usize::from(x) >= frame.width() || usize::from(y) >= frame.height() {
                    return None;
                }
                match state {
                    State::Empty => Some(Command::Back),
                    State::Chapters { selected, count } => {
                        let per_page = Self::page_size(frame);
                        let start = (*selected / per_page) * per_page;
                        let visible_len = start.saturating_add(per_page).min(*count) - start;
                        let total_rows = visible_len + 1;
                        if let Some(row) = list_row(frame, total_rows, x, y) {
                            if row < visible_len {
                                *selected = start + row;
                                return Some(Command::Select);
                            }
                            return Some(Command::Back);
                        }
                        let unit = list_unit(frame, total_rows);
                        if unit < 6 {
                            return Some(Command::Back);
                        }
                        let width = 16 * unit;
                        let height = (2 * total_rows + 4) * unit;
                        let left = (frame.width() - width) / 2;
                        let top = (frame.height() - height) / 2;
                        let inside = (left..left + width).contains(&usize::from(x))
                            && (top..top + height).contains(&usize::from(y));
                        (!inside).then_some(Command::Back)
                    }
                }
            }
        }
    }

    /// `None` lets the host forward the command to the reader. Every `Some`
    /// result consumes the command while the modal is open.
    pub fn command(&mut self, command: Command, frame: &Frame) -> Option<TocAction> {
        let state = self.state.as_mut()?;
        match state {
            State::Empty => match command {
                Command::Back | Command::Select => {
                    self.state = None;
                    Some(TocAction::Closed)
                }
                _ => Some(TocAction::None),
            },
            State::Chapters { selected, count } => {
                let per_page = Self::page_size(frame);
                let total = *count;
                let pages = total.div_ceil(per_page);
                let page = *selected / per_page;
                match command {
                    Command::Back => {
                        self.state = None;
                        Some(TocAction::Closed)
                    }
                    Command::Select => {
                        let target = *selected;
                        self.state = None;
                        Some(TocAction::Jump(target))
                    }
                    Command::Up => {
                        if *selected == 0 {
                            Some(TocAction::None)
                        } else {
                            *selected -= 1;
                            Some(TocAction::Redraw)
                        }
                    }
                    Command::Down => {
                        if *selected + 1 >= total {
                            Some(TocAction::None)
                        } else {
                            *selected += 1;
                            Some(TocAction::Redraw)
                        }
                    }
                    Command::Left => {
                        if page == 0 {
                            Some(TocAction::None)
                        } else {
                            *selected -= per_page;
                            Some(TocAction::Redraw)
                        }
                    }
                    Command::Right => {
                        if page + 1 >= pages {
                            Some(TocAction::None)
                        } else {
                            *selected = (*selected + per_page).min(total - 1);
                            Some(TocAction::Redraw)
                        }
                    }
                    Command::Menu | Command::Turn(_) => Some(TocAction::None),
                }
            }
        }
    }

    /// Draw the underlying page and centered chapter list into `frame`.
    /// Returns `Ok(false)` when closed so the host can draw its usual view.
    pub fn draw(
        &self,
        reader: &TextReader<'_>,
        frame: &mut Frame,
        ui_font: &[u8],
    ) -> Result<bool, TextError> {
        self.draw_entries(
            reader,
            frame,
            ui_font,
            "Contents",
            "No chapters available",
            |index| {
                (
                    reader.chapter_label(index),
                    reader.chapter_index() == Some(index),
                )
            },
        )
    }

    /// Borrow labels only for visible entries. The caller owns their
    /// destinations and decides when to resolve a selected fragment.
    pub fn draw_entries<'a>(
        &self,
        reader: &TextReader<'_>,
        frame: &mut Frame,
        ui_font: &[u8],
        heading: &str,
        empty: &str,
        row: impl Fn(usize) -> (Option<&'a str>, bool),
    ) -> Result<bool, TextError> {
        let Some(state) = self.state else {
            return Ok(false);
        };
        reader.render(frame);
        match state {
            State::Empty => {
                draw_list(frame, ui_font, heading, &[empty, "Back"], 1)?;
            }
            State::Chapters { selected, count } => {
                let per_page = Self::page_size(frame);
                let pages = count.div_ceil(per_page);
                let page = selected / per_page;
                let start = page * per_page;
                let end = start.saturating_add(per_page).min(count);
                let visible_len = end - start;
                let total_rows = visible_len + 1;
                let unit = list_unit(frame, total_rows);
                if unit < 6 {
                    return Err(TextError::PageTooSmall);
                }
                let face = FontRef::try_from_slice(ui_font).map_err(|_| TextError::InvalidFont)?;
                let row_font = face.into_scaled(unit as f32 * 1.25);
                let max_width = (12 * unit) as f32;

                let mut formatted = Vec::with_capacity(visible_len);
                for index in start..end {
                    let (label, active) = row(index);
                    let raw = format_chapter(index, label, active);
                    formatted.push(fit_label(&row_font, &raw, max_width));
                }
                let mut rows: Vec<&str> = Vec::with_capacity(total_rows);
                for label in &formatted {
                    rows.push(label.as_str());
                }
                rows.push("Back");

                let title = if pages > 1 {
                    format!("{heading}   {}/{pages}", page + 1)
                } else {
                    String::from(heading)
                };
                draw_list(frame, ui_font, &title, &rows, selected - start)?;
            }
        }
        Ok(true)
    }
}

fn format_chapter(index: usize, raw: Option<&str>, active: bool) -> String {
    let mut out = String::new();
    if active {
        out.push_str("• ");
    }
    let mut wrote = false;
    let mut space = false;
    let mut count = 0usize;
    if let Some(label) = raw {
        for ch in label.chars() {
            if ch.is_control() || ch == '\u{feff}' || ch.is_whitespace() {
                space = wrote;
                continue;
            }
            if count >= MAX_LABEL_CHARS {
                break;
            }
            if space {
                out.push(' ');
                space = false;
                count += 1;
                if count >= MAX_LABEL_CHARS {
                    break;
                }
            }
            out.push(ch);
            wrote = true;
            count += 1;
        }
    }
    if !wrote {
        let _ = core::fmt::write(&mut out, format_args!("Chapter {}", index + 1));
    }
    out
}

fn fit_label(font: &PxScaleFont<FontRef<'_>>, text: &str, max_width: f32) -> String {
    if line_len(font, text, max_width) == text.len() {
        return String::from(text);
    }
    let ellipsis_w = font.h_advance(font.glyph_id('…'));
    let budget = (max_width - ellipsis_w).max(0.0);
    let mut end = 0;
    let mut width = 0.0;
    let mut prev = None;
    for (at, cluster) in text.grapheme_indices(true) {
        for ch in cluster.chars() {
            let id = font.glyph_id(ch);
            if let Some(p) = prev {
                width += font.kern(p, id);
            }
            width += font.h_advance(id);
            prev = Some(id);
        }
        if width > budget {
            break;
        }
        end = at + cluster.len();
    }
    let mut out = String::from(text[..end].trim_end());
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Epub, EpubError, EpubLimits, Input, PixelFormat, Publication, ReadingPosition, TextStyle,
        controls::ReaderScreen,
    };
    use alloc::{rc::Rc, vec};

    const FONT: &[u8] = include_bytes!("../tests/fixtures/LiberationSerif-Regular.ttf");
    const SAMPLE: &[u8] = include_bytes!("../tests/fixtures/the-tide-clock.epub");

    fn row_center(frame: &Frame, total_rows: usize, row: usize) -> (u16, u16) {
        let unit = list_unit(frame, total_rows);
        let first = (frame.height() - (2 * total_rows + 4) * unit) / 2 + 3 * unit;
        let x = (frame.width() / 2) as u16;
        let y = (first + row * 2 * unit + unit) as u16;
        (x, y)
    }

    #[test]
    fn chapter_accessors_and_jump_to_chapter_work_for_streamed_and_eager_epubs() {
        let frame = Frame::new(480, 800, 384_000).unwrap();
        let plain = TextReader::new("Plain text book", FONT, &frame, TextStyle::new(24)).unwrap();
        assert_eq!(plain.chapter_count(), 0);
        assert_eq!(plain.chapter_label(0), None);
        let mut plain_screen = ReaderScreen::new(plain, FONT, 24);
        assert_eq!(plain_screen.jump_to_chapter(0), Err(EpubError::Chapter));

        let expected = ["The Harbour Bell", "The Green Buoy", "The Other Key"];

        // Streamed publication
        let book = Rc::new(Publication::open(SAMPLE).unwrap());
        let reader =
            TextReader::from_publication(book, 0, FONT, &frame, TextStyle::new(24)).unwrap();
        assert_eq!(reader.chapter_count(), 3);
        for (i, title) in expected.iter().enumerate() {
            assert_eq!(reader.chapter_label(i), Some(*title));
        }
        assert_eq!(reader.chapter_label(3), None);

        let mut screen = ReaderScreen::new(reader, FONT, 24);
        let start = screen.anchor();
        // Already on page 1 of chapter 0: no-op preserves anchor.
        assert_eq!(screen.jump_to_chapter(0), Ok(false));
        assert_eq!(screen.anchor(), start);
        // Out of range: error preserves anchor.
        assert_eq!(screen.jump_to_chapter(3), Err(EpubError::Chapter));
        assert_eq!(screen.anchor(), start);
        // Jump to chapter 2 updates anchor.
        assert_eq!(screen.jump_to_chapter(2), Ok(true));
        assert_eq!(screen.reader().chapter_index(), Some(2));
        assert_eq!(
            screen.anchor(),
            ReadingPosition {
                chapter: Some(2),
                byte_offset: 0
            }
        );
        assert_eq!(screen.reader().chapter_title(), Some("The Other Key"));
        // Jump back to chapter 1, advance a page, then jump to chapter 1 returns to page 1.
        assert_eq!(screen.jump_to_chapter(1), Ok(true));
        assert_eq!(screen.handle(Command::Right, &frame), Ok(Change::Turned));
        assert_ne!(screen.anchor().byte_offset, 0);
        assert_eq!(screen.jump_to_chapter(1), Ok(true));
        assert_eq!(
            screen.anchor(),
            ReadingPosition {
                chapter: Some(1),
                byte_offset: 0
            }
        );

        // Eager Epub
        let eager = Rc::new(Epub::load(SAMPLE).unwrap());
        let eager_reader = TextReader::from_epub(eager, FONT, &frame, TextStyle::new(24)).unwrap();
        assert_eq!(eager_reader.chapter_count(), 3);
        for (i, title) in expected.iter().enumerate() {
            assert_eq!(eager_reader.chapter_label(i), Some(*title));
        }
        let mut eager_screen = ReaderScreen::new(eager_reader, FONT, 24);
        assert_eq!(eager_screen.jump_to_chapter(0), Ok(false));
        assert_eq!(eager_screen.jump_to_chapter(2), Ok(true));
        assert_eq!(eager_screen.reader().chapter_index(), Some(2));
        assert_eq!(
            eager_screen.anchor(),
            ReadingPosition {
                chapter: Some(2),
                byte_offset: 0,
            }
        );
        assert_eq!(eager_screen.jump_to_chapter(3), Err(EpubError::Chapter));
    }

    #[test]
    fn failed_jump_preserves_reader_page_and_anchor() {
        let limits = EpubLimits {
            chapter_bytes: 900,
            ..EpubLimits::default()
        };
        let book = Rc::new(Publication::with_limits(SAMPLE, limits).unwrap());
        let frame = Frame::new(480, 800, 384_000).unwrap();
        let reader =
            TextReader::from_publication(book, 0, FONT, &frame, TextStyle::new(24)).unwrap();
        let mut screen = ReaderScreen::new(reader, FONT, 24);
        let before = screen.anchor();
        let page_text = String::from(screen.reader().page_text());
        assert_eq!(screen.jump_to_chapter(1), Err(EpubError::Limit));
        assert_eq!(screen.anchor(), before);
        assert_eq!(screen.reader().page_text(), page_text);
    }

    #[test]
    fn toc_overlay_navigates_draws_and_handles_touch_across_geometries() {
        let book = Rc::new(Publication::open(SAMPLE).unwrap());
        for (w, h, format, budget) in [
            (480, 800, PixelFormat::Mono1, 48_000),
            (800, 480, PixelFormat::Mono1, 48_000),
            (480, 800, PixelFormat::Gray8, 384_000),
        ] {
            let mut frame = Frame::with_format(w, h, format, budget).unwrap();
            let reader =
                TextReader::from_publication(book.clone(), 1, FONT, &frame, TextStyle::new(24))
                    .unwrap();
            let mut toc = TocOverlay::default();
            assert!(!toc.is_open());
            assert_eq!(toc.command(Command::Down, &frame), None);
            assert_eq!(toc.draw(&reader, &mut frame, FONT), Ok(false));

            reader.render(&mut frame);
            let page = frame.pixels().to_vec();

            assert_eq!(toc.open(&reader), Change::Opened);
            assert_eq!(toc.open(&reader), Change::None);
            assert_eq!(toc.selected_chapter(), Some(1));
            assert_eq!(toc.chapter_count(), 3);
            assert_eq!(toc.page_info(&frame), Some((1, 1)));
            assert_eq!(toc.draw(&reader, &mut frame, FONT), Ok(true));
            let opened = frame.pixels().to_vec();
            assert_ne!(opened, page);

            // Single-page book: Left/Right/Turn/Menu are no-ops.
            assert_eq!(toc.command(Command::Left, &frame), Some(TocAction::None));
            assert_eq!(toc.command(Command::Right, &frame), Some(TocAction::None));
            assert_eq!(toc.command(Command::Menu, &frame), Some(TocAction::None));
            assert_eq!(
                toc.command(Command::Turn(Input::Next), &frame),
                Some(TocAction::None)
            );

            // Up/Down move focus and redraw.
            assert_eq!(toc.command(Command::Up, &frame), Some(TocAction::Redraw));
            assert_eq!(toc.selected_chapter(), Some(0));
            assert_eq!(toc.command(Command::Up, &frame), Some(TocAction::None));
            assert_eq!(toc.draw(&reader, &mut frame, FONT), Ok(true));
            assert_ne!(frame.pixels(), opened);

            assert_eq!(toc.command(Command::Down, &frame), Some(TocAction::Redraw));
            assert_eq!(toc.command(Command::Down, &frame), Some(TocAction::Redraw));
            assert_eq!(toc.selected_chapter(), Some(2));
            assert_eq!(toc.command(Command::Down, &frame), Some(TocAction::None));

            // Select returns Jump(2) and closes.
            assert_eq!(
                toc.command(Command::Select, &frame),
                Some(TocAction::Jump(2))
            );
            assert!(!toc.is_open());

            // Touch: tap row 0 selects and jumps.
            assert_eq!(toc.open(&reader), Change::Opened);
            let (rx, ry) = row_center(&frame, 4, 0);
            let cmd = toc.touch_command(&frame, Gesture::Tap(rx, ry)).unwrap();
            assert_eq!(cmd, Command::Select);
            assert_eq!(toc.command(cmd, &frame), Some(TocAction::Jump(0)));
            assert!(!toc.is_open());

            // Touch: tap "Back" footer row closes.
            assert_eq!(toc.open(&reader), Change::Opened);
            let (bx, by) = row_center(&frame, 4, 3);
            assert_eq!(
                toc.touch_command(&frame, Gesture::Tap(bx, by)),
                Some(Command::Back)
            );
            assert_eq!(toc.command(Command::Back, &frame), Some(TocAction::Closed));

            // Touch: tap outside box closes.
            assert_eq!(toc.open(&reader), Change::Opened);
            assert_eq!(
                toc.touch_command(&frame, Gesture::Tap(2, 2)),
                Some(Command::Back)
            );
            assert_eq!(toc.close(), Change::Closed);
            assert_eq!(toc.close(), Change::None);
        }
    }

    #[test]
    fn toc_overlay_handles_plain_text_gracefully() {
        let mut frame = Frame::new(480, 800, 384_000).unwrap();
        let reader =
            TextReader::new("Just plain prose.", FONT, &frame, TextStyle::new(24)).unwrap();
        let mut toc = TocOverlay::default();
        assert_eq!(toc.open(&reader), Change::Opened);
        assert!(toc.is_open());
        assert_eq!(toc.chapter_count(), 0);
        assert_eq!(toc.selected_chapter(), None);
        assert_eq!(toc.page_info(&frame), None);
        assert_eq!(toc.draw(&reader, &mut frame, FONT), Ok(true));
        assert_eq!(toc.command(Command::Down, &frame), Some(TocAction::None));
        assert_eq!(toc.command(Command::Right, &frame), Some(TocAction::None));
        assert_eq!(
            toc.command(Command::Select, &frame),
            Some(TocAction::Closed)
        );
        assert!(!toc.is_open());

        assert_eq!(toc.open(&reader), Change::Opened);
        assert_eq!(
            toc.touch_command(&frame, Gesture::Tap(100, 100)),
            Some(Command::Back)
        );
        assert_eq!(toc.command(Command::Back, &frame), Some(TocAction::Closed));
    }

    #[test]
    fn multipage_toc_pages_via_arrows_and_swipes_and_adapts_to_resize() {
        let large = Frame::new(480, 800, 384_000).unwrap();
        let compact = Frame::new(144, 120, 144 * 120).unwrap();
        assert_eq!(TocOverlay::page_size(&large), MAX_CHAPTERS_PER_PAGE);
        assert_eq!(TocOverlay::page_size(&compact), 6);

        // Simulate a 20-chapter book state directly to test pagination logic thoroughly.
        let mut toc = TocOverlay {
            state: Some(State::Chapters {
                selected: 0,
                count: 20,
            }),
        };
        assert_eq!(toc.page_info(&large), Some((1, 3)));
        assert_eq!(toc.visible(&large), Some(0..8));

        // Left on first page is a no-op.
        assert_eq!(toc.command(Command::Left, &large), Some(TocAction::None));
        // Move to row 3, then Right pages to 11 (page 2, row 3).
        for _ in 0..3 {
            assert_eq!(toc.command(Command::Down, &large), Some(TocAction::Redraw));
        }
        assert_eq!(toc.selected_chapter(), Some(3));
        assert_eq!(toc.command(Command::Right, &large), Some(TocAction::Redraw));
        assert_eq!(toc.selected_chapter(), Some(11));
        assert_eq!(toc.page_info(&large), Some((2, 3)));
        assert_eq!(toc.visible(&large), Some(8..16));

        // Swipe Left maps to Command::Right -> page 3 (clamped to 19).
        let next_page = toc
            .touch_command(&large, Gesture::Swipe(Direction::Left))
            .unwrap();
        assert_eq!(next_page, Command::Right);
        assert_eq!(toc.command(next_page, &large), Some(TocAction::Redraw));
        assert_eq!(toc.selected_chapter(), Some(19));
        assert_eq!(toc.page_info(&large), Some((3, 3)));
        assert_eq!(toc.visible(&large), Some(16..20));
        assert_eq!(toc.command(Command::Right, &large), Some(TocAction::None));

        // Resize to compact frame keeps selected = 19 intact and recomputes page!
        assert_eq!(toc.page_info(&compact), Some((4, 4)));
        assert_eq!(toc.visible(&compact), Some(18..20));

        // Swipe Down maps to Command::Left -> previous page.
        let prev_page = toc
            .touch_command(&large, Gesture::Swipe(Direction::Down))
            .unwrap();
        assert_eq!(prev_page, Command::Left);
        assert_eq!(toc.command(prev_page, &large), Some(TocAction::Redraw));
        assert_eq!(toc.selected_chapter(), Some(11));

        // Up across page boundary moves from 8 -> 7.
        for _ in 0..3 {
            assert_eq!(toc.command(Command::Up, &large), Some(TocAction::Redraw));
        }
        assert_eq!(toc.selected_chapter(), Some(8));
        assert_eq!(toc.command(Command::Up, &large), Some(TocAction::Redraw));
        assert_eq!(toc.selected_chapter(), Some(7));
        assert_eq!(toc.page_info(&large), Some((1, 3)));
    }

    #[test]
    fn long_and_control_chapter_labels_sanitize_and_truncate_on_grapheme_boundaries() {
        assert_eq!(format_chapter(0, Some("  \t\n "), false), "Chapter 1");
        assert_eq!(format_chapter(2, None, true), "• Chapter 3");
        assert_eq!(
            format_chapter(0, Some("  Part\n\t One\x07  "), true),
            "• Part One"
        );
        let huge = "Cafe\u{301} ".repeat(200);
        let formatted = format_chapter(0, Some(&huge), false);
        assert!(formatted.chars().count() <= MAX_LABEL_CHARS);

        let face = FontRef::try_from_slice(FONT).unwrap();
        let font = face.into_scaled(30.0);
        let fitted = fit_label(&font, &formatted, 240.0);
        assert!(fitted.ends_with('…'));
        assert!(!fitted.contains("\u{301}…") || fitted.ends_with("e\u{301}…"));
        assert_eq!(line_len(&font, &fitted, 240.0), fitted.len());
        let _ = vec![fitted];
    }
}
