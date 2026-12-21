//! Application controls above the page-only Input contract. Hosts map
//! physical buttons, provide a UI font and decide when to save and refresh.
use crate::{
    EpubError, Frame, Input, ReadingPosition, TextError, TextReader, TextStyle, View,
    text::draw_line,
};
use ab_glyph::{Font, FontRef, ScaleFont};
use alloc::format;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Menu,
    Up,
    Down,
    Left,
    Right,
    Select,
    Back,
    /// Direct page gestures never adjust a menu or turn through it.
    Turn(Input),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    None,
    Exit,
    Opened,
    Redraw,
    Closed,
    /// A new layout was committed and the menu closed.
    Reflow,
    /// Only a successful, deliberate page turn produces this result.
    Turned,
}

/// Host clock relative to a single open, including hidden/suspended time.
/// A menu hides the reading surface. Applying emits Reflow before Shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadingEvent {
    pub book: crate::BookId,
    pub position: ReadingPosition,
    pub elapsed: core::time::Duration,
    pub cause: Cause,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Open,
    Turn,
    Jump,
    Reflow,
    Hidden,
    Shown,
    Suspend,
    Resume,
    Close,
}

struct Aa {
    size: u16,
    focus: usize,
}

/// Hosts can label the same controls with the gestures available on the device.
pub struct TypeLabels<'a> {
    pub smaller: &'a str,
    pub larger: &'a str,
    pub apply: &'a str,
    pub cancel: &'a str,
}

pub struct ReaderScreen<'a> {
    reader: TextReader<'a>,
    font: &'a [u8],
    size: u16,
    // The visible page may begin before this byte after resume or reflow.
    anchor: ReadingPosition,
    menu: Option<Aa>,
}

impl<'a> ReaderScreen<'a> {
    /// Supply the book font and TextStyle::new size used to open the reader.
    pub fn new(reader: TextReader<'a>, font: &'a [u8], size: u16) -> Self {
        Self {
            anchor: reader.position(),
            reader,
            font,
            size,
            menu: None,
        }
    }

    pub fn reader(&self) -> &TextReader<'a> {
        &self.reader
    }

    pub fn anchor(&self) -> ReadingPosition {
        self.anchor
    }

    pub fn size(&self) -> u16 {
        self.size
    }

    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    /// Pending value, separate from the applied size until reflow succeeds.
    pub fn menu_size(&self) -> Option<u16> {
        self.menu.as_ref().map(|menu| menu.size)
    }

    pub fn restore(&mut self, position: ReadingPosition) -> Result<bool, EpubError> {
        let restored = self.reader.try_restore_position(position)?;
        if restored {
            self.anchor = position;
        }
        Ok(restored)
    }

    pub fn handle(&mut self, command: Command, frame: &Frame) -> Result<Change, EpubError> {
        let Some(menu) = &mut self.menu else {
            let input = match command {
                Command::Menu | Command::Select => {
                    self.menu = Some(Aa {
                        size: self.size,
                        focus: 0,
                    });
                    return Ok(Change::Opened);
                }
                Command::Back => return Ok(Change::Exit),
                Command::Up | Command::Down => return Ok(Change::None),
                Command::Left => Input::Previous,
                Command::Right => Input::Next,
                Command::Turn(input) => input,
            };
            return if self.reader.try_turn(input)? {
                self.anchor = self.reader.position();
                Ok(Change::Turned)
            } else {
                Ok(Change::None)
            };
        };

        match command {
            Command::Up if menu.focus > 0 => menu.focus -= 1,
            Command::Down if menu.focus < 2 => menu.focus += 1,
            Command::Left if menu.focus == 0 && menu.size > 1 => menu.size -= 1,
            Command::Right if menu.focus == 0 && menu.size < u16::MAX => menu.size += 1,
            Command::Select if menu.focus != 2 && menu.size != self.size => {
                if !self.reader.try_reflow(
                    self.font,
                    frame,
                    TextStyle::new(menu.size),
                    self.anchor,
                )? {
                    return Ok(Change::None);
                }
                self.size = menu.size;
                self.menu = None;
                return Ok(Change::Reflow);
            }
            Command::Select | Command::Back | Command::Menu => {
                self.menu = None;
                return Ok(Change::Closed);
            }
            _ => return Ok(Change::None),
        }
        Ok(Change::Redraw)
    }

    pub fn render(&self, frame: &mut Frame, ui_font: &[u8]) -> Result<(), TextError> {
        self.render_with_labels(
            frame,
            ui_font,
            TypeLabels {
                smaller: "←",
                larger: "→",
                apply: "Apply",
                cancel: "Cancel",
            },
        )
    }

    pub fn render_with_labels(
        &self,
        frame: &mut Frame,
        ui_font: &[u8],
        labels: TypeLabels<'_>,
    ) -> Result<(), TextError> {
        self.reader.render(frame);
        if let Some(menu) = &self.menu {
            let size = format!("{}   {} px   {}", labels.smaller, menu.size, labels.larger);
            draw_list(
                frame,
                ui_font,
                "Aa    Type size",
                &[&size, labels.apply, labels.cancel],
                menu.focus,
            )?;
        }
        Ok(())
    }
}

