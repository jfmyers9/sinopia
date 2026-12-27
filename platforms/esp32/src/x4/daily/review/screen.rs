//! Portrait sync screens. Drawing and hit testing use the same targets.
use super::{Frame, Result, UI_FONT};
use sinopia_core::{Input, PixelFormat, TextReader, TextStyle, View};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Server,
    Reader,
    First,
    Cancel,
    Confirm,
    Dismiss,
    Row(usize),
}

impl Target {
    // Horizontal inset, vertical centre and half-height. Confirm must never
    // overlap a choice or Cancel, even at the edge of a repeated tap.
    fn bounds(self) -> (usize, usize, usize) {
        match self {
            Self::Server | Self::Reader => unreachable!("side-by-side choices"),
            Self::First => (24, 364, 32),
            Self::Cancel => (24, 724, 32),
            Self::Confirm => (24, 544, 32),
            // Also used by connect::draw_login.
            Self::Row(index) => (24, 143 + 87 * index, 37),
            Self::Dismiss => (72, 448, 24),
        }
    }

    pub fn contains(self, x: u16, y: u16) -> bool {
        if let Some((left, right)) = self.choice() {
            return (left..right).contains(&usize::from(x)) && (276..452).contains(&y);
        }
        let (left, cy, half) = self.bounds();
        (left..480 - left).contains(&usize::from(x))
            && (cy - half..cy + half).contains(&usize::from(y))
    }

    pub fn choice(self) -> Option<(usize, usize)> {
        match self {
            Self::Reader => Some((24, 230)),
            Self::Server => Some((250, 456)),
            _ => None,
        }
    }
}

pub fn portrait(frame: &Frame) -> bool {
    (frame.width(), frame.height(), frame.format()) == (480, 800, PixelFormat::Mono1)
}

pub struct Screen<'a> {
    pub(in crate::x4::daily) frame: &'a mut Frame,
    strip: Frame,
}

impl<'a> Screen<'a> {
    pub fn new(frame: &'a mut Frame, title: &str) -> Result<Self> {
        if !portrait(frame) {
            return Err("Expected X4 Pro frame".into());
        }
        frame.clear();
        let strip = Frame::with_format(392, 52, PixelFormat::Mono1, 2548)?;
        let mut page = Self { frame, strip };
        page.center(43, 35, title)?;
        page.rule(82);
        Ok(page)
    }

    pub fn rule(&mut self, y: usize) {
        self.bar(24, y, 432, 2);
    }

    pub(in crate::x4::daily) fn bar(
        &mut self,
        left: usize,
        top: usize,
        width: usize,
        height: usize,
    ) {
        for y in top..top + height {
            for x in left..left + width {
                self.frame.set_gray(x, y, 0);
            }
        }
    }

    pub fn button(&mut self, target: Target, label: &str, focused: bool) -> Result<()> {
        let (left, cy, half) = target.bounds();
        let width = 480 - 2 * left;
        if focused {
            self.bar(left, cy - half, width, half * 2);
        } else {
            for x in [left, 480 - left - 2] {
                self.bar(x, cy - half, 2, half * 2);
            }
            for y in [cy - half, cy + half - 2] {
                self.bar(left, y, width, 2);
            }
        }
        self.label(cy, 28, label, if focused { 255 } else { 0 })
    }

    pub fn row(&mut self, index: usize, title: &str, kind: &str, focused: bool) -> Result<()> {
        let target = Target::Row(index);
        self.button(target, "", focused)?;
        let line = self.line(title, 25)?;
        line.render(&mut self.strip);
        let (_, cy, _) = target.bounds();
        let ink = if focused { 255 } else { 0 };
        self.stamp(42, cy - 12, 25, ink);
        self.line(kind, 19)?.render(&mut self.strip);
        self.stamp(42, cy + 16, 19, ink);
        Ok(())
    }

    fn line<'t>(&self, text: &'t str, font_size: u16) -> Result<TextReader<'t>> {
        let style = TextStyle {
            font_size,
            margin: 2,
            line_gap: 52,
        };
        Ok(TextReader::new(text, UI_FONT, &self.strip, style)?)
    }

    pub fn network(&mut self, index: usize, name: &str, focused: bool) -> Result<()> {
        let row = Target::Row(index);
        self.button(row, "", focused)?;
        let (_, y, _) = row.bounds();
        let ink = if focused { 255 } else { 0 };
        if self.line(name, 23)?.is_last() {
            return self.label(y, 23, name, ink);
        }
        // The station accepts only printable ASCII names, up to 32 bytes.
        let (a, b) = name.split_at(name.len() / 2);
        self.label(y - 14, 22, a, ink)?;
        self.label(y + 14, 22, b, ink)
    }

    pub fn center(&mut self, cy: usize, size: u16, text: &str) -> Result<()> {
        self.label(cy, size, text, 0)
    }

    fn label(&mut self, cy: usize, size: u16, text: &str, color: u8) -> Result<()> {
        let line = self.line(text, size)?;
        if !line.is_last() {
            return Err("Sync label overflow".into());
        }
        line.render(&mut self.strip);
        let width = self.ink_width();
        self.stamp(240 - (width + 2) / 2, cy, size, color);
        Ok(())
    }

    // Only the caller's local book text appears here. Keep the excerpt
    // visually distinct from actions and use the reader's own line breaks.
    pub fn passage(&mut self, cy: usize, text: &str) -> Result<()> {
        if text.is_empty() {
            return self.center(cy, 24, "Preview unavailable");
        }
        let mut reader = self.line(text, 26)?;
        let count = reader.index_more(2).unwrap_or(3);
        let first = cy - (count - 1) * 16;
        self.bar(24, first - 14, 4, 28 + (count - 1) * 32);
        for i in 0..count {
            let y = first + i * 32;
            reader.render(&mut self.strip);
            self.stamp(42, y, 26, 0);
            if i + 1 < count {
                reader.handle(Input::Next);
            } else if !reader.is_last() {
                let end = 42 + self.ink_width();
                self.line("…", 26)?.render(&mut self.strip);
                self.stamp(end, y, 26, 0);
            }
        }
        Ok(())
    }

    fn ink_width(&self) -> usize {
        self.strip
            .pixels()
            .chunks_exact(self.strip.stride())
            .filter_map(|row| {
                let i = row.iter().rposition(|&byte| byte != 255)?;
                Some(8 * (i + 1) - row[i].trailing_ones() as usize)
            })
            .max()
            .unwrap_or(0)
    }

    fn stamp(&mut self, left: usize, cy: usize, size: u16, color: u8) {
        let top = cy - usize::from(size) * 3 / 5 - 2;
        for (dy, row) in self
            .strip
            .pixels()
            .chunks_exact(self.strip.stride())
            .enumerate()
        {
            for (i, &byte) in row.iter().enumerate() {
                let mut ink = !byte;
                while ink != 0 {
                    let dx = i * 8 + 7 - ink.trailing_zeros() as usize;
                    self.frame.set_gray(left + dx, top + dy, color);
                    ink &= ink - 1;
                }
            }
        }
    }
}
