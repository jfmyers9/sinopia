//! Drive the real CLI and the X4 daily reader against opposite ends of a
//! private pseudo-terminal. No physical ports, discovery or real cards.
#![cfg(unix)]

use nix::{
    fcntl::{FcntlArg, OFlag, fcntl},
    pty::openpty,
    unistd::ttyname,
};
use sinopia_core::{Display, Frame, touch::Gesture};
use sinopia_esp32::x4::{
    Event,
    daily::{Host, Input, Reader, UsbSerial},
};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

// Keep each CLI child isolated from descriptors belonging to the other
// pseudo-terminal. The actual reader also has just one transfer at a time.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Station {
    master: File,
    armed: bool,
    opens: usize,
    closes: usize,
    replies: usize,
}

impl UsbSerial for Station {
    fn open(&mut self) -> io::Result<()> {
        assert!(!self.armed);
        self.opens += 1;
        self.armed = true;
        Ok(())
    }
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        assert!(self.armed);
        // Force fragmentation even on hosts with large tty queues.
        self.master.read(&mut buf[..137])
    }
    fn send(&mut self, msg: &[u8]) -> io::Result<()> {
        assert!(self.armed && msg.len() <= 64);
        if self.replies == 0 {
            self.master
                .write_all(b"X4 clock rtc-ready\r\nSNP1 0000000000000000 ACK 7\r\n")?;
        }
        self.replies += 1;
        self.master.write_all(msg)
    }
    fn close(&mut self) {
        assert!(self.armed);
        self.closes += 1;
        self.armed = false;
    }
}

impl Host for Station {
    fn usb(&mut self) -> Option<&mut dyn UsbSerial> {
        Some(self)
    }
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}

#[derive(Default)]
struct Panel(usize);
impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, _: &Frame) -> io::Result<()> {
        self.0 += 1;
        Ok(())
    }
}

fn tap(x: u16, y: u16) -> Input {
    Input::Reader(Event::Touch(Gesture::Tap(x, y)))
}
fn replay(reader: &mut Reader<'_>, screen: &mut Panel, host: &mut Station, inputs: &[Input]) {
    for &input in inputs {
        assert!(!reader.step(screen, input, host).unwrap());
    }
}

fn transfer(
    reader: &mut Reader<'_>,
    screen: &mut Panel,
    host: &mut Station,
    port: &Path,
    file: &Path,
    command: &str,
) -> std::process::Output {
    assert!(reader.usb_active() && reader.loading());
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_sinopia"))
        .arg(command)
        .arg(file)
        .arg("--port")
        .arg(port)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let before = screen.0;
    while reader.usb_active() && cmd.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(25) {
            let _ = cmd.kill();
            break;
        }
        replay(reader, screen, host, &[Input::Reader(Event::Poll)]);
        std::thread::sleep(Duration::from_micros(200));
    }
    let output = cmd.wait_with_output().unwrap();
    assert!(
        (1..=3).contains(&(screen.0 - before)),
        "unexpected redraw count {} for {command}: {output:?}",
        screen.0 - before
    );
    assert!(!host.armed && !reader.loading());
    assert!(host.replies >= 4);
    assert_eq!(host.opens, host.closes);
    output
}

