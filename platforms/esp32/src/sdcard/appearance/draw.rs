use super::{
    Editor, FONT_ROWS, Field::*, LEFT_BUTTON, MODE, PREVIEW, RIGHT_BUTTON, Rect, SECONDARY, SWITCH,
    TypeCatalog, choices, row, steps,
};
use crate::x4::menu::draw::{arrow, fill, invert, outline, sheet};
use alloc::format;
use sinopia_core::controls::type_draft::{Field::*, Value};
use sinopia_core::{Frame, IndentMode, PixelFormat, controls::bookshelf::Labels};
use std::io;

struct Page<'a> {
    frame: &'a mut Frame,
    sans: Labels<'static>,
}

impl Page<'_> {
    fn button(&mut self, rect: Rect, text: &str, active: bool) {
        let Rect(x, y, w, h) = rect;
        outline(self.frame, rect);
        self.sans.line(
            self.frame,
            if w <= 64 { 34. } else { 24. },
            text,
            x + 4..x + w - 4,
            y + h / 2,
            true,
        );
        if active {
            invert(self.frame, rect)
        }
    }

    fn name(&mut self, cy: usize, text: &str, focus: bool) {
        self.sans.line(self.frame, 26., text, 24..164, cy, false);
        if focus {
            fill(self.frame, Rect(9, cy - 17, 5, 34))
        }
    }

    fn pair(&mut self, cy: usize, off: &str, on: &str, active: bool) {
        let [left, right] = choices(cy);
        self.button(left, off, !active);
        self.button(right, on, active);
    }

    fn link(&mut self, cy: usize, text: &str, focus: bool) {
        self.sans.line(self.frame, 26., text, 24..420, cy, false);
        arrow(self.frame, 436, cy, true);
        if focus {
            invert(self.frame, row(cy))
        }
    }
}

impl Editor {
    // The preview is independent of the suspended publication and never commits
    // typography or progress. A short strip uses the same font and horizontal
    // metrics. The full preview uses the complete draft.
    fn sample(
        &self,
        frame: &mut Frame,
        catalog: &dyn TypeCatalog,
        strip: bool,
        passage: &str,
    ) -> bool {
        let mut draft = self.draft.typography();
        let style = &mut draft.settings.style;
        let layout = &mut draft.layout;
        if strip {
            layout.left = Some(layout.left.unwrap_or(style.margin).max(24));
            layout.right = Some(layout.right.unwrap_or(style.margin).max(24));
            layout.top = Some(0);
            layout.bottom = Some(0);
            style.margin = 0;
            style.line_gap = 96; // Only a single sample line fits above the controls.
        } else {
            layout.bottom = Some(layout.bottom.unwrap_or(style.margin).max(98));
        }
        draft.preview(frame, catalog, passage)
    }

    #[cfg(test)]
    pub(crate) fn draw(&self, frame: &mut Frame, catalog: &dyn TypeCatalog) -> io::Result<()> {
        self.draw_with_passage(frame, catalog, "")
    }

