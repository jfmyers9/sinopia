//! The X4 portrait surface. Drawing and hit testing share logical pixels.
//! Other sizes retain the scalable panel and its compact hints.
use super::{
    Command, Font, FontRef, Frame, Kind, Panel, PxScaleFont, ScaleFont, TextError, draw_line,
    line_len,
};
use core::ops::Range;

type Face<'a> = PxScaleFont<FontRef<'a>>;

pub(super) fn matches(frame: &Frame) -> bool {
    (frame.width(), frame.height()) == (480, 800)
}

#[derive(Clone, Copy)]
pub(super) struct Rect {
    x: usize,
    y: usize,
    pub(super) width: usize,
    pub(super) height: usize,
}

impl Rect {
    const fn new(x: usize, y: usize, width: usize, height: usize) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub(super) fn contains(self, x: u16, y: u16) -> bool {
        (self.x..self.x + self.width).contains(&usize::from(x))
            && (self.y..self.y + self.height).contains(&usize::from(y))
    }

    fn box_outline(self, frame: &mut Frame) {
        for y in 0..self.height {
            for x in 0..self.width {
                let edge = x < 2 || y < 2 || x + 2 >= self.width || y + 2 >= self.height;
                frame.set_gray(self.x + x, self.y + y, if edge { 0 } else { 255 });
            }
        }
    }

    // Cut long headwords only on a grapheme boundary. Never allocate or
    // measure the remainder of a page-sized word just to center its label.
    fn label(self, frame: &mut Frame, font: &Face<'_>, label: &str) {
        let width = self.width - 12;
        let truncated = line_len(font, label, width as f32) < label.len();
        let ellipsis = if truncated {
            (font.h_advance(font.glyph_id('…')) as usize)
                .saturating_add(2)
                .min(width)
        } else {
            0
        };
        let available = width.saturating_sub(ellipsis);
        let text = if truncated {
            &label[..line_len(font, label, available as f32)]
        } else {
            label
        };
        let advance = text
            .chars()
            .map(|c| font.h_advance(font.glyph_id(c)))
            .sum::<f32>() as usize;
        let x = self.x + 6 + available.saturating_sub(advance) / 2;
        let baseline = self.y as f32 + (self.height as f32 - font.height()) / 2.0 + font.ascent();
        let end = self.x + self.width - 6;
        draw_line(frame, font, x, baseline, text, Some(end - ellipsis));
        if truncated {
            draw_line(frame, font, end - ellipsis, baseline, "…", Some(end));
        }
    }

    fn button(self, frame: &mut Frame, font: &Face<'_>, label: &str, primary: bool) {
        self.box_outline(frame);
        self.label(frame, font, label);
        if primary {
            for y in self.y + 2..self.y + self.height - 2 {
                for x in self.x + 2..self.x + self.width - 2 {
                    frame.set_gray(x, y, 255 - frame.gray_at(x, y));
                }
            }
        }
    }
}

// Fit inside the smallest two-row source/validation dialog. Those dialogs
// paint over a pending held selection in the same frame.
const PICKER: Rect = Rect::new(44, 300, 392, 200);
const PREVIOUS: Rect = Rect::new(64, 375, 170, 48);
const NEXT: Rect = Rect::new(246, 375, 170, 48);
const CANCEL: Rect = Rect::new(64, 432, 170, 48);
const LOOKUP: Rect = Rect::new(246, 432, 170, 48);

pub(super) fn picker_contains(x: u16, y: u16) -> bool {
    PICKER.contains(x, y)
}

pub(super) fn picker_command(x: u16, y: u16) -> Option<Command> {
    [
        (PREVIOUS, Command::Up),
        (NEXT, Command::Down),
        (CANCEL, Command::Back),
        (LOOKUP, Command::Select),
    ]
    .into_iter()
    .find_map(|(area, cmd)| area.contains(x, y).then_some(cmd))
}

