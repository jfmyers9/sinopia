//! Emit six native frames for verify.py. All saves live in this process.
use sinopia_core::{
    BookId, Display, Frame, PixelFormat, ProgressStore, ReadingPosition,
    controls::Command::{Back, Menu, Right, Select},
};
use sinopia_kindle::{Host, PW5, PW6};
use sinopia_reader::Limits;
use std::{
    convert::Infallible,
    env,
    io::{self, Write},
};

const BOOK: &[u8] = include_bytes!("../../../examples/the-tide-clock.epub");
const FONT: &[u8] = include_bytes!("../../desktop/assets/fonts/LiberationSerif-Regular.ttf");

struct Output<W>(W);

impl<W: Write> Display for Output<W> {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.0.write_all(frame.pixels())
    }
}

#[derive(Default)]
struct Saves {
    position: Option<(BookId, ReadingPosition)>,
    size: Option<(BookId, u16)>,
}

impl ProgressStore for Saves {
    type Error = Infallible;
    fn load(&self, book: BookId) -> Result<Option<ReadingPosition>, Infallible> {
        Ok(self.position.filter(|p| p.0 == book).map(|p| p.1))
    }
    fn save(&mut self, book: BookId, position: ReadingPosition) -> Result<(), Infallible> {
        self.position = Some((book, position));
        Ok(())
    }
}

impl Host for Saves {
    fn load_size(&self, book: BookId) -> Result<Option<u16>, Infallible> {
        Ok(self.size.filter(|p| p.0 == book).map(|p| p.1))
    }
    fn save_size(&mut self, book: BookId, size: u16) -> Result<(), Infallible> {
        self.size = Some((book, size));
        Ok(())
    }
}

fn main() -> Result<(), sinopia_kindle::Error<io::Error, Infallible>> {
    let mut args = env::args().skip(1);
    let profile = match args.next().as_deref() {
        Some("pw5") => PW5,
        Some("pw6") => PW6,
        _ => panic!("expected pw5 or pw6"),
    };
    let width = usize::from(profile.width);
    let (format, stride) = match args.next().as_deref() {
        Some("gray8") => (PixelFormat::Gray8, width),
        Some("mono1") => (PixelFormat::Mono1, width.div_ceil(8)),
        _ => panic!("expected gray8 or mono1"),
    };
    let limits = Limits {
        format,
        frame_bytes: stride * usize::from(profile.height),
        ..Limits::embedded()
    };
    let mut output = Output(io::stdout().lock());
    let mut saves = Saves::default();
    let commands = [Right, Menu, Right, Select, Back];
    let anchor = profile.run(BOOK, FONT, &limits, &mut output, &mut saves, commands)?;
    assert_eq!(anchor.chapter, Some(1));
    assert_eq!(saves.position.map(|p| p.1), Some(anchor));
    assert_eq!(saves.size.map(|p| p.1), Some(profile.font_size + 1));
    let resumed = profile.run(BOOK, FONT, &limits, &mut output, &mut saves, [Back])?;
    assert_eq!(resumed, anchor);
    Ok(())
}
