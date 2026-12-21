//! Scripted input uses the same blocking Display boundary as the window.
//! Each successful presentation can be inspected without a window server.
use super::{Device, Key, invalid, run};
use sinopia_core::{Display, Frame, PixelFormat};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::Path,
};

pub fn parse(script: &str) -> io::Result<Vec<Key>> {
    script
        .split_whitespace()
        .map(|key| match key {
            "up" => Ok(Key::Up),
            "down" => Ok(Key::Down),
            "left" => Ok(Key::Left),
            "right" => Ok(Key::Right),
            "select" => Ok(Key::Select),
            "back" => Ok(Key::Back),
            #[cfg(feature = "networking")]
            "connect" => Ok(Key::Connect),
            "menu" => Ok(Key::Menu),
            _ => Err(invalid(format!("Unknown simulator key {key:?}"))),
        })
        .collect()
}

fn write_pgm(frame: &Frame, mut out: impl Write) -> io::Result<()> {
    writeln!(out, "P5\n{} {}\n255", frame.width(), frame.height())?;
    match frame.format() {
        PixelFormat::Gray8 => out.write_all(frame.pixels())?,
        PixelFormat::Mono1 => {
            let mut row = vec![0; frame.width()];
            for y in 0..frame.height() {
                for (x, byte) in row.iter_mut().enumerate() {
                    *byte = frame.gray_at(x, y);
                }
                out.write_all(&row)?;
            }
        }
    }
    out.flush()
}

struct Panel<'a> {
    frames: Option<&'a Path>,
    fail: Option<u64>,
    count: u64,
}

impl Display for Panel<'_> {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        let next = self.count + 1;
        if self.fail == Some(next) {
            return Err(io::Error::other(format!(
                "Injected display failure at frame {next}"
            )));
        }
        if let Some(dir) = self.frames {
            let file = File::create_new(dir.join(format!("{next:04}.pgm")))?;
            write_pgm(frame, BufWriter::new(file))?;
        }
        self.count = next;
        println!(
            "Frame {next} {}x{} {:?}",
            frame.width(),
            frame.height(),
            frame.format()
        );
        Ok(())
    }
}

pub fn play(
    device: Device,
    root: &Path,
    keys: Vec<Key>,
    frames: Option<&Path>,
    fail: Option<u64>,
) -> io::Result<()> {
    if let Some(dir) = frames {
        // Keep captures out of the card's strict Books/Sinopia layout.
        let path = std::path::absolute(dir)?;
        if let Some(parent) = path.parent()
            && parent.canonicalize()?.starts_with(root.canonicalize()?)
        {
            return Err(invalid(
                "Choose a frames directory outside the virtual card",
            ));
        }
        fs::create_dir(dir)?;
    }
    let mut panel = Panel {
        frames,
        fail,
        count: 0,
    };
    drive(device, root, &mut panel, keys)?;
    if fail.is_some() {
        return Err(invalid("Requested display failure was never reached"));
    }
    Ok(())
}

pub fn drive(
    device: Device,
    root: &Path,
    panel: &mut impl Display<Error = io::Error>,
    keys: Vec<Key>,
) -> io::Result<()> {
    let mut keys = keys.into_iter();
    run(device, root, panel, &mut keys)?;
    if keys.len() != 0 {
        return Err(invalid("Reader exited before the last scripted command"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_must_not_break_card_reuse() {
        let card = tempfile::tempdir().unwrap();
        for dir in [
            "frames",
            "Books/frames",
            "Books/../frames",
            "Sinopia/frames",
        ] {
            crate::card::prepare(card.path(), None).unwrap();
            let frames = card.path().join(dir);
            let result = play(Device::X4Pro, card.path(), vec![], Some(&frames), None);
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
            assert!(!frames.exists());
        }
    }

    #[test]
    fn reject_typos_before_running_any_commands() {
        assert!(parse("down selec").is_err());
        assert!(parse("").unwrap().is_empty());
        assert_eq!(
            parse("up\nback menu").unwrap(),
            [Key::Up, Key::Back, Key::Menu]
        );
    }

    #[test]
    fn odd_width_pgm_ignores_mono_padding_and_preserves_gray() {
        for format in [PixelFormat::Mono1, PixelFormat::Gray8] {
            let mut frame = Frame::with_format(3, 2, format, 6).unwrap();
            frame.clear();
            frame.set_gray(0, 0, 0);
            frame.set_gray(2, 1, 0);
            let mut bytes = Vec::new();
            write_pgm(&frame, &mut bytes).unwrap();
            assert_eq!(bytes, b"P5\n3 2\n255\n\0\xff\xff\xff\xff\0");
        }
    }
}
