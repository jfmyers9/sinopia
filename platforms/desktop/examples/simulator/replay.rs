//! Scripted input uses the same blocking Display boundary as the window.
//! Each successful presentation can be inspected without a window server.
use super::{Device, Key, invalid, run};
use sinopia_core::{
    Display, Frame, PixelFormat,
    touch::{Direction, Gesture},
};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::Path,
};

// Gestures use panel pixels independent of native window size. As with a
// native release, suppress out-of-panel points before the adapter sees them.
fn gesture(token: &str) -> Option<Gesture> {
    let (kind, arg) = token.split_once(':')?;
    if kind == "swipe" {
        return Some(Gesture::Swipe(match arg {
            "left" => Direction::Left,
            "right" => Direction::Right,
            "up" => Direction::Up,
            "down" => Direction::Down,
            _ => return None,
        }));
    }
    let (x, y) = arg.split_once(',')?;
    let (x, y) = (x.parse().ok()?, y.parse().ok()?);
    match kind {
        "tap" => Some(Gesture::Tap(x, y)),
        "hold" => Some(Gesture::Hold(x, y)),
        _ => None,
    }
}

pub fn parse(script: &str) -> io::Result<Vec<Key>> {
    let mut keys = Vec::new();
    for key in script.split_whitespace() {
        keys.push(match key {
            drag if drag.starts_with("drag:") => {
                let mut coords = drag[5..].split(',');
                let mut coord = || {
                    coords
                        .next()
                        .and_then(|c| c.parse::<u16>().ok())
                        .ok_or_else(|| invalid("Expected drag:x,y,x,y"))
                };
                let points = Key::Drag((coord()?, coord()?), (coord()?, coord()?));
                if coords.next().is_some() {
                    return Err(invalid("Expected drag:x,y,x,y"));
                }
                points
            }
            "up" => Key::Up,
            "down" => Key::Down,
            "left" => Key::Left,
            "right" => Key::Right,
            "select" => Key::Select,
            "back" => Key::Back,
            "menu" => Key::Menu,
            "home" => Key::Home,
            "hold-home" => Key::HoldHome,
            "idle" => Key::Idle,
            "power" => Key::Power,
            "sleep" => Key::Sleep,
            "wake" => Key::Wake,
            #[cfg(feature = "networking")]
            "connect" => Key::Connect,
            #[cfg(feature = "networking")]
            "input" => {
                // Never put account values in process arguments or accept
                // echoed interactive input. Only test fixtures use this path.
                use std::io::{IsTerminal, Read};
                let stdin = io::stdin();
                if stdin.is_terminal() {
                    return Err(invalid("Replay input requires a pipe"));
                }
                keys.extend(input_line(stdin.lock().take(2049))?.chars().map(Key::Text));
                continue;
            }
            _ => {
                Key::Touch(gesture(key).ok_or_else(|| invalid("Unknown simulator gesture or key"))?)
            }
        });
    }
    Ok(keys)
}

#[cfg(feature = "networking")]
fn input_line(mut source: impl std::io::BufRead) -> io::Result<String> {
    let mut line = String::new();
    source.read_line(&mut line)?;
    if line.pop() != Some('\n') || line.chars().any(char::is_control) {
        return Err(invalid("Expected a single line of replay text"));
    }
    Ok(line)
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
    let (width, height) = device.dimensions();
    if device != Device::X4Daily
        && keys.iter().any(|k| {
            matches!(
                k,
                Key::Idle | Key::Home | Key::HoldHome | Key::Power | Key::Drag(..)
            )
        })
    {
        return Err(invalid("Home, Power, idle and drag require x4-daily"));
    }
    if !matches!(device, Device::X4Pro | Device::X4Daily)
        && keys.iter().any(|k| matches!(k, Key::Sleep | Key::Wake))
    {
        return Err(invalid("Sleep and wake require the X4 Pro profile"));
    }
    if keys.iter().any(|key| {
        matches!(key,
        Key::Touch(Gesture::Tap(x,y) | Gesture::Hold(x,y)) if *x>=width || *y>=height)
        || matches!(key, Key::Drag((x,y),(a,b)) if *x>=width || *y>=height || *a>=width || *b>=height || (x.abs_diff(*a)<=10 && y.abs_diff(*b)<=10))
    }) {
        return Err(invalid("Touch is outside the simulated panel"));
    }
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
    #[cfg(feature = "networking")]
    fn replay_rejects_truncated_input_and_redacts_text() {
        assert!(input_line(&b"truncated"[..]).is_err());
        assert!(input_line(&b"line\tbreak\n"[..]).is_err());
        assert_eq!(input_line(&b"with spaces\n"[..]).unwrap(), "with spaces");
        assert_eq!(format!("{:?}", Key::Text('q')), "Text(redacted)");
    }

    #[test]
    fn gesture_coordinates_are_panel_pixels() {
        assert_eq!(
            parse("tap:35,47 hold:120,210 swipe:left").unwrap(),
            [
                Key::Touch(Gesture::Tap(35, 47)),
                Key::Touch(Gesture::Hold(120, 210)),
                Key::Touch(Gesture::Swipe(Direction::Left))
            ]
        );
        for bad in [
            "hold:1",
            "tap:-1,0",
            "tap:65536,4",
            "swipe:near",
            "hold:1,2,3",
        ] {
            assert!(parse(bad).is_err());
        }
        let card = tempfile::tempdir().unwrap();
        crate::card::prepare(card.path(), None).unwrap();
        for device in [Device::X4Pro, Device::Waveshare, Device::Pw5, Device::Pw6] {
            let (w, h) = device.dimensions();
            for point in [Gesture::Tap(w, 0), Gesture::Hold(0, h)] {
                let error =
                    play(device, card.path(), vec![Key::Touch(point)], None, None).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            }
        }
    }

    #[test]
    fn daily_drag_and_keys_save_a_range_without_turning() {
        let card = tempfile::tempdir().unwrap();
        crate::card::prepare(card.path(), None).unwrap();
        let steps = parse(
            "select select down hold:110,50 drag:170,65,225,50 drag:86,30,45,50 down tap:216,120",
        )
        .unwrap();
        play(Device::X4Daily, card.path(), steps, None, None).unwrap();
        let state = card.path().join("Sinopia");
        assert_eq!(
            fs::read_to_string(state.join("9ad7e5a436520384.position")).unwrap(),
            "2:1:0"
        );
        let path = fs::read_dir(state.join("annotations"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert!(
            fs::read(path)
                .unwrap()
                .windows(10)
                .any(|s| s == b"Green Buoy")
        );
        assert!(parse("drag:10,50,200").is_err());
        assert!(parse("drag:10,50,200,20,30").is_err());
        for (profile, token) in [
            (Device::X4Daily, "drag:10,50,480,70"),
            (Device::X4Pro, "drag:10,50,140,70"),
        ] {
            assert!(play(profile, card.path(), parse(token).unwrap(), None, None).is_err());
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
