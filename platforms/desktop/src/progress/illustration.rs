//! A single decoded illustration, independent of the active reading position.
//! Magnification changes only the visible source rectangle. Drawing samples
//! the original bytes directly even at 16× and never builds a magnified copy.
use crate::library::artwork::{Raster, illustration};
use sinopia_core::{
    Frame, Input,
    controls::{Change, Command},
    touch::{Direction, Gesture},
};

mod controls;
#[cfg(test)]
mod tests;

const MAX_ZOOM: usize = 16;

pub(super) struct Illustration {
    image: Raster,
    pub(super) caption: String,
    scale: u16,
    pub(super) zoom: usize,
    center: (f64, f64),
}

// Project one source dimension into the letterboxed or cropped image area.
// Store the center as a fraction to preserve the same region across resizes.
struct Axis {
    start: usize,
    visible: usize,
    crop: usize,
    total: usize,
}

impl Axis {
    fn new(inset: usize, space: usize, scaled: f64, center: f64) -> Self {
        let total = (scaled.round() as usize).max(1);
        let visible = total.min(space);
        Self {
            start: inset + (space - visible) / 2,
            visible,
            crop: ((total as f64 * center - visible as f64 / 2.).round() as usize)
                .min(total - visible),
            total,
        }
    }

    fn source(&self, pixel: usize) -> Option<usize> {
        let local = pixel.checked_sub(self.start)?;
        (local < self.visible).then_some(self.crop + local)
    }

    fn pan(&self, forward: bool) -> f64 {
        let step = self.visible.div_ceil(3);
        let offset = if forward {
            (self.crop + step).min(self.total - self.visible)
        } else {
            self.crop.saturating_sub(step)
        };
        (offset as f64 + self.visible as f64 / 2.) / self.total as f64
    }
}

struct Layout {
    unit: usize,
    x: Axis,
    y: Axis,
}

impl Illustration {
    pub fn new(bytes: &[u8], label: &str, scale_percent: u16) -> Result<Self, &'static str> {
        let image = illustration(bytes).ok_or("Cannot open this illustration")?;
        let mut caption = String::new();
        caption
            .try_reserve_exact(512)
            .map_err(|_| "Not enough memory")?;
        for c in label.chars().take(128) {
            caption.push(if c.is_control() { ' ' } else { c });
        }
        Ok(Self {
            image,
            caption,
            scale: scale_percent,
            zoom: 1,
            center: (0.5, 0.5),
        })
    }

    pub fn set_scale(&mut self, scale_percent: u16) {
        self.scale = scale_percent;
    }

    fn layout(&self, frame: &Frame) -> Layout {
        let (w, h) = (frame.width(), frame.height());
        let unit = (16 * usize::from(self.scale) / 100)
            .min(64)
            .min(w / 20)
            .min(h / 15);
        let (width, height) = (w - 2 * unit, h - 8 * unit);
        let fit = (width as f64 / self.image.width() as f64)
            .min(height as f64 / self.image.height() as f64);
        let ratio = fit * self.zoom as f64;
        Layout {
            unit,
            x: Axis::new(
                unit,
                width,
                ratio * self.image.width() as f64,
                self.center.0,
            ),
            y: Axis::new(
                4 * unit,
                height,
                ratio * self.image.height() as f64,
                self.center.1,
            ),
        }
    }

    pub fn fit(&mut self) -> Change {
        self.zoom = 1;
        self.center = (0.5, 0.5);
        Change::Redraw
    }

    pub fn zoom_in(&mut self) -> Change {
        self.zoom = (self.zoom * 2).min(MAX_ZOOM);
        Change::Redraw
    }

    pub fn zoom_out(&mut self) -> Change {
        if self.zoom <= 2 {
            return self.fit();
        }
        self.zoom /= 2;
        Change::Redraw
    }

    pub fn command(&mut self, command: Command, frame: &Frame) -> Change {
        match command {
            Command::Back => return Change::Closed,
            Command::Select if self.zoom == MAX_ZOOM => return self.fit(),
            Command::Select | Command::Turn(Input::Next) => return self.zoom_in(),
            Command::Turn(Input::Previous) => return self.zoom_out(),
            Command::Menu => return Change::None,
            Command::Left | Command::Right => {
                self.center.0 = self.layout(frame).x.pan(command == Command::Right);
            }
            Command::Up | Command::Down => {
                self.center.1 = self.layout(frame).y.pan(command == Command::Down);
            }
        }
        Change::Redraw
    }

    pub fn touch(&mut self, gesture: Gesture, frame: &Frame) -> Change {
        match gesture {
            Gesture::Swipe(direction) => self.command(
                match direction {
                    Direction::Right => Command::Left,
                    Direction::Left => Command::Right,
                    Direction::Up => Command::Down,
                    Direction::Down => Command::Up,
                },
                frame,
            ),
            Gesture::Hold(..) => self.fit(),
            Gesture::Tap(x, y) => {
                let (x, y) = (usize::from(x), usize::from(y));
                let layout = self.layout(frame);
                if let Some(action) = layout.control_at(frame, x, y) {
                    return match action {
                        controls::Button::Done => Change::Closed,
                        controls::Button::Minus => self.zoom_out(),
                        controls::Button::Plus => self.zoom_in(),
                        controls::Button::Fit => self.fit(),
                    };
                }
                let (Some(px), Some(py)) = (layout.x.source(x), layout.y.source(y)) else {
                    return Change::None;
                };
                if self.zoom == MAX_ZOOM {
                    return self.fit();
                }
                self.center = (
                    (px as f64 + 0.5) / layout.x.total as f64,
                    (py as f64 + 0.5) / layout.y.total as f64,
                );
                self.zoom_in()
            }
        }
    }

    pub fn draw(&self, frame: &mut Frame) {
        let layout = self.layout(frame);
        frame.clear();
        self.controls(frame, &layout);
        let Layout { x, y, .. } = layout;
        for row in 0..y.visible {
            for col in 0..x.visible {
                let [r, g, b] = self
                    .image
                    .sample(x.crop + col, y.crop + row, x.total, y.total);
                let gray = ((77 * r + 150 * g + 29 * b + 128) >> 8) as u8;
                frame.set_gray(x.start + col, y.start + row, gray);
            }
        }
    }

    // Desktop RGB surfaces preserve the illustration's true colors even in
    // Dark or Sepia. Project through the same viewport used for hit testing.
    pub fn paint_color(
        &self,
        frame: &Frame,
        output: &mut [u32],
        stride: usize,
        (left, top, width, height): (usize, usize, usize, usize),
    ) {
        if stride == 0
            || width == 0
            || height == 0
            || width > stride.saturating_sub(left)
            || height > (output.len() / stride).saturating_sub(top)
        {
            return;
        }
        let Layout { x, y, .. } = self.layout(frame);
        for row in 0..height {
            let Some(sy) = y.source(row * frame.height() / height) else {
                continue;
            };
            let begin = (row + top) * stride + left;
            for (col, pixel) in output[begin..begin + width].iter_mut().enumerate() {
                if let Some(sx) = x.source(col * frame.width() / width) {
                    let [r, g, b] = self.image.sample(sx, sy, x.total, y.total);
                    *pixel = r << 16 | g << 8 | b;
                }
            }
        }
    }
}
