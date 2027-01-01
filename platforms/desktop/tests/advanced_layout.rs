//! Compare the daily X4 editor and desktop export at the same body geometry.
use sinopia_core::{Display, Frame, touch::Gesture};
use sinopia_esp32::{
    waveshare::Button,
    x4::{
        Event,
        daily::{Host, Input, Reader},
    },
};
use std::{fs, io, process::Command};

struct Offline;
impl Host for Offline {
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}
impl Display for Offline {
    type Error = io::Error;
    fn present(&mut self, _: &Frame) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn advanced_layout_matches_x4_body_pixels() {
    let card = tempfile::tempdir().unwrap();
    let path = card.path().join("book.epub");
    fs::write(
        &path,
        include_bytes!("../../../examples/the-tide-clock.epub"),
    )
    .unwrap();
    let mut x4 = Reader::open(card.path(), &mut Offline).unwrap();
    x4.start(&mut Offline).unwrap();
    let select = Input::Reader(Event::Button(Button::Middle));
    let tap = |x, y| Input::Reader(Event::Touch(Gesture::Tap(x, y)));
    let seq = [
        select,
        select,
        select,
        tap(388, 475), // Book settings
        tap(380, 480), // Justify
        tap(240, 608), // Advanced
        tap(420, 128),
        tap(240, 192),
        tap(420, 256),
        tap(240, 320),
        tap(420, 384),
        tap(420, 448), // Auto to fixed zero
        tap(420, 448), // 1 px, matching the desktop export
        tap(420, 512),
        tap(420, 576),
        tap(340, 748), // Done
        tap(340, 748), // Apply
    ];
    for e in seq {
        assert!(!x4.step(&mut Offline, e, &mut Offline).unwrap());
    }
    assert!(x4.reading());
    let session = x4.app().session();
    assert_eq!(session.tools().totals().turns, 0);
    assert!(session.reader().justified());
    assert!(session.reader().layout_options().bold);
    assert_eq!(session.reader().layout_options().indent, 1);
    // The daily footer reserves a minimum of 54 pixels even when the
    // requested bottom margin is smaller. It has no desktop equivalent.
    let pgm = Command::new(env!("CARGO_BIN_EXE_sinopia"))
        .args([
            "--profile",
            "x4-pro",
            "--pixel-format",
            "mono1",
            "--typeface",
            "serif",
            "--font-size",
            "24",
            "--line-gap",
            "6",
            "--margin",
            "30",
            "--margin-left",
            "31",
            "--margin-right",
            "29",
            "--margin-top",
            "31",
            "--margin-bottom",
            "54",
            "--paragraph-gap",
            "1",
            "--indent",
            "1",
            "--bold",
            "--hyphenate",
            "--justify",
            "--output",
            "-",
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(
        pgm.status.success(),
        "{}",
        String::from_utf8_lossy(&pgm.stderr)
    );
    let bytes = pgm.stdout.strip_prefix(b"P5\n480 800\n255\n").unwrap();
    assert_eq!(bytes.len(), 480 * 800);
    let frame = x4.app().frame();
    for (i, &pixel) in bytes[..480 * 752].iter().enumerate() {
        assert_eq!(pixel, frame.gray_at(i % 480, i / 480), "pixel {i}");
    }
}