/// Draw a centered list over the current page. The caller supplies a visible
/// slice and a focus index relative to that slice. No backing image is needed.
pub fn draw_list(
    frame: &mut Frame,
    font: &[u8],
    title: &str,
    rows: &[&str],
    focus: usize,
) -> Result<(), TextError> {
    let side = frame.width().min(frame.height());
    let unit = (side / 20).min(frame.height() / (2 * rows.len() + 5));
    if unit < 6 {
        return Err(TextError::PageTooSmall);
    }
    let face = FontRef::try_from_slice(font).map_err(|_| TextError::InvalidFont)?;
    let font = face.into_scaled(unit as f32 * 1.25);
    let width = 16 * unit;
    let height = (2 * rows.len() + 4) * unit;
    let left = (frame.width() - width) / 2;
    let right = left + width;
    let top = (frame.height() - height) / 2;
    let stroke = (unit / 10).max(1);
    // Clear a gutter so surrounding book text cannot touch the outline.
    let gutter = unit / 3;
    let bottom = top + height;
    for y in top - gutter..bottom + gutter {
        for x in left - gutter..right + gutter {
            let inside = (left..right).contains(&x) && (top..bottom).contains(&y);
            let inset = (left + stroke..right - stroke).contains(&x)
                && (top + stroke..bottom - stroke).contains(&y);
            frame.set_gray(x, y, if inside && !inset { 0 } else { 255 });
        }
    }
    draw_line(
        frame,
        &font,
        left + unit,
        (top + unit) as f32 + font.ascent(),
        title,
        Some(right - unit),
    );
    for (i, label) in rows.iter().enumerate() {
        let y = top + (3 + 2 * i) * unit;
        let baseline = y as f32 + (2.0 * unit as f32 - font.height()) / 2.0 + font.ascent();
        draw_line(
            frame,
            &font,
            left + 2 * unit,
            baseline,
            label,
            Some(right - 2 * unit),
        );
        if i == focus {
            for row in y..y + 2 * unit {
                for x in left + unit..right - unit {
                    frame.set_gray(x, row, 255 - frame.gray_at(x, row));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PixelFormat;
    use Command::*;

    const FONT: &[u8] = include_bytes!("../tests/fixtures/LiberationSerif-Regular.ttf");

    fn open(frame: &Frame) -> ReaderScreen<'static> {
        let text = "Sur l’île, la marée monte et le vent se lève.\n".repeat(120);
        let reader = TextReader::new(text, FONT, frame, TextStyle::new(24)).unwrap();
        ReaderScreen::new(reader, FONT, 24)
    }

    #[test]
    fn overlay_reuses_the_panel_and_cancel_restores_the_page() {
        for (width, height) in [(480, 800), (800, 480)] {
            for (format, budget) in [(PixelFormat::Mono1, 48000), (PixelFormat::Gray8, 384000)] {
                let mut frame = Frame::with_format(width, height, format, budget).unwrap();
                let buffer = frame.pixels().as_ptr();
                let mut screen = open(&frame);
                screen.render(&mut frame, FONT).unwrap();
                let page = frame.pixels().to_vec();
                assert_eq!(screen.handle(Select, &frame), Ok(Change::Opened));
                assert_eq!(screen.handle(Up, &frame), Ok(Change::None));
                assert_eq!(screen.handle(Right, &frame), Ok(Change::Redraw));
                assert_eq!(screen.handle(Turn(Input::Next), &frame), Ok(Change::None));
                screen.render(&mut frame, FONT).unwrap();
                let menu = frame.pixels().to_vec();
                assert_ne!(menu, page);
                assert_eq!(screen.handle(Down, &frame), Ok(Change::Redraw));
                screen.render(&mut frame, FONT).unwrap();
                assert_ne!(menu, frame.pixels());
                assert_eq!(screen.handle(Down, &frame), Ok(Change::Redraw));
                assert_eq!(screen.handle(Down, &frame), Ok(Change::None));
                assert_eq!(screen.handle(Select, &frame), Ok(Change::Closed));
                screen.render(&mut frame, FONT).unwrap();
                assert_eq!(frame.pixels().as_ptr(), buffer);
                assert_eq!(frame.pixels().len(), budget);
                assert_eq!(frame.pixels(), page);
                assert_eq!(screen.size(), 24);
                assert_eq!(screen.handle(Right, &frame), Ok(Change::Turned));
                assert_eq!(screen.handle(Left, &frame), Ok(Change::Turned));
                assert_eq!(screen.handle(Back, &frame), Ok(Change::Exit));
            }
        }
    }

    #[test]
    fn invalid_size_keeps_the_old_layout_and_allows_cancelling() {
        let frame = Frame::new(120, 120, 14400).unwrap();
        let mut screen = open(&frame);
        assert_eq!(screen.handle(Right, &frame), Ok(Change::Turned));
        let saved = screen.anchor();
        let original = screen.reader().page_range();
        screen.handle(Menu, &frame).unwrap();
        for _ in 0..12 {
            screen.handle(Right, &frame).unwrap();
        }
        assert_eq!(
            screen.handle(Select, &frame),
            Err(EpubError::Layout(TextError::PageTooSmall))
        );
        assert!(screen.menu_open());
        assert_eq!(screen.size(), 24);
        assert_eq!(screen.reader().page_range(), original);
        assert_eq!(screen.anchor(), saved);
        assert_eq!(screen.handle(Back, &frame), Ok(Change::Closed));
        assert_eq!(screen.handle(Left, &frame), Ok(Change::Turned));
    }
}
