//! Host-selectable font bytes. The fonts are covered by fonts/LICENSE.
#![no_std]

// Give the array itself a symbol. When only the slice was a static, the
// Xtensa linker kept a separate anonymous font in multiple codegen units.
macro_rules! font {
    ($file:literal) => {{
        static BYTES: [u8; include_bytes!($file).len()] = *include_bytes!($file);
        &BYTES
    }};
}

pub static SERIF: &[u8] = font!("../fonts/LiberationSerif-Regular.ttf");
pub static SANS: &[u8] = font!("../fonts/LiberationSans-Regular.ttf");
