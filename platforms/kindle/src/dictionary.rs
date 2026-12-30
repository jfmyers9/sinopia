//! The touch reader keeps the selected line above or below a movable sheet.
//! Coordinates are the same 1200 × 1600 points used by the Paperwhite shelf.
use crate::{
    Event,
    filesystem::touch_ui::canvas::{Canvas, Rect},
    passages::Passages,
};
use alloc::format;
use sinopia_core::{
    Frame, PixelFormat, TextError, TextReader,
    controls::{Change, Command, ReaderScreen, bookshelf::Labels},
    dictionary::{DefinitionPage, DictionaryOverlay, SlotPicker, Word},
    touch::{Direction, Gesture},
};
use sinopia_device::Tools;

#[derive(Clone, Copy)]
enum Action {
    Key(Command),
    Source(usize),
    Expand,
    Highlight,
}

struct Sheet<'a> {
    y: usize,
    height: usize,
    word: Option<Word<'a>>,
    picker: Option<SlotPicker>,
    choosing: bool,
    full: bool,
    change_word: bool,
    highlight: bool,
}

impl<'a> Sheet<'a> {
    fn new(overlay: &DictionaryOverlay, reader: &'a TextReader<'_>, frame: &Frame) -> Option<Self> {
        if frame.format() != PixelFormat::Gray8 || frame.width() < 900 || frame.height() < 1200 {
            return None;
        }
        let word = overlay.selected(reader);
        let choosing = overlay.definition().is_none();
        let full = overlay.expanded() || word.is_none();
        let height = if choosing {
            324
        } else if full {
            1600
        } else {
            776
        };
        let y = if word
            .as_ref()
            .is_some_and(|w| w.bottom * 1600 / frame.height() + 10 > 1600 - height)
        {
            0
        } else {
            1600 - height
        };
        Some(Self {
            y,
            height,
            word,
            picker: overlay.sources(),
            choosing,
            full,
            change_word: overlay.can_change_word(),
            highlight: overlay.highlight_selection(reader).is_some(),
        })
    }

    fn page(
        &self,
        overlay: &DictionaryOverlay,
        width: usize,
        serif: &[u8],
        draw: impl FnMut(usize, &str),
    ) -> Result<Option<DefinitionPage>, TextError> {
        let face = Labels::new(serif)?;
        let size = 43. * width as f32 / 1200.;
        Ok(overlay.definition_page(
            if self.full { 20 } else { 5 },
            width,
            |s| face.fit(size, s, width * 1060 / 1200),
            draw,
        ))
    }

    fn controls(
        &self,
        page: Option<DefinitionPage>,
        mut button: impl FnMut(Rect, &str, bool, Action),
    ) {
        use Action::*;
        use Command::*;
        let y = self.y;
        button(Rect(885, y + 26, 255, 94), "Back to book", false, Key(Back));
        if self.choosing {
            if let Some(w) = &self.word {
                if w.previous {
                    button(Rect(60, y + 173, 341, 108), "Previous word", false, Key(Up));
                }
                if w.next {
                    button(Rect(428, y + 173, 341, 108), "Next word", false, Key(Down));
                }
            }
            button(Rect(796, y + 173, 344, 108), "Look up", true, Key(Select));
            return;
        }
        if let Some(picker) = self.picker.filter(|_| self.word.is_some()) {
            let step = 1100 / picker.slots().len();
            for (i, slot) in picker.slots().iter().enumerate() {
                button(
                    Rect(60 + i * step, y + 141, step - 20, 85),
                    &format!("Dictionary {}", slot + 1),
                    picker.focus() == i,
                    Source(i),
                );
            }
        }
        let end = y + self.height;
        if let Some(page) = page {
            if page.number() > 1 {
                button(Rect(60, end - 242, 250, 86), "Previous", false, Key(Up));
            }
            if page.more {
                button(Rect(890, end - 242, 250, 86), "Next", false, Key(Down));
            }
        }
        if self.change_word {
            button(
                Rect(60, end - 128, 344, 98),
                "Change word",
                false,
                Key(Select),
            );
        }
        if self.highlight {
            button(Rect(428, end - 128, 344, 98), "Highlight", false, Highlight);
        }
        if self.word.is_some() {
            button(
                Rect(796, end - 128, 344, 98),
                if self.full { "Summary" } else { "Full entry" },
                true,
                Expand,
            );
        }
    }
}