#[test]
fn cli_to_card_preview_apply_and_cold_resume() {
    let _session = SERIAL.lock().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let card = tmp.path().join("card");
    fs::create_dir(&card).unwrap();
    fs::write(
        card.join("clock.epub"),
        include_bytes!("../../../examples/the-tide-clock.epub"),
    )
    .unwrap();
    let font = tmp.path().join("Reader-Regular.ttf");
    let bytes = if let Some(path) = std::env::var_os("SINOPIA_TEST_TTF") {
        fs::read(path).unwrap()
    } else {
        // A distinct file identity without changing the test font's glyphs.
        let mut fixture = sinopia_fonts::SANS.to_vec();
        fixture.extend_from_slice(&[0; 4]);
        fixture
    };
    fs::write(&font, &bytes).unwrap();

    let pty = openpty(None, None).unwrap();
    let port = ttyname(&pty.slave).unwrap();
    fcntl(&pty.master, FcntlArg::F_SETFL(OFlag::O_NONBLOCK)).unwrap();
    let mut host = Station {
        master: File::from(pty.master),
        armed: false,
        opens: 0,
        closes: 0,
        replies: 0,
    };
    let mut panel = Panel::default();
    let mut reader = Reader::open(&card, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    replay(
        &mut reader,
        &mut panel,
        &mut host,
        &[tap(128, 646), tap(240, 130), tap(420, 380)],
    );
    assert!(reader.reading());
    let position = reader.app().session().displayed().unwrap();
    let turns = reader.app().session().tools().totals().turns;
    assert_eq!(turns, 1);
    let defaults = [Input::Home, tap(350, 650), tap(240, 126)];
    replay(&mut reader, &mut panel, &mut host, &defaults);
    assert_eq!(host.opens, 0);
    replay(&mut reader, &mut panel, &mut host, &[tap(240, 672)]);
    let output = transfer(
        &mut reader,
        &mut panel,
        &mut host,
        &port,
        &font,
        "install-font",
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(host.replies, bytes.len().div_ceil(512) + 3);
    assert_eq!(
        fs::read(card.join("Sinopia/Fonts/Reader-Regular.ttf")).unwrap(),
        bytes
    );
    assert_eq!(reader.app().session().displayed(), Some(position));
    replay(&mut reader, &mut panel, &mut host, &[tap(240, 544)]);
    assert_eq!(reader.app().session().screen().settings().font, 2);
    assert!(reader.step(&mut panel, Input::Sleep, &mut host).unwrap());
    drop(reader);
    // Fresh boot catalog. Simulate cleared RAM without sharing a boot cache.
    let reboot = tmp.path().join("reboot");
    fs::rename(card, &reboot).unwrap();
    let mut reader = Reader::open(&reboot, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    assert_eq!(reader.app().session().displayed(), Some(position));
    let session = reader.app().session();
    assert!(reader.reading());
    assert_eq!(session.screen().settings().font, 2);
    assert_eq!(session.screen().anchor(), position);
    assert_eq!(session.tools().totals().turns, turns);
    assert_eq!(host.opens, 1);

    // Re-arm explicitly. Renaming the same content must not use a second slot.
    replay(&mut reader, &mut panel, &mut host, &defaults);
    replay(&mut reader, &mut panel, &mut host, &[tap(240, 672)]);
    let alias = tmp.path().join("Copy.ttf");
    fs::rename(font, &alias).unwrap();
    let output = transfer(
        &mut reader,
        &mut panel,
        &mut host,
        &port,
        &alias,
        "install-font",
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("(EXISTS)"),
        "{output:?}"
    );
    let fonts = reboot.join("Sinopia/Fonts");
    assert_eq!(fs::read_dir(&fonts).unwrap().count(), 1);
    assert_eq!(fs::read(fonts.join("Reader-Regular.ttf")).unwrap(), bytes);
    assert_eq!(host.opens, 2);
}

#[cfg(feature = "window")]
#[test]
fn sleep_image_sender_and_reader_agree_on_ink_orientation_and_persistence() {
    let _session = SERIAL.lock().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let pty = openpty(None, None).unwrap();
    let port = ttyname(&pty.slave).unwrap();
    fcntl(&pty.master, FcntlArg::F_SETFL(OFlag::O_NONBLOCK)).unwrap();
    let mut host = Station {
        master: File::from(pty.master),
        armed: false,
        opens: 0,
        closes: 0,
        replies: 0,
    };
    let mut panel = Panel::default();
    let image = root.join("picture with spaces.png");
    // The left column is black, the other two transparent. Portrait 3:5.
    let mut writer = png::Encoder::new(File::create(&image).unwrap(), 3, 5);
    writer.set_color(png::ColorType::GrayscaleAlpha);
    let mut writer = writer.write_header().unwrap();
    writer
        .write_image_data(&[0, 255, 0, 0, 0, 0].repeat(5))
        .unwrap();
    writer.finish().unwrap();

    let mut reader = Reader::open(root, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    replay(
        &mut reader,
        &mut panel,
        &mut host,
        &[
            tap(350, 650),
            tap(240, 424),
            tap(240, 360),
            tap(240, 724),
            tap(240, 724),
        ],
    );
    let output = transfer(
        &mut reader,
        &mut panel,
        &mut host,
        &port,
        &image,
        "install-sleep-image",
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!((host.opens, host.closes, host.replies), (1, 1, 97));
    assert!(!root.join("Sinopia/Fonts").exists());
    replay(&mut reader, &mut panel, &mut host, &[tap(240, 544)]);
    assert!(reader.step(&mut panel, Input::Sleep, &mut host).unwrap());
    let screen = reader.into_sleep_screen(&host);
    for y in 0..800 {
        assert_eq!(screen.gray_at(159, y), 0);
        assert_eq!(screen.gray_at(160, y), 255);
    }
    let mut reader = Reader::open(root, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    assert!(reader.step(&mut panel, Input::Sleep, &mut host).unwrap());
    assert_eq!(screen.pixels(), reader.into_sleep_screen(&host).pixels());
}

#[test]
fn diagnostics_export_is_explicit_private_and_preserves_the_saved_page() {
    use sinopia_esp32::x4::daily::diagnostics::Kind;
    use std::os::unix::fs::PermissionsExt;
    let _session = SERIAL.lock().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("card");
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("private-book.epub"),
        include_bytes!("../../../examples/the-tide-clock.epub"),
    )
    .unwrap();
    let pty = openpty(None, None).unwrap();
    let port = ttyname(&pty.slave).unwrap();
    fcntl(&pty.master, FcntlArg::F_SETFL(OFlag::O_NONBLOCK)).unwrap();
    let mut host = Station {
        master: File::from(pty.master),
        armed: false,
        opens: 0,
        closes: 0,
        replies: 0,
    };
    let mut panel = Panel::default();
    let mut reader = Reader::open(&root, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    let settings = [Input::Home, tap(350, 650), tap(240, 424), tap(240, 758)];
    replay(&mut reader, &mut panel, &mut host, &settings);
    assert!(!reader.diagnostics_enabled());
    replay(&mut reader, &mut panel, &mut host, &[tap(240, 143)]);
    assert!(reader.diagnostics_enabled());
    replay(
        &mut reader,
        &mut panel,
        &mut host,
        &[Input::Home, tap(128, 646), tap(240, 130), tap(420, 380)],
    );
    assert!(reader.reading());
    let position = reader.app().session().displayed().unwrap();
    let turns = reader.app().session().tools().totals().turns;
    // One real virtual-card checkpoint, then a mix of persisted and
    // buffered hardware measurements on the next cold start.
    reader.record_diagnostic(Kind::Battery, [1, 85, 0, 1_800_000_000]);
    assert!(reader.step(&mut panel, Input::Sleep, &mut host).unwrap());
    reader.into_sleep_screen(&host);
    let mut reader = Reader::open(&root, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    assert!(reader.diagnostics_enabled());
    reader.record_diagnostic(Kind::Boot, [8, 3, 1_800_028_800, 0]);
    reader.record_diagnostic(Kind::Battery, [0, 84, 0, 1_800_028_800]);
    for _ in 0..64 {
        reader.record_diagnostic(Kind::Turn, [1500, 1000, 1, 0]);
    }
    reader.record_diagnostic(Kind::Touch, [1, 2, 0, 0]);
    replay(&mut reader, &mut panel, &mut host, &settings);
    assert_eq!(host.opens, 0);
    let export = tap(240, 230);
    replay(&mut reader, &mut panel, &mut host, &[export]);
    let file = tmp.path().join("report.csv");
    let output = transfer(
        &mut reader,
        &mut panel,
        &mut host,
        &port,
        &file,
        "export-diagnostics",
    );
    assert!(output.status.success(), "{output:?}");
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.starts_with("elapsed_ms,event,a,b,c,d\n"));
    assert!(text.contains(",Battery,1,85,0,1800000000\n"));
    assert!(text.contains(",Boot,8,3,1800028800,0\n"));
    assert!(text.contains(",Touch,1,2,0,0\n"));
    assert_eq!(text.matches(",Turn,1500,1000,1,0\n").count(), 64);
    assert!(!text.contains("private-book"));
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o077, 0);
    assert_eq!(reader.app().session().displayed(), Some(position));
    assert_eq!(reader.app().session().tools().totals().turns, turns);

    // Close export, turn off, confirm deletion, then export just the header.
    replay(
        &mut reader,
        &mut panel,
        &mut host,
        &[
            tap(240, 724),
            tap(240, 143),
            tap(240, 317),
            tap(240, 230),
            export,
        ],
    );
    assert!(!reader.diagnostics_enabled());
    let empty = tmp.path().join("empty.csv");
    let output = transfer(
        &mut reader,
        &mut panel,
        &mut host,
        &port,
        &empty,
        "export-diagnostics",
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read(&empty).unwrap(), b"elapsed_ms,event,a,b,c,d\n");
    assert_eq!(host.opens, 2);
    assert!(reader.step(&mut panel, Input::Sleep, &mut host).unwrap());
    reader.into_sleep_screen(&host);
    let mut reader = Reader::open(&root, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    assert!(!reader.diagnostics_enabled());
    assert_eq!(reader.app().session().displayed(), Some(position));
    assert_eq!(reader.app().session().tools().totals().turns, turns);
}
