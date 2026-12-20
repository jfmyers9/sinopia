//! Native Mono1 bytes for the independent desktop comparison.
use std::io::{self, Write};

fn main() {
    let frame = sinopia_esp32::render_sample(|_| {}).expect("render sample");
    io::stdout().lock().write_all(frame.pixels()).unwrap();
}
