use super::{
    arguments, font,
    protocol::{self, Error, Link},
    serial,
};
use std::{
    cell::Cell,
    collections::VecDeque,
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

const TAG: u64 = 0x123abcdef;
const PREFIX: &str = "SNP1 0000000123abcdef ";
const FONT: &[u8] = b"abcdefghijkl";

// Scripted full-duplex link. Each completed command unlocks exactly one
// reply. No test discovers devices, opens a serial port or touches a tty.
#[derive(Default)]
struct Script {
    replies: VecDeque<Vec<u8>>,
    input: VecDeque<u8>,
    output: Vec<u8>,
    lines: Vec<String>,
    split: usize,
    interrupt: bool,
    fail_at: Option<usize>,
    written: usize,
    percent: Cell<usize>,
    eof: bool,
    cancel_after: usize,
    cancel_during_final_poll: bool,
    cancel: Rc<Cell<bool>>,
}

impl Script {
    fn new(replies: &[&str]) -> Self {
        Self {
            replies: replies
                .iter()
                .map(|s| format!("{PREFIX}{s}\r\n").into_bytes())
                .collect(),
            split: 3,
            ..Self::default()
        }
    }
    fn run(&mut self) -> Result<(), Error> {
        protocol::install(self, TAG, "Read.ttf", FONT, &|| false)
    }
}

impl Link for Script {
    fn progress(&self, percent: usize) {
        assert!(percent > self.percent.replace(percent));
    }
    fn wait(&mut self, writing: bool, timeout: Duration) -> io::Result<()> {
        assert!(timeout <= Duration::from_millis(100));
        if std::mem::take(&mut self.interrupt) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if self.cancel_during_final_poll && self.lines.last().is_some_and(|s| s == "END") {
            self.cancel.set(true);
        }
        if !writing && self.input.is_empty() && !self.eof {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}

impl Write for Script {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert!(self.input.is_empty(), "request before consuming reply");
        if self.fail_at == Some(self.written) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let n = bytes.len().min(7);
        self.written += n;
        self.output.extend_from_slice(&bytes[..n]);
        if self.output.last() == Some(&b'\n') {
            assert!(self.output.len() <= 1100);
            let line = String::from_utf8(std::mem::take(&mut self.output)).unwrap();
            self.lines.push(
                line.strip_prefix(PREFIX)
                    .unwrap()
                    .strip_suffix('\n')
                    .unwrap()
                    .into(),
            );
            self.input = self.replies.pop_front().unwrap_or_default().into();
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for Script {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let n = bytes.len().min(self.input.len()).min(self.split);
        for b in &mut bytes[..n] {
            *b = self.input.pop_front().unwrap();
        }
        if self.input.is_empty() && self.lines.len() == self.cancel_after {
            self.cancel.set(true);
        }
        Ok(n)
    }
}

#[test]
fn exact_wire_crc_offsets_and_fragmentation_amid_console_noise() {
    let mut font: Vec<u8> = (0..=255u8).cycle().take(512).collect();
    font.extend_from_slice(&[14, 255]);
    for split in [1, 7, 256] {
        let mut wire = Script::new(&["READY", "ACK 0", "ACK 512", "ACK 514", "OK"]);
        wire.split = split;
        wire.interrupt = true;
        let mut noise = vec![0xff; 1200];
        noise.extend_from_slice(b"\nSNP1 0000000000000000 ERR EXISTS\n\x1b[31muntrusted\n");
        noise.extend_from_slice(&wire.replies[0]);
        wire.replies[0] = noise;
        wire.replies[2] = format!("{PREFIX}ACK 512\n").into_bytes();
        protocol::install(&mut wire, TAG, "Test_2.TTF", &font, &|| false).unwrap();
        assert_eq!(wire.percent.get(), 100);
        assert_eq!(wire.lines.len(), 5);
        assert_eq!(wire.lines[0], "HELLO");
        assert_eq!(wire.lines[1], "BEGIN 514 dd8ed6ce Test_2.TTF");
        let payload = wire.lines[2].strip_prefix("DATA 0 ").unwrap();
        assert_eq!(payload.len(), 1024);
        for (pair, b) in payload.as_bytes().as_chunks::<2>().0.iter().zip(&font) {
            assert_eq!(
                u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap(),
                *b
            );
            assert!(!pair.iter().any(u8::is_ascii_uppercase));
        }
        assert_eq!(wire.lines[3], "DATA 512 0eff");
        assert_eq!(wire.lines[4], "END");
    }
}

#[test]
fn require_matching_ready_and_ack_before_any_data() {
    for first in [
        "ACK 0",
        "READY extra",
        "OK",
        "READY\r",
        "ERR private@example",
    ] {
        let mut wire = Script::new(&[first]);
        assert_eq!(wire.run(), Err(Error::Protocol));
        assert_eq!(wire.lines, ["HELLO"]);
    }
    for bad in ["ACK 00", "ACK 1", "ACK -1", "READY", "ERR secret\x1b[0m"] {
        let mut wire = Script::new(&["READY", bad, "ERR CANCELLED"]);
        let err = wire.run().unwrap_err();
        assert_eq!(err, Error::Protocol);
        assert!(!err.message().contains("secret"));
        assert_eq!(
            wire.lines,
            ["HELLO", "BEGIN 12 f6781b24 Read.ttf", "CANCEL"]
        );
    }
    let mut wire = Script::new(&["READY", "ACK 0", "ACK 11", "ERR CANCELLED"]);
    assert_eq!(wire.run(), Err(Error::Protocol));
    assert_eq!(wire.percent.get(), 0);
    assert_eq!(wire.lines[2], "DATA 0 6162636465666768696a6b6c");
    assert_eq!(wire.lines[3], "CANCEL");
    assert_eq!(wire.lines.len(), 4);
}

#[test]
fn stalls_eof_noisy_peers_and_interrupted_writes_are_bounded() {
    let mut wire = Script::new(&[]);
    assert_eq!(wire.run(), Err(Error::Timeout));
    assert_eq!(wire.lines, ["HELLO"]);
    let mut wire = Script::new(&["READY"]);
    wire.eof = true;
    assert_eq!(wire.run(), Err(Error::Disconnected));
    assert_eq!(wire.lines.len(), 2);
    let mut wire = Script::new(&["READY"]);
    assert_eq!(wire.run(), Err(Error::Timeout));
    assert_eq!(wire.lines.last().unwrap(), "CANCEL");
    let mut wire = Script::new(&["READY"]);
    wire.fail_at = Some(PREFIX.len() + 6 + 7);
    assert_eq!(wire.run(), Err(Error::Disconnected));
    assert_eq!(wire.lines, ["HELLO"]);
    assert_eq!(wire.output.len(), 7);
    for data in [
        vec![0xff; 65537],
        format!("{PREFIX}{}\n", "x".repeat(1100)).into_bytes(),
    ] {
        let mut wire = Script::new(&[]);
        wire.split = 256;
        wire.replies.push_back(data);
        assert_eq!(wire.run(), Err(Error::Protocol));
    }
}

#[test]
fn cancellation_sends_one_abort_only_in_an_active_transfer() {
    let mut idle = Script::new(&[]);
    assert_eq!(
        protocol::install(&mut idle, TAG, "Read.ttf", FONT, &|| true),
        Err(Error::Cancelled)
    );
    assert!(idle.lines.is_empty());
    for after in 1..=3 {
        let mut wire = Script::new(&["READY", "ACK 0", "ACK 12"][..after]);
        wire.replies
            .push_back(format!("{PREFIX}ERR CANCELLED\n").into_bytes());
        wire.cancel_after = after;
        let stop = wire.cancel.clone();
        assert_eq!(
            protocol::install(&mut wire, TAG, "Read.ttf", FONT, &|| stop.get()),
            Err(Error::Cancelled)
        );
        assert_eq!(wire.lines.len(), after + 1);
        assert_eq!(wire.lines.last().unwrap(), "CANCEL");
    }
}

#[test]
fn exclusive_lock_fails_fast_and_releases_on_close() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let first = file.reopen().unwrap();
    let second = file.reopen().unwrap();
    serial::lock(&first).unwrap();
    assert!(serial::lock(&second).is_err());
    drop(first);
    serial::lock(&second).unwrap();
    assert!(serial::Port::open(file.path()).is_err());
}

#[test]
fn explicit_device_rejections_are_terminal_and_never_retried() {
    for code in [
        "NAME",
        "SIZE",
        "INVALID",
        "FULL",
        "EXISTS",
        "STORAGE",
        "MEMORY",
        "PROTOCOL",
        "CHECKSUM",
        "TIMEOUT",
        "CANCELLED",
    ] {
        let mut wire = Script::new(&["READY", &format!("ERR {code}")]);
        assert!(matches!(wire.run(), Err(Error::Rejected(message)) if message.contains(code)));
        assert_eq!(wire.lines.len(), 2);
    }
    let mut wire = Script::new(&["READY", "ACK 0", "ACK 12", "ERR CHECKSUM"]);
    assert!(matches!(wire.run(), Err(Error::Rejected(_))));
    assert_eq!(wire.lines.last().unwrap(), "END");
}

#[test]
fn losing_final_receipt_is_uncertain_without_retry_or_cancel() {
    let mut wire = Script::new(&["READY", "ACK 0", "ACK 12", "OK"]);
    wire.cancel_during_final_poll = true;
    let stop = wire.cancel.clone();
    assert_eq!(
        protocol::install(&mut wire, TAG, "Read.ttf", FONT, &|| stop.get()),
        Err(Error::Uncertain)
    );
    assert_eq!(wire.lines.last().unwrap(), "END");
    for response in [
        None,
        Some("ACK 12"),
        Some("OK diagnostic"),
        Some("ERR private"),
    ] {
        let mut wire = Script::new(&["READY", "ACK 0", "ACK 12"]);
        if let Some(text) = response {
            wire.replies
                .push_back(format!("{PREFIX}{text}\n").into_bytes());
        }
        assert_eq!(wire.run(), Err(Error::Uncertain));
        assert_eq!(wire.lines.len(), 4);
        assert_eq!(wire.lines.last().unwrap(), "END");
    }
}

#[test]
fn arguments_and_selection_require_one_unambiguous_device() {
    let args = |a: &[&str]| a.iter().map(OsString::from).collect::<Vec<_>>();
    for bad in [
        &[][..],
        &["--port"],
        &["x.ttf", "--port"],
        &["x.ttf", "bad", "value"],
        &["x.ttf", "--port", ""],
        &["x.ttf", "--port", "a", "b"],
    ] {
        assert!(arguments(&args(bad)).is_err());
    }
    assert_eq!(
        arguments(&args(&["x.ttf"])).unwrap(),
        (Path::new("x.ttf"), None)
    );
    assert_eq!(
        arguments(&args(&["x.ttf", "--port", "/dev/pts/8"]))
            .unwrap()
            .1,
        Some(Path::new("/dev/pts/8"))
    );
    let select = |paths: &[&str]| serial::select(paths.iter().map(|s| Ok(PathBuf::from(s))));
    assert!(select(&["/dev/tty", "/dev/cu.other"]).is_err());
    for name in ["/dev/cu.usbmodem01", "/dev/ttyACM3"] {
        assert_eq!(select(&["/dev/tty", name]).unwrap(), Path::new(name));
    }
    assert!(select(&["/dev/ttyACM0", "/dev/ttyACM1"]).is_err());
    for path in [
        "/dev/cu.usbmodem01",
        "/dev/ttyACM0",
        "/dev/ttyUSB0",
        "/dev/ttys001",
        "/dev/pts/3",
    ] {
        assert!(serial::tty_path(Path::new(path)));
    }
    for path in [
        "/dev/tty",
        "/dev/tty1",
        "/dev/console",
        "/dev/pts/ptmx",
        "/dev/null",
        "/tmp/ttyACM0",
    ] {
        assert!(!serial::tty_path(Path::new(path)));
    }
}

#[test]
fn validate_only_a_safe_filename_and_a_complete_bounded_face() {
    let dir = tempfile::tempdir().unwrap();
    for name in [
        "Bad.otf",
        "NUL.ttF",
        "prn.ttf",
        "con.TTF",
        "AUX.ttf",
        "COM0.ttf",
        "COM1.ttf",
        "lpt9.ttf",
        ".ttf",
        "../.hidden.ttf",
        "_start.ttf",
        "a.b.ttf",
        "my font.ttf",
        "ß.ttf",
        "a\nb.ttf",
        &format!("{}.ttf", "a".repeat(61)),
    ] {
        assert!(font::filename(&dir.path().join(name)).is_err());
    }
    for name in ["A-1_b.TTF", "9.TtF", &format!("{}.ttf", "a".repeat(60))] {
        assert_eq!(font::filename(&dir.path().join(name)), Ok(name));
    }
    let path = dir.path().join("Face.ttf");
    let face = sinopia_fonts::SERIF;
    for bytes in [&b"fake"[..], b"OTTO00000000", &face[..face.len() - 32]] {
        fs::write(&path, bytes).unwrap();
        assert!(font::read(&path).is_err());
    }
    let mut damaged = face.to_vec();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&path, damaged).unwrap();
    assert!(font::read(&path).is_err());
    fs::write(&path, face).unwrap();
    assert_eq!(font::read(&path).unwrap().len(), face.len());
    let file = fs::File::options().write(true).open(&path).unwrap();
    file.set_len(1572864).unwrap();
    assert_eq!(font::read(&path).unwrap().len(), 1572864);
    file.set_len(1572865).unwrap();
    assert!(font::read(&path).is_err());
}

const CSV_HEADER: &str = "elapsed_ms,event,a,b,c,d\n";

fn snapshot(csv: &str) -> Script {
    use std::fmt::Write as _;
    let crc = crc32fast::hash(csv.as_bytes());
    let mut script = Script::new(&[&format!("CSV {} {crc:08x}", csv.len())]);
    for (i, chunk) in csv.as_bytes().chunks(16).enumerate() {
        let mut reply = format!("{PREFIX}D {} ", i * 16);
        for b in chunk {
            write!(reply, "{b:02x}").unwrap();
        }
        reply.push('\n');
        script.replies.push_back(reply.into_bytes());
    }
    script
        .replies
        .push_back(format!("{PREFIX}OK\n").into_bytes());
    script
}

#[test]
fn diagnostics_receive_only_one_valid_snapshot_with_matching_receipt() {
    for csv in [
        CSV_HEADER.to_owned(),
        format!("{CSV_HEADER}0,Boot,1,2,3,4\n123,SaveFailed,0,0,0,0\n"),
        format!("{CSV_HEADER}{}", "4294967295,Touch,1,2,3,4\n".repeat(256)),
    ] {
        let mut script = snapshot(&csv);
        script.split = 1;
        let mut noise =
            b"untrusted console output\nSNP1 0000000000000000 CSV 1 00000000\n".to_vec();
        noise.extend_from_slice(&script.replies[0]);
        script.replies[0] = noise;
        let bytes = protocol::export(&mut script, TAG, &|| false).unwrap();
        assert_eq!(bytes, csv.as_bytes());
        assert_eq!(script.lines[0], "EXPORT");
        for (i, _) in bytes.chunks(16).enumerate() {
            assert_eq!(script.lines[1 + i], format!("READ {}", i * 16));
        }
        assert_eq!(
            script.lines.last().unwrap(),
            &format!("END {:08x}", crc32fast::hash(&bytes))
        );
    }
}

#[test]
fn diagnostics_reject_raw_text_malformed_fields_stale_offsets_and_bad_crc() {
    for invalid in [
        "1,Turn,1,2,3\n",
        "1,Turn,1,2,3,4",
        "4294967296,Turn,1,2,3,4\n",
        "1,=FORMULA,1,2,3,4\n",
        "1,Boot,1,2,3,+4\n",
        "1,Secret,1,2,3,4\n",
    ] {
        let mut wire = snapshot(&format!("{CSV_HEADER}{invalid}"));
        assert_eq!(
            protocol::export(&mut wire, TAG, &|| false),
            Err(Error::Protocol)
        );
        assert_eq!(wire.lines.last().unwrap(), "CANCEL");
    }
    for (i, reply) in [
        (0, "CSV 32769 00000000"),
        (0, "CSV 25 00000000"),
        (1, "D 16 00000000000000000000000000000000"),
        (1, "D 0 f0"),
        (1, "D 0 0000000000000000000000000000000x"),
        (3, "NOT OK"),
    ] {
        let mut wire = snapshot(CSV_HEADER);
        wire.replies[i] = format!("{PREFIX}{reply}\n").into_bytes();
        assert_eq!(
            protocol::export(&mut wire, TAG, &|| false),
            Err(Error::Protocol)
        );
    }
    let mut wire = snapshot(CSV_HEADER);
    wire.replies.pop_back();
    assert_eq!(
        protocol::export(&mut wire, TAG, &|| false),
        Err(Error::Timeout)
    );
    let mut wire = snapshot(CSV_HEADER);
    wire.cancel_after = 2;
    let stop = wire.cancel.clone();
    assert_eq!(
        protocol::export(&mut wire, TAG, &|| stop.get()),
        Err(Error::Cancelled)
    );
    assert_eq!(wire.lines, ["EXPORT", "READ 0", "CANCEL"]);
}

#[test]
fn diagnostics_publish_is_private_and_cannot_replace_files_or_links() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("report.csv");
    super::publish(&file, CSV_HEADER.as_bytes()).unwrap();
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert!(super::publish(&file, b"second").is_err());
    let link = dir.path().join("copy.csv");
    symlink(&file, &link).unwrap();
    assert!(super::publish(&link, b"third").is_err());
    assert!(link.is_symlink());
    assert_eq!(fs::read(&file).unwrap(), CSV_HEADER.as_bytes());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}
