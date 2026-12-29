//! One page's regular-face ink, discarded before presentation. Layout,
//! kerning and word hit testing always use the original font metrics.
use super::{Frame, PixelFormat, Typeface};
use ab_glyph::{Glyph, OutlinedGlyph, ScaleFont};
use alloc::vec::Vec;

const SLOTS: usize = 64;
const SIDE: usize = 32;

#[derive(Default)]
struct Mask {
    id: u16,
    phase: u32,
    left: i16,
    top: i16,
    height: u8,
    rows: [u32; SIDE],
}

const _: () = assert!(size_of::<Mask>() * SLOTS <= 9 * 1024);

#[derive(Default)]
pub(super) struct Ink(Vec<Mask>);

impl Ink {
    pub fn new(format: PixelFormat) -> Self {
        let mut slots = Vec::new();
        if format == PixelFormat::Mono1 && slots.try_reserve_exact(SLOTS).is_ok() {
            slots.resize_with(SLOTS, Mask::default);
        }
        Self(slots)
    }

    /// Only for the reader's regular face at body scale and integer x.
    /// Different fractional baselines must never share a raster. A height
    /// of zero means the slot is empty. Return any uncached outline for
    /// ordinary drawing so oversized glyphs only need one font lookup.
    pub fn paint_or_outline(
        &mut self,
        frame: &mut Frame,
        font: &Typeface<'_>,
        glyph: Glyph,
        bold_dx: i32,
    ) -> Option<OutlinedGlyph> {
        let id = glyph.id.0;
        let Some(mask) = self.0.get_mut(id as usize % SLOTS) else {
            return font.outline_glyph(glyph);
        };
        let x = glyph.position.x as i32;
        let y = glyph.position.y as i32;
        let phase = (glyph.position.y - y as f32).to_bits();
        if mask.height == 0 || mask.id != id || mask.phase != phase {
            let outline = font.outline_glyph(glyph)?;
            let bounds = outline.px_bounds();
            let height = bounds.height() as usize;
            if bounds.width() > SIDE as f32 || height > SIDE {
                return Some(outline);
            }
            let Ok(left) = i16::try_from(bounds.min.x as i32 - x) else {
                return Some(outline);
            };
            let Ok(top) = i16::try_from(bounds.min.y as i32 - y) else {
                return Some(outline);
            };
            mask.id = id;
            mask.phase = phase;
            mask.left = left;
            mask.top = top;
            mask.height = height as u8;
            mask.rows[..height].fill(0);
            outline.draw(|dx, dy, coverage| {
                if coverage >= crate::frame::MONO_INK {
                    mask.rows[dy as usize] |= 1 << dx;
                }
            });
        }
        for (dy, &row) in mask.rows[..mask.height as usize].iter().enumerate() {
            let mut bits = row;
            let py = y + i32::from(mask.top) + dy as i32;
            while bits != 0 {
                let px = x + i32::from(mask.left) + bits.trailing_zeros() as i32;
                frame.blend_black(px, py, 1.0);
                if bold_dx != 0 {
                    frame.blend_black(px + bold_dx, py, 1.0);
                }
                bits &= bits - 1;
            }
        }
        None
    }
}
