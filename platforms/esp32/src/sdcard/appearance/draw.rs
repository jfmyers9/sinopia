use super::{
    APPLY, BACK, CANCEL, Editor, Field::*, HALF, LEFT, MODE, MODE_WIDTH, RIGHT, SECONDARY, STEP,
    SWITCH, TextStyle, TypeCatalog,
};
use alloc::format;
use sinopia_core::{Frame, PixelFormat, TextReader, View};
use std::io;

impl Editor {
    pub(crate) fn draw(&self, frame: &mut Frame, catalog: &dyn TypeCatalog) -> io::Result<()> {
        if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut page = Page {
            frame,
            strip: Frame::with_format(408, 52, PixelFormat::Mono1, 2652)
                .map_err(io::Error::other)?,
        };
        page.frame.clear();
        let advanced = self.advanced();
        if advanced {
            let back = if self.book {
                "‹  This book"
            } else {
                "‹  Reading defaults"
            };
            page.label(240, BACK, 28, back)?;
            page.button(LEFT, RIGHT - LEFT, BACK, false);
        } else {
            let title = if self.book {
                "This book"
            } else {
                "Reading defaults"
            };
            page.text(240, 28, 34, title, sinopia_fonts::SERIF)?;
            for (x, quiet) in [(LEFT, false), (RIGHT - MODE_WIDTH, true)] {
                let option = super::Preferences {
                    quiet,
                    ..self.draft
                };
                page.label(x + MODE_WIDTH / 2, MODE, 24, option.page_label())?;
                page.button(x, MODE_WIDTH, MODE, self.draft.quiet == quiet);
            }
            // The filled choice is always current. A second outline marks
            // keyboard focus without inverting the unselected option.
            if self.focus == PageMode {
                for y in [MODE - HALF - 6, MODE + HALF + 4] {
                    for row in page.frame.rows_mut().skip(y).take(2) {
                        row[LEFT / 8..RIGHT / 8].fill(0);
                    }
                }
            }
            page.label(240, SWITCH, 25, "Advanced layout  ›")?;
            page.button(LEFT, RIGHT - LEFT, SWITCH, false);
        }
        let settings = self.draft.settings;
        let style = settings.style;
        let layout = self.draft.layout;
        if !advanced {
            let name = catalog.font_name(settings.font);
            // Bound work for long or zero-width catalog labels.
            page.label(240, 192, 29, &name[..name.floor_char_boundary(96)])?;
        }
        let edge = |label: &str, margin| match margin {
            Some(px) => format!("{label}  {px} px"),
            None => format!("{label}  Auto"),
        };
        for &(field, cy) in self.rows() {
            let value = match field {
                Size => format!("Size  {} px", style.font_size),
                Face => format!("Font  {} of {}", settings.font + 1, catalog.font_count()),
                Margin => format!("Margins  {} px", style.margin),
                Gap => format!("Line gap  {} px", style.line_gap),
                Alignment if self.draft.justified => "Justified".into(),
                Alignment => "Left aligned".into(),
                Left => edge("Left", layout.left),
                Right => edge("Right", layout.right),
                Top => edge("Top", layout.top),
                Bottom => edge("Bottom", layout.bottom),
                ParagraphGap => format!("Para gap  {} px", layout.paragraph_gap),
                Indent => format!("Indent  {} px", layout.indent),
                Weight if layout.bold => "Bold".into(),
                Weight => "Regular".into(),
                Hyphens if layout.hyphenate => "Hyphens on".into(),
                Hyphens => "Hyphens off".into(),
                PageMode | Secondary | ClearLayout => unreachable!(),
            };
            // Leave a gutter between three-digit spacing and both step keys.
            let size = if value.len() >= 13 { 20 } else { 23 };
            page.label(240, cy, size, &value)?;
            let (left, right) = match field {
                Face | Alignment | Weight | Hyphens => ("‹", "›"),
                _ => ("−", "+"),
            };
            page.label(LEFT + STEP / 2, cy, 36, left)?;
            page.label(RIGHT - STEP / 2, cy, 36, right)?;
            page.button(LEFT, STEP, cy, self.focus == field);
            page.button(RIGHT - STEP, STEP, cy, self.focus == field);
        }
        for (cy, text) in [(APPLY, "Apply"), (CANCEL, "Cancel")] {
            page.label(240, cy, 25, text)?;
            page.button(LEFT, RIGHT - LEFT, cy, cy == APPLY);
        }
        if advanced || self.book || self.usb {
            let label = if advanced {
                "Reset advanced layout"
            } else if self.book {
                "Use reading defaults"
            } else {
                "Install via USB"
            };
            page.label(240, SECONDARY, 25, label)?;
            page.button(
                LEFT,
                RIGHT - LEFT,
                SECONDARY,
                matches!(self.focus, Secondary | ClearLayout),
            );
        }
        Ok(())
    }
}

struct Page<'a> {
    frame: &'a mut Frame,
    strip: Frame,
}

impl Page<'_> {
    fn button(&mut self, x: usize, width: usize, cy: usize, focus: bool) {
        let top = cy - HALF;
        for (y, row) in self.frame.rows_mut().skip(top).take(2 * HALF).enumerate() {
            let bytes = &mut row[x / 8..(x + width) / 8];
            if focus {
                for byte in bytes {
                    *byte = !*byte;
                }
            } else if (2..2 * HALF - 2).contains(&y) {
                bytes[0] &= 0x3f;
                bytes[width / 8 - 1] &= 0xfc;
            } else {
                bytes.fill(0);
            }
        }
    }

    fn label(&mut self, cx: usize, cy: usize, font_size: u16, text: &str) -> io::Result<()> {
        self.text(cx, cy, font_size, text, sinopia_fonts::SANS)
    }

    // Stamp the ink rectangle from a single reusable monochrome line.
    fn text(
        &mut self,
        cx: usize,
        cy: usize,
        font_size: u16,
        text: &str,
        font: &[u8],
    ) -> io::Result<()> {
        let style = TextStyle {
            font_size,
            margin: 2,
            line_gap: 52,
        };
        let reader = TextReader::new(text, font, &self.strip, style).map_err(io::Error::other)?;
        reader.render(&mut self.strip);
        let rows = self.strip.pixels().chunks_exact(self.strip.stride());
        let mut left = self.strip.width();
        let mut right = 0;
        for row in rows.clone() {
            if let Some(i) = row.iter().position(|&b| b != 255) {
                left = left.min(i * 8 + row[i].leading_ones() as usize);
                let j = row.iter().rposition(|&b| b != 255).unwrap();
                right = right.max((j + 1) * 8 - row[j].trailing_ones() as usize);
            }
        }
        let top = cy - usize::from(font_size) * 3 / 5 - 2;
        for (y, row) in rows.enumerate() {
            for (i, &byte) in row.iter().enumerate() {
                let mut ink = !byte;
                while ink != 0 {
                    let x = i * 8 + 7 - ink.trailing_zeros() as usize;
                    self.frame.set_gray(cx + x - (left + right) / 2, top + y, 0);
                    ink &= ink - 1;
                }
            }
        }
        Ok(())
    }
}