pub(super) fn draw(
    tools: &Tools,
    reader: &TextReader<'_>,
    frame: &mut Frame,
    font: &[u8],
) -> Result<bool, TextError> {
    let Some(overlay) = tools.dictionary() else {
        return Ok(false);
    };
    let Some(sheet) = Sheet::new(overlay, reader, frame) else {
        return Ok(false);
    };
    let width = frame.width();
    if !sheet.full {
        let start = reader.page_range().start;
        let word = overlay
            .selected_range(reader)
            .map(|r| r.start - start..r.end - start);
        reader.render_highlights(frame, word.as_slice());
    }
    let mut c = Canvas::new(frame, font)?;
    let y = sheet.y;
    let end = y + sheet.height;
    c.fill(Rect(0, y, 1200, sheet.height), 255);
    if !sheet.full {
        c.fill(Rect(0, if y == 0 { end - 5 } else { y }, 1200, 5), 0);
    }
    c.title(
        64,
        sheet.word.as_ref().map_or("Dictionary", |w| w.text),
        60..860,
        y + 73,
        false,
    );
    if !sheet.choosing && (sheet.picker.is_none() || sheet.word.is_none()) {
        c.label(32, "OFFLINE DICTIONARY", 60..1140, y + 180, false);
        c.fill(Rect(60, y + 220, 1080, 2), 0);
    }
    let page = sheet.page(overlay, width, font, |row, line| {
        c.title(43, line, 60..1140, y + 274 + row * 55, false)
    })?;
    if let Some(page) = page {
        c.fill(Rect(60, end - 258, 1080, 2), 0);
        if page.more || page.number() > 1 {
            c.label(
                33,
                &format!("Page {}", page.number()),
                330..870,
                end - 199,
                true,
            );
        }
    }
    sheet.controls(page, |r, label, solid, _| c.button(r, label, solid));
    Ok(true)
}

pub(super) fn input(
    tools: &mut Tools,
    passages: &mut Passages,
    screen: &ReaderScreen<'_>,
    frame: &Frame,
    font: &[u8],
    event: Event,
) -> Option<Change> {
    let reader = screen.reader();
    let overlay = tools.dictionary()?;
    let sheet = Sheet::new(overlay, reader, frame)?;
    let page = sheet.page(overlay, frame.width(), font, |_, _| {}).ok()?;
    let action = match event {
        Event::Touch(Gesture::Tap(x, y)) => {
            let (x, y) = (
                usize::from(x) * 1200 / frame.width(),
                usize::from(y) * 1600 / frame.height(),
            );
            let mut hit = None;
            sheet.controls(page, |r, _, _, a| {
                if r.contains(x, y) {
                    hit = Some(a)
                }
            });
            if !(sheet.y..sheet.y + sheet.height).contains(&y) {
                if sheet.choosing {
                    return None;
                } // the shared word hit test
                Action::Key(Command::Back)
            } else if let Some(a) = hit {
                a
            } else {
                return Some(Change::None);
            }
        }
        Event::Touch(Gesture::Swipe(Direction::Left | Direction::Up)) => Action::Key(Command::Down),
        Event::Touch(Gesture::Swipe(Direction::Right | Direction::Down)) => {
            Action::Key(Command::Up)
        }
        Event::Command(key) => Action::Key(key),
        _ => return Some(Change::None),
    };
    Some(match action {
        Action::Key(key @ (Command::Up | Command::Down | Command::Left | Command::Right))
            if page.is_some() =>
        {
            tools.turn_definition(page.unwrap(), key)
        }
        Action::Key(key) => tools.command(key, reader, frame, font),
        Action::Expand => tools.toggle_full_entry(),
        Action::Source(row) => tools.dictionary_source(reader, row),
        Action::Highlight => {
            let selection = overlay.highlight_selection(reader)?;
            tools.command(Command::Back, reader, frame, font);
            passages.highlight_word(selection);
            Change::Redraw
        }
    })
}