pub(super) fn picker(
    frame: &mut Frame,
    ui_font: &[u8],
    word: super::Word<'_>,
) -> Result<(), TextError> {
    let font = FontRef::try_from_slice(ui_font)
        .map_err(|_| TextError::InvalidFont)?
        .into_scaled(38.0);
    // Separate the border from the text underneath it.
    for y in PICKER.y..PICKER.y + PICKER.height {
        for x in PICKER.x..PICKER.x + PICKER.width {
            frame.set_gray(x, y, 255);
        }
    }
    Rect::new(52, 308, 376, 184).box_outline(frame);
    Rect::new(64, 313, 352, 56).label(frame, &font, word.text);
    let font = font.with_scale(26.0);
    let (previous, next) = (word.previous, word.next);
    if previous {
        PREVIOUS.button(frame, &font, "Previous word", false);
    } else if next {
        PREVIOUS.label(frame, &font, "First word");
    }
    if next {
        NEXT.button(frame, &font, "Next word", false);
    } else if previous {
        NEXT.label(frame, &font, "Last word");
    } else {
        Rect::new(64, 375, 352, 48).label(frame, &font, "Only word on this page");
    }
    CANCEL.button(frame, &font, "Back to book", false);
    LOOKUP.button(frame, &font, "Look up", true);
    Ok(())
}

// Leave the passage in view. Layout and input both use the final line
// of the selected word, including when that word wraps across lines.
pub(super) struct Summary {
    y: usize,
    kind: Kind,
    highlights: bool,
}

impl Summary {
    const HEIGHT: usize = 352;
    pub(super) fn new(
        reader: &crate::TextReader<'_>,
        word: &Range<usize>,
        kind: Kind,
        highlights: bool,
    ) -> Self {
        let bottom = reader
            .page_line_bottom(word.end.saturating_sub(1))
            .unwrap_or(0);
        Self {
            y: if bottom + 10 > 800 - Self::HEIGHT {
                0
            } else {
                800 - Self::HEIGHT
            },
            kind,
            highlights: highlights && kind == Kind::Entry,
        }
    }
    pub(super) fn source(&self) -> Rect {
        Rect::new(20, self.y + 17, 133, 52)
    }
    fn close(&self) -> Rect {
        Rect::new(390, self.y + 12, 68, 64)
    }
    fn left(&self) -> Rect {
        Rect::new(
            20,
            self.y + 266,
            if self.highlights { 144 } else { 212 },
            66,
        )
    }
    pub(super) fn highlight(&self) -> Rect {
        Rect::new(172, self.y + 266, 136, 66)
    }
    fn right(&self) -> Rect {
        if self.highlights {
            Rect::new(316, self.y + 266, 144, 66)
        } else {
            Rect::new(248, self.y + 266, 212, 66)
        }
    }
    pub(super) fn command(&self, x: u16, y: u16) -> Option<Command> {
        if !(self.y..self.y + Self::HEIGHT).contains(&usize::from(y)) || self.close().contains(x, y)
        {
            return Some(Command::Back);
        }
        if self.left().contains(x, y) {
            return Some(if self.kind == Kind::Setup {
                Command::Back
            } else {
                Command::Select
            });
        }
        if self.right().contains(x, y) {
            return Some(if self.kind == Kind::Miss {
                Command::Back
            } else {
                Command::Down
            });
        }
        None
    }
    pub(super) fn draw(
        &self,
        frame: &mut Frame,
        panel: &mut Panel<'_>,
        word: &str,
        body: &str,
        source: Option<u8>,
    ) {
        for y in self.y..self.y + Self::HEIGHT {
            let border = if self.y == 0 {
                y + 3 >= Self::HEIGHT
            } else {
                y < self.y + 3
            };
            for x in 0..480 {
                frame.set_gray(x, y, if border { 0 } else { 255 })
            }
        }
        let title = panel.font.clone().with_scale(42.);
        if let Some(slot) = source {
            self.source().button(
                frame,
                &title.clone().with_scale(22.),
                &alloc::format!("Dict. {}  ›", slot + 1),
                false,
            );
            Rect::new(157, self.y + 12, 230, 64).label(frame, &title.clone().with_scale(38.), word);
        } else {
            Rect::new(14, self.y + 12, 366, 64).label(frame, &title, word);
        }
        let close = self.close();
        for i in 0..23 {
            for d in 0..3 {
                for x in [close.x + 22 + i, close.x + 44 - i] {
                    frame.set_gray(x + d, close.y + 21 + i, 0);
                }
            }
        }
        for x in 20..460 {
            frame.set_gray(x, self.y + 82, 0)
        }
        // Detailed setup instructions stay accessible without crowding the book.
        let body = if self.kind != Kind::Entry {
            body.split_once("\n\n").map_or(body, |p| p.0)
        } else {
            body
        };
        panel.text_width = 432;
        for (i, line) in panel
            .lines(body.trim_start())
            .take(160 / panel.step)
            .enumerate()
        {
            draw_line(
                frame,
                &panel.font,
                24,
                (self.y + 94 + i * panel.step) as f32 + panel.font.ascent(),
                line,
                Some(456),
            );
        }
        let (left, right) = match self.kind {
            Kind::Setup => ("Back to book", "Details"),
            Kind::Miss => ("Change word", "Back to book"),
            Kind::Entry => ("Change word", "Full entry  ›"),
        };
        let button = title.with_scale(if self.highlights { 24. } else { 28. });
        if self.highlights {
            self.highlight().button(frame, &button, "Highlight", false)
        }
        self.left().button(frame, &button, left, false);
        self.right().button(frame, &button, right, true);
    }
}

