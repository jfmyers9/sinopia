//! Host-selectable font bytes. The fonts are covered by fonts/LICENSE.
#![no_std]

pub static SERIF: &[u8] = include_bytes!("../fonts/LiberationSerif-Regular.ttf");
pub static SANS: &[u8] = include_bytes!("../fonts/LiberationSans-Regular.ttf");