    pub(crate) fn draw_with_passage(
        &self,
        frame: &mut Frame,
        catalog: &dyn TypeCatalog,
        passage: &str,
    ) -> io::Result<()> {
        sheet(frame, None, 0)?;
        let serif = Labels::new(sinopia_fonts::SERIF).map_err(io::Error::other)?;
        let sans = Labels::new(sinopia_fonts::SANS).map_err(io::Error::other)?;
        let mut page = Page { frame, sans };
        if self.preview {
            if !self.sample(page.frame, catalog, false, passage) {
                page.sans
                    .line(page.frame, 26., "Preview unavailable", 24..456, 360, true);
            }
            for row in page.frame.rows_mut().skip(702) {
                row.fill(255)
            }
            page.button(super::SMALLER, "−", false);
            page.button(super::LARGER, "+", false);
            page.sans.line(
                page.frame,
                25.,
                &format!("{} px", self.draft.settings.style.font_size),
                90..182,
                748,
                true,
            );
            page.button(Rect(264, 712, 192, 72), "Back", true);
            return Ok(());
        }
        if let Some(index) = self.picker {
            serif.line(page.frame, 38., "Font", 24..320, 38, false);
            page.button(PREVIEW, "Back", false);
            let start = index / FONT_ROWS * FONT_ROWS;
            let count = catalog.font_count();
            for n in start..(start + FONT_ROWS).min(count) {
                let y = 88 + 76 * (n - start);
                let name = catalog.font_name(n);
                page.sans.line(
                    page.frame,
                    28.,
                    &name[..name.floor_char_boundary(96)],
                    30..405,
                    y + 38,
                    false,
                );
                if n == self.draft.settings.font {
                    page.sans.line(page.frame, 30., "•", 408..456, y + 38, true)
                }
                if n == index {
                    invert(page.frame, Rect(24, y + 2, 432, 72))
                }
                fill(page.frame, Rect(24, y + 75, 432, 1));
            }
            if start > 0 {
                page.button(LEFT_BUTTON, "Previous", false)
            }
            if start + FONT_ROWS < count {
                page.button(RIGHT_BUTTON, "Next", false)
            }
            return Ok(());
        }
        let advanced = self.advanced();
        let title = if advanced {
            "Advanced layout"
        } else if self.book {
            "Text & layout"
        } else {
            "Reading defaults"
        };
        serif.line(page.frame, 38., title, 24..322, 38, false);
        page.button(PREVIEW, "Preview", self.focus == ShowPreview);
        if !advanced {
            if self.book {
                page.sans
                    .line(page.frame, 24., "This book", 24..456, 97, false);
            } else {
                let mut strip = Frame::with_format(480, 96, PixelFormat::Mono1, 5760)
                    .map_err(io::Error::other)?;
                if self.sample(&mut strip, catalog, true, "") {
                    let rows = strip.pixels().chunks_exact(strip.stride());
                    let ink = |row: &[u8]| row.iter().any(|&b| b != 255);
                    if let Some(start) = rows.clone().position(ink) {
                        let end = rows.clone().rposition(ink).unwrap_or(start);
                        let height = (end + 1 - start).min(52);
                        for (dst, src) in page
                            .frame
                            .rows_mut()
                            .skip(98 - height / 2)
                            .take(height)
                            .zip(rows.skip(start))
                        {
                            dst.copy_from_slice(src)
                        }
                    }
                }
            }
        }
        let draft = self.draft.typography();
        let extra = [(QuickWeight, 288), (PageMode, MODE)];
        for &(field, y) in self
            .rows()
            .iter()
            .chain(if advanced { &[][..] } else { &extra })
        {
            fill(page.frame, Rect(24, y - 32, 432, 1));
            let setting = match field {
                Type(setting) => setting,
                QuickWeight => Weight,
                BookSpacing => {
                    page.name(y, "Book spacing", self.focus == field);
                    page.pair(y, "Off", "On", !draft.layout.ignore_publisher_spacing);
                    continue;
                }
                PageMode => {
                    page.name(y, "Page", self.focus == field);
                    page.pair(y, "Book page", "Quiet page", self.draft.quiet);
                    continue;
                }
                Secondary | ClearLayout | ShowPreview => unreachable!(),
            };
            let label = match setting {
                Size => "Size",
                Face => "Font",
                Left => "Left",
                Right => "Right",
                Top => "Top",
                Bottom => "Bottom",
                Indent => "Indent",
                ParagraphGap => "Para gap",
                Hyphens => "Hyphens",
                _ => setting.label(),
            };
            page.name(y, label, self.focus == field);
            let value = match draft.value(setting) {
                Value::Font(index) => {
                    let name = catalog.font_name(index);
                    page.sans.line(
                        page.frame,
                        25.,
                        &name[..name.floor_char_boundary(96)],
                        164..410,
                        y,
                        false,
                    );
                    arrow(page.frame, 436, y, true);
                    continue;
                }
                Value::Choice(off, on, active) => {
                    page.pair(y, off, on, active);
                    continue;
                }
                Value::Pixels(_)
                    if setting == Indent && draft.layout.indent_mode == IndentMode::Auto =>
                {
                    "Auto".into()
                }
                Value::Pixels(px) => format!("{px} px"),
                Value::Inherited(_) => "Auto".into(),
            };
            let [minus, plus] = steps(y);
            page.button(minus, "−", false);
            page.sans.line(page.frame, 26., &value, 274..390, y, true);
            page.button(plus, "+", false);
        }
        if advanced {
            page.button(LEFT_BUTTON, "Reset", self.focus == ClearLayout);
            page.button(RIGHT_BUTTON, "Done", true);
        } else {
            fill(page.frame, Rect(24, SWITCH - 32, 432, 1));
            page.link(SWITCH, "Advanced layout", false);
            if self.book || self.usb {
                fill(page.frame, Rect(24, SECONDARY - 32, 432, 1));
                page.link(
                    SECONDARY,
                    if self.book {
                        "Use reading defaults"
                    } else {
                        "Install via USB"
                    },
                    self.focus == Secondary,
                );
            }
            page.button(LEFT_BUTTON, "Cancel", false);
            page.button(RIGHT_BUTTON, "Apply", self.focus != ShowPreview);
        }
        Ok(())
    }
}
