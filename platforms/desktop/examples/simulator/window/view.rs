//! All rectangles and pointer coordinates are physical pixels. Only the
//! host controls scale with DPI. The adapter always keeps its panel size.
use crate::{Device, Key};
use sinopia_core::{Frame, TextReader, TextStyle, View};
use std::io;
use winit::dpi::{PhysicalPosition, PhysicalSize};

// Relative widths leave the SD Next target over the midpoint and reserve
// room for the full service name even at the smallest window size.
type Button = (Key, &'static str, usize);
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

pub(super) struct Layout {
    width: usize,
    height: usize,
    bar: usize,
    buttons: &'static [Button],
}

impl Layout {
    pub fn new(device: Device, size: PhysicalSize<u32>, scale: f64) -> Self {
        let height = size.height as usize;
        Self {
            width: size.width as usize,
            height,
            bar: ((56.0 * scale).round() as usize).min(height / 3),
            buttons: if device.is_kindle() { KINDLE } else { SD },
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
            let (fw, fh) = (frame.width(), frame.height());
            let w = width.min(height * fw / fh).max(1);
            let h = height.min(width * fh / fw).max(1);
            for y in 0..h {
                let start = ((height - h) / 2 + y) * width + (width - w) / 2;
                for (x, pixel) in pixels[start..start + w].iter_mut().enumerate() {
                    *pixel = u32::from(frame.gray_at(x * fw / w, y * fh / h)) * 0x010101;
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
