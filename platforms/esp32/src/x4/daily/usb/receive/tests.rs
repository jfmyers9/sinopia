use super::*;
use alloc::{format, string::String, vec};
use std::{fs, io::Read, time::SystemTime};

const ID: &str = "1234567812345678";

#[derive(Default)]
struct Link {
    data: io::Cursor<Vec<u8>>,
    last: String,
    reject_ok: bool,
    reads: usize,
    fragment: usize,
}
impl UsbSerial for Link {
    fn open(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn close(&mut self) {}
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reads += 1;
        let n = if self.fragment == 0 {
            buf.len()
        } else {
            self.fragment
        };
        self.data.read(&mut buf[..n])
    }
    fn send(&mut self, msg: &[u8]) -> io::Result<()> {
        if self.reject_ok && msg.ends_with(b" OK\n") {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.last = String::from_utf8(msg.to_vec()).unwrap();
        Ok(())
    }
}

fn send(rx: &mut Receiver, link: &mut Link, root: &Path, command: &str) -> Option<End> {
    link.data = io::Cursor::new(format!("SNP1 {ID} {command}\r\n").into_bytes());
    while link.data.position() < link.data.get_ref().len() as u64 {
        let before = link.reads;
        let result = rx.poll(root, link);
        assert!(link.reads - before <= 4);
        if result.is_some() {
            return result;
        }
    }
    None
}

fn root() -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "sinopia-usb-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
fn damaged_packets_never_reach_the_card() {
    let card = root();
    let begin = "BEGIN 12 00000000 Test.ttf";
    for (packets, code) in [
        (vec!["BEGIN 1572865 00000000 Test.ttf"], "SIZE"),
        (vec!["BEGIN 12 00000000 ../Test.ttf"], "NAME"),
        (vec!["BEGIN 12 00000000 a/b.ttf"], "NAME"),
        (vec!["DATA 0 ff"], "PROTOCOL"),
        (vec![begin, begin], "PROTOCOL"),
        (vec![begin, "DATA 2 ff"], "PROTOCOL"),
        (vec![begin, "DATA 0 01", "DATA 0 01"], "PROTOCOL"),
        (vec![begin, "DATA 0 1g"], "PROTOCOL"),
        (vec![begin, "DATA 0 1"], "PROTOCOL"),
        (vec![begin, "DATA 0 00000000000000000000000000"], "PROTOCOL"),
        (vec![begin, "DATA 0 01", "END"], "PROTOCOL"),
        (
            vec![begin, "DATA 0 000000000000000000000000", "END"],
            "CHECKSUM",
        ),
        (vec![begin, "DATA 0 00", "CANCEL"], "CANCELLED"),
    ] {
        let mut link = Link {
            fragment: 3,
            ..Default::default()
        };
        let mut rx = Receiver::new().unwrap();
        assert_eq!(send(&mut rx, &mut link, &card, "HELLO"), None);
        assert_eq!(link.last, format!("SNP1 {ID} READY\n"));
        let mut end = None;
        for packet in packets {
            assert_eq!(end, None);
            end = send(&mut rx, &mut link, &card, packet);
        }
        assert!(end.is_some());
        assert_eq!(link.last, format!("SNP1 {ID} ERR {code}\n"));
        assert!(!card.exists());
    }
}

#[test]
fn partial_lines_and_unrelated_input_cannot_hold_the_session_open() {
    let card = root();
    let mut link = Link::default();
    let mut rx = Receiver::new().unwrap();
    link.data = io::Cursor::new(b"noise\nSNP1 1234567812345678 END\nSNP1 1234".to_vec());
    assert_eq!(rx.poll(&card, &mut link), None);
    assert!(link.last.is_empty());
    link.data = io::Cursor::new(b"567812345678 HELLO\nSNP1 0000000000000001 CANCEL\n".to_vec());
    assert_eq!(rx.poll(&card, &mut link), None);
    assert_eq!(link.last, format!("SNP1 {ID} READY\n"));
    rx.last -= Duration::from_secs(31);
    assert_eq!(rx.poll(&card, &mut link), Some(End::Timeout));
    assert_eq!(link.last, format!("SNP1 {ID} ERR TIMEOUT\n"));
    let mut rx = Receiver::new().unwrap();
    link.data = io::Cursor::new(vec![b'a'; MAX_LINE]);
    assert_eq!(rx.poll(&card, &mut link), Some(End::BadData));
    assert!(!card.exists());
}

#[test]
fn maximum_transfer_reserves_one_bounded_buffer_and_releases_it() {
    let card = root();
    let mut link = Link::default();
    let usage = allocation_counter::measure(|| {
        let mut rx = Receiver::new().unwrap();
        send(&mut rx, &mut link, &card, "HELLO");
        send(
            &mut rx,
            &mut link,
            &card,
            "BEGIN 1572864 00000000 Large.ttf",
        );
        assert_eq!(rx.upload.as_ref().unwrap().length, MAX_FILE);
        assert_eq!(
            send(&mut rx, &mut link, &card, "CANCEL"),
            Some(End::Cancelled)
        );
        drop(link);
    });
    assert_eq!(usage.bytes_current, 0);
    assert!(usage.bytes_max <= (MAX_FILE as u64 + 4096), "{usage:?}");
    assert!(!card.exists());
}

#[test]
fn lost_final_reply_keeps_exactly_one_complete_file() {
    use core::fmt::Write as _;
    let card = root();
    fs::create_dir(&card).unwrap();
    let mut bytes = sinopia_fonts::SANS.to_vec();
    bytes.extend_from_slice(&[0; 4]);
    let mut link = Link {
        reject_ok: true,
        ..Default::default()
    };
    let mut rx = Receiver::new().unwrap();
    send(&mut rx, &mut link, &card, "HELLO");
    send(
        &mut rx,
        &mut link,
        &card,
        &format!(
            "BEGIN {} {:08x} Test.ttf",
            bytes.len(),
            crc32fast::hash(&bytes)
        ),
    );
    for (i, block) in bytes.chunks(BLOCK).enumerate() {
        let mut packet = format!("DATA {} ", i * BLOCK);
        for b in block {
            write!(packet, "{b:02x}").unwrap();
        }
        assert_eq!(send(&mut rx, &mut link, &card, &packet), None);
    }
    assert_eq!(
        send(&mut rx, &mut link, &card, "END"),
        Some(End::LostReceipt)
    );
    let index = rx.index.unwrap();
    let live = typography::installed(&card.join("Sinopia"), crate::FONT);
    assert_eq!(live.font_bytes(index), Some(bytes.as_slice()));
    assert_eq!(live.font_name(index), "Test");
    let dir = card.join("Sinopia/Fonts");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert_eq!(fs::read(dir.join("Test.ttf")).unwrap(), bytes);
    fs::remove_dir_all(card).unwrap();
}

#[test]
fn image_upload_is_scoped_to_device_transfer_and_protects_existing_files() {
    let card = root();
    fs::create_dir(&card).unwrap();
    sleep::install(&card, &vec![0xaa; sleep::BYTES]).unwrap();
    let stored = card.join("Sinopia/sleep.bin");
    let before = fs::read(&stored).unwrap();
    for (allow, packet, code) in [
        (false, "BEGIN 48000 00000000 sleep.mono", "NAME"),
        (true, "BEGIN 48001 00000000 sleep.mono", "SIZE"),
        (true, "BEGIN 47999 00000000 sleep.mono", "SIZE"),
        (true, "BEGIN 48000 00000000 ../sleep.mono", "NAME"),
        (true, "BEGIN 48000 00000000 sleep.mono", "CANCELLED"),
    ] {
        let mut rx = Receiver::new().unwrap();
        rx.allow_image = allow;
        let mut link = Link::default();
        assert_eq!(send(&mut rx, &mut link, &card, "HELLO"), None);
        if send(&mut rx, &mut link, &card, packet).is_none() {
            assert_eq!(send(&mut rx, &mut link, &card, "DATA 0 00"), None);
            assert_eq!(
                send(&mut rx, &mut link, &card, "CANCEL"),
                Some(End::Cancelled)
            );
        }
        assert_eq!(link.last, format!("SNP1 {ID} ERR {code}\n"));
        assert_eq!(fs::read(&stored).unwrap(), before);
    }
    sleep::install(&card, &vec![0x55; sleep::BYTES]).unwrap();
    assert_eq!(fs::read(stored.with_extension("bak")).unwrap(), before);
    fs::remove_dir_all(card).unwrap();
}

const CSV: &[u8] = b"elapsed_ms,event,a,b,c,d\n0,Boot,1,2,3,4\n";

#[test]
fn export_is_explicit_short_and_read_only() {
    let card = root();
    let mut wire = Link {
        fragment: 3,
        ..Link::default()
    };
    let mut upload = Receiver::new().unwrap();
    for command in ["EXPORT", "READ 0", "EXPORT ../../data"] {
        assert_eq!(send(&mut upload, &mut wire, &card, command), None);
    }
    assert!(wire.last.is_empty());
    let mut session = Receiver::export(CSV.to_vec()).unwrap();
    for command in ["HELLO", "BEGIN 3 00000000 file", "READ 0", "EXPORT data"] {
        assert_eq!(send(&mut session, &mut wire, &card, command), None);
    }
    assert!(wire.last.is_empty());
    let crc = crc32fast::hash(CSV);
    assert_eq!(send(&mut session, &mut wire, &card, "EXPORT"), None);
    assert_eq!(
        wire.last,
        format!("SNP1 {ID} CSV {} {crc:08x}\n", CSV.len())
    );
    for (i, chunk) in CSV.chunks(16).enumerate() {
        let offset = i * 16;
        assert_eq!(
            send(&mut session, &mut wire, &card, &format!("READ {offset}")),
            None
        );
        let hex = chunk.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(wire.last, format!("SNP1 {ID} D {offset} {hex}\n"));
    }
    assert_eq!(
        send(&mut session, &mut wire, &card, &format!("END {crc:08x}")),
        Some(End::Exported)
    );
    assert_eq!(wire.last, format!("SNP1 {ID} OK\n"));
    assert!(!card.exists());
}

#[test]
fn export_rejects_wrong_direction_offsets_receipts_and_stops_cleanly() {
    let card = root();
    for (commands, end) in [
        (&["BEGIN 12 00000000 Test.ttf"][..], End::BadData),
        (&["READ 1"], End::BadData),
        (&["READ 0", "READ 0"], End::BadData),
        (&["READ 0 ../other.csv"], End::BadData),
        (&["END 00000000"], End::BadData),
        (
            &["READ 0", "READ 16", "READ 32", "END 00000000"],
            End::BadData,
        ),
        (&["READ 0", "CANCEL"], End::Cancelled),
    ] {
        let mut rx = Receiver::export(CSV.to_vec()).unwrap();
        let mut wire = Link::default();
        assert_eq!(send(&mut rx, &mut wire, &card, "EXPORT"), None);
        let mut result = None;
        for command in commands {
            assert_eq!(result, None);
            result = send(&mut rx, &mut wire, &card, command);
        }
        assert_eq!(result, Some(end));
        assert_eq!(wire.last, format!("SNP1 {ID} ERR {}\n", end.code()));
    }
    let mut rx = Receiver::export(CSV.to_vec()).unwrap();
    let mut wire = Link::default();
    send(&mut rx, &mut wire, &card, "EXPORT");
    rx.last -= Duration::from_secs(31);
    assert_eq!(rx.poll(&card, &mut wire), Some(End::Timeout));
    assert!(!card.exists());
}

#[test]
fn largest_snapshot_fits_one_buffer_and_maximum_offset_reply_fits_driver() {
    let card = root();
    let usage = allocation_counter::measure(|| {
        let mut bytes = vec![b'\n'; 32768];
        bytes[..CSV.len()].copy_from_slice(CSV);
        let mut rx = Receiver::export(bytes).unwrap();
        let mut wire = Link::default();
        send(&mut rx, &mut wire, &card, "EXPORT");
        rx.snapshot.as_mut().unwrap().offset = 32752;
        assert_eq!(send(&mut rx, &mut wire, &card, "READ 32752"), None);
        assert_eq!(wire.last.len(), 63);
        rx.cancel(&mut wire);
        assert_eq!(wire.last, format!("SNP1 {ID} ERR CANCELLED\n"));
    });
    assert_eq!(usage.bytes_current, 0);
    assert!(usage.bytes_max <= 32768 + 2048, "{usage:?}");
    assert!(Receiver::export(vec![0; 32769]).is_err());
    assert!(Receiver::export(b"console dump\n".to_vec()).is_err());
}