pub(super) struct Actions {
    pub(super) setup: bool,
    pub(super) highlight: bool,
    pub(super) source: Option<u8>,
}
pub(super) const HIGHLIGHT: Rect = Rect::new(172, 724, 136, 60);
pub(super) const SOURCE: Rect = Rect::new(166, 8, 174, 44);
pub(super) const RETURN: Rect = Rect::new(20, 8, 140, 44);
pub(super) const BODY: Rect = Rect::new(80, 128, 320, 580);
const UP: Rect = Rect::new(12, 372, 48, 64);
const DOWN: Rect = Rect::new(420, 372, 48, 64);
const CHANGE: Rect = Rect::new(20, 724, 212, 60);
const BACK: Rect = Rect::new(248, 724, 212, 60);
const DISMISS: Rect = Rect::new(20, 724, 440, 60);

fn footer(highlight: bool) -> (Rect, Rect) {
    if highlight {
        (Rect::new(20, 724, 144, 60), Rect::new(316, 724, 144, 60))
    } else {
        (CHANGE, BACK)
    }
}
pub(super) fn definition_command(
    x: u16,
    y: u16,
    has_word: bool,
    highlight: bool,
) -> Option<Command> {
    let (change, back) = footer(highlight);
    if has_word && change.contains(x, y) {
        return Some(Command::Select);
    }
    if back.contains(x, y) || (!has_word && DISMISS.contains(x, y)) {
        return Some(Command::Back);
    }
    if UP.contains(x, y) {
        return Some(Command::Up);
    }
    if DOWN.contains(x, y) {
        return Some(Command::Down);
    }
    if !(40..440).contains(&x) || !(120..784).contains(&y) {
        return Some(Command::Back);
    }
    if y >= 720 {
        return None;
    }
    Some(match x {
        ..160 => Command::Up,
        320.. => Command::Down,
        _ => Command::Back,
    })
}

