//! Only the page owns previews. Retain up to four fitted color tiles, never
//! full-resolution originals, between redraws. Opening a tile decodes for zoom.
use super::illustration::Illustration;
use crate::library::artwork::illustration;
use sinopia_core::{Figure, Frame, TextReader, controls::labels::draw};
use std::cell::RefCell;

#[derive(Default)]
pub(super) struct Previews(RefCell<Vec<Tile>>);

struct Tile {
    figure: Figure,
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    pixels: Vec<u32>,
}

fn bytes(reader: &TextReader<'_>, figure: &Figure) -> Option<Vec<u8>> {
    figure.data(reader.publication()?, 4 << 20)
}

impl Tile {
    fn build(reader: &TextReader<'_>, figure: &Figure) -> Self {
        let (left, top, width, height) = figure.bounds;
        let mut tile = Self {
            figure: figure.clone(),
            left,
            top,
            width,
            height,
            pixels: Vec::new(),
        };
        if width == 0 || height == 0 {
            return tile;
        }
        if let Some(raster) = bytes(reader, figure).and_then(|data| illustration(&data)) {
            let w = width.min((raster.width() * height / raster.height()).max(1));
            let h = height.min((raster.height() * width / raster.width()).max(1));
            if w.saturating_mul(h) <= 8 << 20 && tile.pixels.try_reserve_exact(w * h).is_ok() {
                tile.left += (width - w) / 2;
                tile.top += (height - h) / 2;
                tile.width = w;
                tile.height = h;
                for y in 0..h {
                    for x in 0..w {
                        let [r, g, b] = raster.sample(x, y, w, h);
                        tile.pixels.push((r << 16) | (g << 8) | b);
                    }
                }
            }
        }
        tile
    }

    fn draw(&self, frame: &mut Frame) {
        if self.pixels.is_empty() {
            draw(
                frame,
                sinopia_fonts::SANS,
                "Image unavailable",
                self.left,
                self.top + self.height / 2,
                14,
                self.left + self.width,
            );
            return;
        }
        for (y, row) in self.pixels.chunks(self.width).enumerate() {
            for (x, &pixel) in row.iter().enumerate() {
                let (r, g, b) = (pixel >> 16, (pixel >> 8) & 255, pixel & 255);
                frame.set_gray(
                    self.left + x,
                    self.top + y,
                    ((77 * r + 150 * g + 29 * b + 128) >> 8) as u8,
                );
            }
        }
    }
}

impl Previews {
    fn current(tiles: &[Tile], reader: &TextReader<'_>) -> bool {
        tiles.len() == reader.figures().len()
            && tiles
                .iter()
                .zip(reader.figures())
                .all(|(t, f)| t.figure.same_image(f) && t.figure.bounds == f.bounds)
    }

    pub fn draw(&self, reader: &TextReader<'_>, frame: &mut Frame) {
        let mut tiles = self.0.borrow_mut();
        if !Self::current(&tiles, reader) {
            tiles.clear();
            if tiles.try_reserve(reader.figures().len()).is_err() {
                return;
            }
            for figure in reader.figures() {
                tiles.push(Tile::build(reader, figure));
            }
        }
        for tile in tiles.iter() {
            tile.draw(frame)
        }
    }

    pub fn paint_color(
        &self,
        reader: &TextReader<'_>,
        frame: &Frame,
        output: &mut [u32],
        stride: usize,
        (left, top, width, height): (usize, usize, usize, usize),
    ) {
        let tiles = self.0.borrow();
        if tiles.is_empty()
            || !Self::current(&tiles, reader)
            || stride == 0
            || width == 0
            || height == 0
            || width > stride.saturating_sub(left)
            || height > (output.len() / stride).saturating_sub(top)
        {
            return;
        }
        for t in tiles.iter().filter(|t| !t.pixels.is_empty()) {
            let y0 = (t.top * height).div_ceil(frame.height());
            let y1 = ((t.top + t.height) * height)
                .div_ceil(frame.height())
                .min(height);
            let x0 = (t.left * width).div_ceil(frame.width());
            let x1 = ((t.left + t.width) * width)
                .div_ceil(frame.width())
                .min(width);
            for y in y0..y1 {
                let sy = y * frame.height() / height - t.top;
                let dst = (top + y) * stride + left;
                for x in x0..x1 {
                    let sx = x * frame.width() / width - t.left;
                    output[dst + x] = t.pixels[sy * t.width + sx];
                }
            }
        }
    }
}

pub(super) fn open(
    reader: &TextReader<'_>,
    x: u16,
    y: u16,
    scale: u16,
) -> Option<Result<Illustration, &'static str>> {
    let figure = reader.figures().iter().find(|f| {
        let (left, top, w, h) = f.bounds;
        (left..left + w).contains(&usize::from(x)) && (top..top + h).contains(&usize::from(y))
    })?;
    Some(zoom(reader, figure, scale))
}

pub(super) fn zoom(
    reader: &TextReader<'_>,
    figure: &Figure,
    scale: u16,
) -> Result<Illustration, &'static str> {
    bytes(reader, figure)
        .ok_or(super::references::IMAGE_ERROR)
        .and_then(|data| Illustration::new(&data, figure.label(), scale))
}
