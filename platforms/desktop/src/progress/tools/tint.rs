//! Tint the host surface only. Monochrome pages, other hosts and exports
//! keep the existing underline geometry and never depend on the palette.
use super::{
    Panel, Tools,
    list::Layout,
    note::{COLORS, unit},
};
use crate::notebook::Color;
use sinopia_core::{Frame, TextReader};
use std::ops::Range;

impl Color {
    pub(super) fn rgb(self) -> u32 {
        match self {
            Color::Yellow => 0xf3c34e,
            Color::Green => 0x4ac891,
            Color::Blue => 0x55a5ff,
            Color::Pink => 0xf37d9d,
        }
    }
}

struct Surface<'a> {
    frame: &'a Frame,
    pixels: &'a mut [u32],
    stride: usize,
    area: (usize, usize, usize, usize),
}

impl Surface<'_> {
    fn tint(&mut self, xs: Range<usize>, ys: Range<usize>, color: Color) {
        let (left, top, w, h) = self.area;
        let fw = self.frame.width();
        let fh = self.frame.height();
        let target = color.rgb();
        let columns = (xs.start.min(fw) * w).div_ceil(fw)..(xs.end.min(fw) * w).div_ceil(fw);
        for y in (ys.start.min(fh) * h).div_ceil(fh)..(ys.end.min(fh) * h).div_ceil(fh) {
            let start = (top + y) * self.stride + left;
            for x in columns.clone() {
                // Leave stems and dark anti-aliased edges legible in every theme.
                if self.frame.gray_at(x * fw / w, y * fh / h) < 175 {
                    continue;
                }
                let pixel = &mut self.pixels[start + x];
                let blend = |mask: u32| (((*pixel & mask) * 3 + (target & mask) * 2) / 5) & mask;
                *pixel = blend(0xff0000) | blend(0xff00) | blend(0xff);
            }
        }
    }
}

impl Tools {
    pub(in crate::progress) fn paint_color(
        &self,
        reader: &TextReader<'_>,
        scale: u16,
        frame: &Frame,
        pixels: &mut [u32],
        stride: usize,
        area: (usize, usize, usize, usize),
    ) {
        let (left, top, w, h) = area;
        if stride == 0
            || w == 0
            || h == 0
            || w > stride.saturating_sub(left)
            || h > (pixels.len() / stride).saturating_sub(top)
        {
            return;
        }
        let mut surface = Surface {
            frame,
            pixels,
            stride,
            area,
        };
        if self.note_open() {
            let u = unit(frame, scale);
            let bottom = frame.height();
            if bottom < 25 {
                return;
            }
            for (i, color) in COLORS.iter().enumerate() {
                surface.tint(
                    i * frame.width() / 4 + u / 3..(i + 1) * frame.width() / 4 - u / 3,
                    bottom - 9 * u..bottom - 7 * u,
                    *color,
                );
            }
        } else if self.panel == Some(Panel::Marks) {
            if self.layout.get().is_some() {
                return;
            }
            let layout = Layout::new(frame, scale);
            let first = self.index() / layout.rows * layout.rows;
            let u = layout.unit;
            for (i, (_, row)) in self
                .filter
                .page(self.marks.entries(), first / layout.rows, layout.rows)
                .enumerate()
            {
                let top = 7 * u + i * 5 * u;
                surface.tint(u / 2..u, top..top + 5 * u, row.color);
            }
        } else if !self.open() {
            let page = reader.position();
            let len = reader.page_text().len() as u64;
            // Entries are ordered by start. Keep the first color on overlaps,
            // without blending the same long range thousands of times.
            let mut covered = 0;
            for entry in self.marks.entries() {
                let mark = &entry.mark;
                let Some(end) = mark.end else { continue };
                if mark.start.chapter != page.chapter {
                    continue;
                }
                let start = mark
                    .start
                    .byte_offset
                    .saturating_sub(page.byte_offset)
                    .max(covered);
                let end = end.saturating_sub(page.byte_offset).min(len);
                if start < end
                    && reader
                        .page_text()
                        .get(start as usize..end as usize)
                        .is_some()
                {
                    covered = end;
                    reader.highlight_rects(start as usize..end as usize, |xs, ys| {
                        surface.tint(xs, ys, entry.color)
                    });
                }
            }
        }
    }
}
