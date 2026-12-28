//! All rectangles and pointer coordinates are physical pixels. Only the
//! host controls scale with DPI. The adapter always keeps its panel size.
use crate::{Device, Key};
use sinopia_core::{Frame, TextReader, TextStyle, View};
use std::io;
use winit::dpi::{PhysicalPosition, PhysicalSize};

// Relative widths leave the SD Next target over the midpoint and reserve
// room for the full service name even at the smallest window size.
type Button = (Key, &'static str, usize);
const DAILY: &[Button] = &[
    (Key::Up, "Prev", 5),
    (Key::Select, "Select", 6),
    (Key::Down, "Next", 5),
    (Key::Back, "Back", 5),
    (Key::Menu, "Light", 5),
    (Key::Home, "Home", 5),
    (Key::Power, "Power", 5),
];
const SD: &[Button] = &[
    (Key::Up, "Prev", 6),
    (Key::Select, "Select", 6),
    (Key::Down, "Next", 10),
    (Key::Back, "Back", 5),
    (Key::Menu, "Tools", 5),
    #[cfg(feature = "networking")]
    (Key::Connect, "BookOrbit", 8),
];
const KINDLE: &[Button] = &[
    (Key::Left, "Left", 5),
    (Key::Up, "Up", 5),
    (Key::Select, "Select", 5),
    (Key::Down, "Down", 5),
    (Key::Right, "Right", 5),
    (Key::Back, "Back", 5),
    (Key::Menu, "Menu", 5),
    #[cfg(feature = "networking")]
    (Key::Connect, "BookOrbit", 8),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Layout {
    width: usize,
    height: usize,
    bar: usize,
    buttons: &'static [Button],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Viewport {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    pub frame: (usize, usize),
}

impl Viewport {
    // Both the blit and the hit test sample the same source pixel.
    fn sample(self, x: usize, y: usize) -> (usize, usize) {
        (
            x * self.frame.0 / self.width,
            y * self.frame.1 / self.height,
        )
    }

    pub fn pixel(self, point: PhysicalPosition<f64>) -> Option<(u16, u16)> {
        if !(self.left as f64..(self.left + self.width) as f64).contains(&point.x)
            || !(self.top as f64..(self.top + self.height) as f64).contains(&point.y)
        {
            return None;
        }
        let (x, y) = self.sample(point.x as usize - self.left, point.y as usize - self.top);
        Some((x as u16, y as u16))
    }
}

impl Layout {
    pub fn daily(&self) -> bool {
        self.buttons == DAILY
    }

    pub fn new(device: Device, size: PhysicalSize<u32>, scale: f64) -> Self {
        let height = size.height as usize;
        Self {
            width: size.width as usize,
            height,
            bar: ((56.0 * scale).round() as usize).min(height / 3),
            buttons: if device == Device::X4Daily {
                DAILY
            } else if device.is_kindle() {
                KINDLE
            } else {
                SD
            },
        }
    }

    pub fn viewport(&self, frame: &Frame) -> Viewport {
        let (fw, fh) = (frame.width(), frame.height());
        let area = self.height - self.bar;
        let width = self.width.min(area * fw / fh).max(1);
        let height = area.min(self.width * fh / fw).max(1);
        Viewport {
            left: (self.width - width) / 2,
            top: (area - height) / 2,
            width,
            height,
            frame: (fw, fh),
        }
    }

    fn edge(&self, index: usize) -> usize {
        if !cfg!(feature = "networking") {
            return (self.width * index).div_ceil(self.buttons.len());
        }
        let units = |buttons: &[Button]| buttons.iter().map(|b| b.2).sum::<usize>();
        (self.width * units(&self.buttons[..index])).div_ceil(units(self.buttons))
    }

    pub fn hit(&self, point: PhysicalPosition<f64>) -> Option<Key> {
        if !(0.0..self.width as f64).contains(&point.x)
            || !((self.height - self.bar) as f64..self.height as f64).contains(&point.y)
        {
            return None;
        }
        self.buttons
            .iter()
            .enumerate()
            .find(|(i, _)| point.x < self.edge(i + 1) as f64)
            .map(|(_, button)| button.0)
    }

    // Toolbar slop scales with the native control, independently of the
    // resolution and aspect ratio of the simulated panel.
    pub fn within_button(
        &self,
        start: PhysicalPosition<f64>,
        point: PhysicalPosition<f64>,
        key: Key,
    ) -> bool {
        let limit = (self.bar / 5).max(3) as f64;
        (point.x - start.x).abs().max((point.y - start.y).abs()) <= limit
            && self.hit(point) == Some(key)
    }

    pub fn draw(
        &self,
        pixels: &mut [u32],
        frame: Option<&Frame>,
        hover: Option<Key>,
        labels: &mut Labels,
    ) -> io::Result<()> {
        let width = self.width;
        let height = self.height - self.bar;
        pixels.fill(0x191d20);
        if let Some(frame) = frame {
            // Nearest neighbour preserves individual grays and Mono1 values.
            let view = self.viewport(frame);
            for y in 0..view.height {
                let start = (view.top + y) * width + view.left;
                for (x, pixel) in pixels[start..start + view.width].iter_mut().enumerate() {
                    let (sx, sy) = view.sample(x, y);
                    *pixel = u32::from(frame.gray_at(sx, sy)) * 0x010101;
                }
            }
        }

        let count = self.buttons.len();
        let size = (self.bar / 4).min(width / count / 4).min(48) as u16;
        if size < 8 {
            return Ok(());
        }
        if labels.size != size {
            *labels = Labels::new(self.buttons, size)?;
        }
        let gap = usize::from(size / 6);
        for (index, &(key, _, _)) in self.buttons.iter().enumerate() {
            let left = self.edge(index) + gap;
            let right = self.edge(index + 1) - gap;
            let color = if hover == Some(key) {
                0x346b65
            } else if key == Key::Connect {
                0x196055
            } else if key == Key::Select {
                0x2b4948
            } else {
                0x31383e
            };
            for y in height + gap * 2..self.height - gap * 2 {
                pixels[y * width + left..y * width + right].fill(color);
            }
            let (mask, ink_width) = &labels.masks[index];
            let x0 = left + (right - left).saturating_sub(*ink_width) / 2;
            let y0 = height + (self.bar - mask.height()) / 2;
            for y in 0..mask.height() {
                for x in 0..(*ink_width).min(right - x0) {
                    let alpha = u32::from(255 - mask.gray_at(x, y));
                    if alpha != 0 {
                        let channel = |c| c + (255 - c) * alpha / 255;
                        pixels[(y0 + y) * width + x0 + x] = channel(color >> 16) << 16
                            | channel(color >> 8 & 255) << 8
                            | channel(color & 255);
                    }
                }
            }
        }
        Ok(())
    }
}

// Cache the small text masks across redraws. Use the shared bundled face,
// independent of which font the simulated reader has selected.
#[derive(Default)]
pub(super) struct Labels {
    size: u16,
    masks: Vec<(Frame, usize)>,
}

impl Labels {
    fn new(buttons: &[Button], size: u16) -> io::Result<Self> {
        let style = TextStyle {
            font_size: size,
            margin: 0,
            line_gap: 0,
        };
        let mut masks = Vec::with_capacity(buttons.len());
        for &(_, text, _) in buttons {
            let mut mask =
                Frame::new(5 * size, size * 5 / 4, 5 * 48 * 60).map_err(io::Error::other)?;
            let reader = TextReader::new(text, sinopia_fonts::SANS, &mask, style)
                .map_err(io::Error::other)?;
            debug_assert_eq!(reader.page_text(), text);
            reader.render(&mut mask);
            let width = (0..mask.width())
                .rfind(|&x| (0..mask.height()).any(|y| mask.gray_at(x, y) < 255))
                .map_or(0, |x| x + 1);
            masks.push((mask, width));
        }
        Ok(Self { size, masks })
    }
}
