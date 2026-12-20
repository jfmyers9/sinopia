//! Native Mono1 bytes for the independent desktop comparison.
use sinopia_esp32::waveshare::{Scene, framebuffer};
use std::io::{self, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = io::stdout().lock();
    if std::env::args().nth(1).as_deref() == Some("waveshare") {
        let mut frame = framebuffer()?;
        for scene in Scene::SEQUENCE {
            scene.render(&mut frame, |_| {})?;
            out.write_all(frame.pixels())?;
        }
    } else {
        let frame = sinopia_esp32::render_sample(|_| {})?;
        out.write_all(frame.pixels())?;
    }
    Ok(())
}