pub(super) fn definition(
    frame: &mut Frame,
    panel: Panel<'_>,
    word: Option<&str>,
    body: &str,
    first: usize,
    actions: Actions,
) {
    let Actions {
        setup,
        highlight,
        source,
    } = actions;
    frame.clear();
    let below = {
        let mut lines = panel.lines(body);
        for (row, line) in lines.by_ref().take(panel.rows).enumerate() {
            draw_line(
                frame,
                &panel.font,
                BODY.x,
                (BODY.y + row * panel.step) as f32 + panel.font.ascent(),
                line,
                Some(BODY.x + BODY.width),
            );
        }
        lines.next().is_some()
    };
    let above = first != 0;
    // Reuse one parsed font for every label on the constrained reader.
    let small = panel.font.with_scale(23.0);
    if word.is_some() {
        RETURN.button(frame, &small, "‹  Back", false)
    } else {
        draw_line(
            frame,
            &small,
            24,
            17.0 + small.ascent(),
            "Word lookup",
            Some(220),
        );
    }
    if let Some(slot) = source.filter(|_| word.is_some()) {
        SOURCE.button(
            frame,
            &small,
            &alloc::format!("Dictionary {}  ›", slot + 1),
            false,
        );
        if above || below {
            Rect::new(340, 8, 136, 42).label(
                frame,
                &small,
                &alloc::format!("Page {}", first / panel.rows + 1),
            );
        }
    } else if above || below {
        let state = if below { "More" } else { "End" };
        let page = alloc::format!("Page {}  ·  {state}", first / panel.rows + 1);
        Rect::new(260, 8, 212, 42).label(frame, &small, &page);
    }
    let title = small.with_scale(42.0);
    Rect::new(18, 48, 444, 60).label(
        frame,
        &title,
        word.unwrap_or(if setup {
            "Dictionary unavailable"
        } else {
            "Dictionary"
        }),
    );
    for x in 20..460 {
        frame.set_gray(x, 112, 0);
        frame.set_gray(x, 113, 0);
    }
    let arrow = title.with_scale(36.0);
    if above {
        UP.button(frame, &arrow, "↑", false);
    }
    if below {
        DOWN.button(frame, &arrow, "↓", false);
    }
    let button = arrow.with_scale(if highlight { 24. } else { 28. });
    if word.is_some() && !setup {
        let (change, back) = footer(highlight);
        if highlight {
            HIGHLIGHT.button(frame, &button, "Highlight", true)
        }
        change.button(frame, &button, "Change word", !highlight);
        back.button(frame, &button, "Back to book", false);
    } else {
        DISMISS.button(frame, &button, "Back to book", true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        PixelFormat, TextReader, TextStyle,
        controls::Change,
        dictionary::{DictionaryOverlay, State},
        touch::Gesture::{Hold, Tap},
    };

    const FONT: &[u8] = include_bytes!("../../tests/fixtures/LiberationSerif-Regular.ttf");

    #[test]
    fn picker_buttons_cover_text_hits_and_keep_the_unicode_word_on_a_miss() {
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let source = "One Cafe\u{301} three\n".repeat(22);
        let reader = TextReader::new(source.as_str(), FONT, &frame, TextStyle::new(24)).unwrap();
        let anchor = reader.position();
        let mut overlay = DictionaryOverlay::default();
        overlay.open(&reader);
        let tap = |overlay: &mut DictionaryOverlay, x, y| {
            overlay.touch_command(&reader, &frame, Tap(x, y))
        };
        // This point is on a real word behind the card. Neither its title
        // nor a long press on a button can accidentally submit a lookup.
        assert!(reader.page_byte_at(53, 342).is_some());
        assert_eq!(tap(&mut overlay, 53, 342), None);
        // A native picker leaves the same word exposed on a fixed panel.
        let mut native = DictionaryOverlay::default();
        native.open(&reader);
        assert_eq!(
            native.select_word_at(&reader, 53, 342),
            Some(Command::Select)
        );
        assert_eq!(native.select_word_at(&reader, 1, 1), None);
        assert_eq!(overlay.touch_command(&reader, &frame, Hold(330, 450)), None);
        assert_eq!(tap(&mut overlay, 330, 400), Some(Command::Down));
        assert_eq!(
            overlay.command(Command::Down, &reader, &frame, FONT, |_| unreachable!()),
            Some(Change::Redraw)
        );
        assert_eq!(overlay.selected_word(&reader), Some("Cafe\u{301}"));
        assert_eq!(tap(&mut overlay, 140, 400), Some(Command::Up));
        assert_eq!(tap(&mut overlay, 330, 450), Some(Command::Select));
        overlay.draw(&reader, &mut frame, FONT).unwrap();
        let picker = frame.pixels().to_vec();
        for reply in [None, Some("  \n".into())] {
            overlay.lookup_selected(&reader, |word| {
                assert_eq!(word, "Cafe\u{301}");
                Ok(reply)
            });
            assert!(
                matches!(&overlay.state, Some(State::Definition { body, .. }) if body.starts_with("No definition found."))
            );
            overlay.draw(&reader, &mut frame, FONT).unwrap();
            assert!(frame.pixels() != picker);
            assert_eq!(
                overlay.touch_command(&reader, &frame, Tap(120, 740)),
                Some(Command::Select)
            );
            overlay.command(Command::Select, &reader, &frame, FONT, |_| unreachable!());
            overlay.draw(&reader, &mut frame, FONT).unwrap();
            assert!(frame.pixels() == picker);
        }
        assert_eq!(
            overlay.touch_command(&reader, &frame, Tap(140, 450)),
            Some(Command::Back)
        );
        assert_eq!(
            overlay.command(Command::Back, &reader, &frame, FONT, |_| unreachable!()),
            Some(Change::Closed)
        );
        assert_eq!(reader.position(), anchor);
    }

    #[test]
    fn scroll_controls_follow_only_available_pages_and_round_trip_exactly() {
        for (format, size) in [(PixelFormat::Mono1, 24), (PixelFormat::Gray8, 48)] {
            let mut frame = Frame::with_format(480, 800, format, usize::MAX).unwrap();
            let reader = TextReader::new("A longword", FONT, &frame, TextStyle::new(size)).unwrap();
            let mut overlay = DictionaryOverlay::default();
            overlay.open(&reader);
            let rows = Panel::new(&frame, FONT, size).unwrap().rows;
            overlay.lookup_selected(&reader, |_| Ok(Some("Line\n".repeat(2 * rows + 1))));
            assert_eq!(
                overlay.touch_command(&reader, &frame, Tap(350, 750)),
                Some(Command::Down)
            );
            assert_eq!(
                overlay.command(Command::Down, &reader, &frame, FONT, |_| unreachable!()),
                Some(Change::Redraw)
            );
            let mut first = None;
            for (page, x, change) in [
                (0, 445, Change::Redraw),
                (1, 445, Change::Redraw),
                (2, 445, Change::None),
                (2, 36, Change::Redraw),
                (1, 36, Change::Redraw),
                (0, 36, Change::Redraw),
            ] {
                overlay.draw(&reader, &mut frame, FONT).unwrap();
                assert_eq!(frame.gray_at(12, 372) == 0, page > 0);
                assert_eq!(frame.gray_at(420, 372) == 0, page < 2);
                assert!(
                    matches!(&overlay.state, Some(State::Definition {pages, ..}) if pages.first_line == page * rows)
                );
                if page == 0 {
                    assert!(frame.pixels() == first.get_or_insert_with(|| frame.pixels().to_vec()));
                }
                let cmd = overlay.touch_command(&reader, &frame, Tap(x, 400)).unwrap();
                assert_eq!(
                    overlay.command(cmd, &reader, &frame, FONT, |_| unreachable!()),
                    Some(change)
                );
            }
            assert_eq!(overlay.touch_command(&reader, &frame, Tap(240, 750)), None);
            assert_eq!(
                overlay.command(Command::Down, &reader, &frame, FONT, |_| unreachable!()),
                Some(Change::Redraw)
            );
            assert_eq!(overlay.touch_command(&reader, &frame, Hold(350, 750)), None);
            assert_eq!(
                overlay.touch_command(&reader, &frame, Tap(350, 750)),
                Some(Command::Back)
            );
        }
    }

    #[test]
    fn a_shortened_heading_never_truncates_the_query_or_changes_word_boundaries() {
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let word = "Cafe\u{301}".repeat(30);
        let reader = TextReader::new(word.as_str(), FONT, &frame, TextStyle::new(24)).unwrap();
        let mut overlay = DictionaryOverlay::default();
        assert_eq!(overlay.open_at(&reader, 42, 45), Change::Opened);
        overlay.draw(&reader, &mut frame, FONT).unwrap();
        for command in [Command::Up, Command::Down] {
            assert_eq!(
                overlay.command(command, &reader, &frame, FONT, |_| unreachable!()),
                Some(Change::None)
            );
        }
        assert_eq!(
            overlay.lookup_selected(&reader, |query| {
                assert_eq!(query, word);
                Ok(None)
            }),
            Change::Redraw
        );
        overlay.draw(&reader, &mut frame, FONT).unwrap();
        assert_eq!(overlay.selected_range(&reader), Some(0..word.len()));
        assert!((462..524).all(|y| (458..480).all(|x| frame.gray_at(x, y) == 255)));
    }

    #[test]
    fn definition_flips_above_low_words_and_does_not_requery_or_move_the_page() {
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
        let source = "Word.\n".repeat(28);
        let reader = TextReader::new(source.as_str(), FONT, &frame, TextStyle::new(24)).unwrap();
        let anchor = reader.position();
        let pixels = frame.pixels().as_ptr();
        for (y, offset) in [(46, 448), (576, 0)] {
            let mut overlay = DictionaryOverlay::default();
            let hit = (y..y + 35)
                .find(|&n| reader.page_byte_at(36, n).is_some())
                .unwrap();
            assert_eq!(overlay.open_at(&reader, 36, hit), Change::Opened);
            let selected = overlay.selected_range(&reader);
            reader.render_selection(&mut frame, selected.clone());
            let stride = frame.stride();
            let rows = (usize::from(hit) - 10) * stride..(usize::from(hit) + 25) * stride;
            let ink = frame.pixels()[rows.clone()].to_vec();
            overlay.lookup_selected(&reader, |_| {
                Ok(Some("First meaning.\nSecond meaning.".into()))
            });
            overlay.draw(&reader, &mut frame, FONT).unwrap();
            assert_eq!(frame.pixels().as_ptr(), pixels);
            assert_eq!(&frame.pixels()[rows], ink.as_slice());
            let panel = frame.pixels().to_vec();
            for (tap, key) in [
                (Tap(350, offset + 295), Command::Down),
                (Tap(54, 27), Command::Menu),
            ] {
                assert_eq!(overlay.touch_command(&reader, &frame, tap), Some(key));
                assert_eq!(
                    overlay.command(key, &reader, &frame, FONT, |_| unreachable!()),
                    Some(Change::Redraw)
                );
                overlay.draw(&reader, &mut frame, FONT).unwrap();
                assert_eq!(frame.pixels() == panel, key == Command::Menu);
            }
            assert_eq!(overlay.selected_range(&reader), selected);
            assert_eq!(
                overlay.touch_command(&reader, &frame, Tap(420, offset + 42)),
                Some(Command::Back)
            );
            assert_eq!(
                overlay.touch_command(&reader, &frame, Tap(36, hit)),
                Some(Command::Back)
            );
            assert_eq!(reader.position(), anchor);
        }
    }

    #[test]
    fn compact_panel_keeps_both_actions_and_touch_paging() {
        let mut frame = Frame::with_format(144, 144, PixelFormat::Mono1, 2592).unwrap();
        let reader = TextReader::new("Word", FONT, &frame, TextStyle::new(16)).unwrap();
        let mut overlay = DictionaryOverlay::default();
        overlay.open(&reader);
        overlay.lookup_selected(&reader, |_| Ok(Some("Test\n".repeat(12))));
        overlay.draw(&reader, &mut frame, FONT).unwrap();
        for (point, cmd) in [
            (Tap(110, 80), Command::Down),
            (Tap(35, 80), Command::Up),
            (Tap(35, 126), Command::Select),
            (Tap(110, 126), Command::Back),
        ] {
            assert_eq!(overlay.touch_command(&reader, &frame, point), Some(cmd));
        }
    }
}
