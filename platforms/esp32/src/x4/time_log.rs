//! Opt-in, per-book queue on a single-writer card. Only a valid server
//! receipt advances the cursor. A lost cursor replays immutable events,
//! which BookOrbit deduplicates by book, device, page and start time.
use super::profile::inspect;
use alloc::{format, vec::Vec};
use sinopia_core::BookId;
use sinopia_storage::fat;
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const SIZE: u64 = 12;
const CAPACITY: u64 = 8192;
const INVALID: ErrorKind = ErrorKind::InvalidData;

fn path(root: &Path, book: BookId, write: bool) -> io::Result<PathBuf> {
    let base = root.join("Sinopia");
    let dir = base.join("reading-time");
    for p in [&base, &dir] {
        if !inspect(p, true, write)? && write {
            fs::create_dir(p)?
        }
    }
    Ok(dir.join(format!("{book}.log")))
}

// Preserve the totals visible at first opt-in for manual reconciliation.
// They contain no event timestamps and must never enter the upload queue.
#[derive(Default, Copy, Clone)]
pub(crate) struct Preference {
    pub on: bool,
    pub earlier: Option<(u64, u64)>,
}

fn decode(text: &str) -> Option<Preference> {
    let (data, crc) = text.rsplit_once(' ')?;
    if crc32fast::hash(data.as_bytes()) != u32::from_str_radix(crc, 16).ok()? {
        return None;
    }
    let mut fields = data.strip_prefix("1 ")?.split(' ');
    let on = match fields.next()? {
        "on" => true,
        "off" => false,
        _ => return None,
    };
    let earlier = Some((fields.next()?.parse().ok()?, fields.next()?.parse().ok()?));
    fields
        .next()
        .is_none()
        .then_some(Preference { on, earlier })
}

fn preference_path(root: &Path, book: BookId, write: bool) -> io::Result<PathBuf> {
    let file = path(root, book, write)?.with_file_name(format!("{book}-opt.txt"));
    for ext in ["txt", "bak", "new"] {
        inspect(&file.with_extension(ext), false, write)?;
    }
    Ok(file)
}

pub(crate) fn preference(root: &Path, book: BookId) -> io::Result<Preference> {
    let file = preference_path(root, book, false)?;
    if !file.try_exists()? {
        // Interrupted rotations do not restore consent from a backup.
        let mut pref = fat::load(&file, decode)?.unwrap_or_default();
        pref.on = false;
        return Ok(pref);
    }
    let mut input = File::open(file)?.take(65);
    let mut text = alloc::string::String::new();
    text.try_reserve_exact(65)
        .map_err(|_| ErrorKind::OutOfMemory)?;
    input.read_to_string(&mut text)?;
    decode(&text).ok_or(INVALID.into())
}

pub(crate) fn set_enabled(
    root: &Path,
    book: BookId,
    on: bool,
    totals: (u64, u64),
) -> io::Result<()> {
    let (sessions, ms) = preference(root, book)?.earlier.unwrap_or(totals);
    let file = preference_path(root, book, true)?;
    let value = format!("1 {} {sessions} {ms}", if on { "on" } else { "off" });
    fat::save(
        &file,
        &format!("{value} {:08x}", crc32fast::hash(value.as_bytes())),
        decode,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    pub start: u32,
    pub seconds: u16,
    pub permille: u16,
}

impl Interval {
    fn bytes(self, book: BookId) -> [u8; 12] {
        let mut b = [0; 12];
        b[..4].copy_from_slice(&self.start.to_le_bytes());
        b[4..6].copy_from_slice(&self.seconds.to_le_bytes());
        b[6..8].copy_from_slice(&self.permille.to_le_bytes());
        let mut crc = crc32fast::Hasher::new();
        crc.update(format!("1 {book}").as_bytes());
        crc.update(&b[..8]);
        b[8..].copy_from_slice(&crc.finalize().to_le_bytes());
        b
    }
    fn read(file: &mut File, book: BookId) -> io::Result<Self> {
        let mut b = [0; 12];
        file.read_exact(&mut b)?;
        let event = Self {
            start: u32::from_le_bytes(b[..4].try_into().unwrap()),
            seconds: u16::from_le_bytes(b[4..6].try_into().unwrap()),
            permille: u16::from_le_bytes(b[6..8].try_into().unwrap()),
        };
        if !(1_704_067_200..4_102_444_800).contains(&event.start)
            || !(1..=300).contains(&event.seconds)
            || event.permille > 1000
            || event.bytes(book) != b
        {
            return Err(INVALID.into());
        }
        Ok(event)
    }
}

fn append(root: &Path, book: BookId, event: Interval) -> io::Result<()> {
    let path = path(root, book, true)?;
    let mut file = if inspect(&path, false, true)? {
        File::options().read(true).write(true).open(path)?
    } else {
        File::create_new(path)?
    };
    let len = file.metadata()?.len();
    if len >= SIZE * CAPACITY {
        return Err(INVALID.into());
    }
    let end = len - len % SIZE;
    if end != len {
        file.set_len(end)?
    }
    if end > 0 {
        file.seek(SeekFrom::Start(end - SIZE))?;
        let prior = Interval::read(&mut file, book)?;
        if prior.start >= event.start {
            return Err(INVALID.into());
        }
    }
    file.write_all(&event.bytes(book))?;
    file.sync_all()
}

pub(crate) fn utc() -> Option<u32> {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    (1_704_067_200..4_102_444_800)
        .contains(&seconds)
        .then_some(seconds as u32)
}

// Start time and progress belong to the previously acknowledged page.
// The existing session decides credited time (including idle/overlay caps).
#[derive(Default)]
pub(crate) struct Recorder {
    pub on: bool,
    pub failed: bool,
    previous: Option<(u32, u16)>,
    remainder: u64,
}

impl Recorder {
    pub fn record(&mut self, root: &Path, book: BookId, now: Option<u32>, permille: u16, ms: u64) {
        let previous = core::mem::replace(&mut self.previous, now.map(|t| (t, permille)));
        let (Some((start, permille)), Some(end)) = (previous, now) else {
            if ms > 0 {
                self.failed = true
            }
            return;
        };
        let total = ms.saturating_add(self.remainder);
        let seconds = total / 1000;
        self.remainder = total % 1000;
        if seconds == 0 {
            return;
        }
        if end < start
            || seconds > 300
            || append(
                root,
                book,
                Interval {
                    start,
                    seconds: seconds as u16,
                    permille,
                },
            )
            .is_err()
        {
            self.failed = true;
        }
    }
}

fn cursor(text: &str) -> Option<(u64, u32)> {
    let (payload, crc) = text.split_once(' ')?;
    if crc32fast::hash(payload.as_bytes()) != u32::from_str_radix(crc, 16).ok()? {
        return None;
    }
    let (n, start) = payload.split_once('/')?;
    Some((n.parse().ok()?, start.parse().ok()?))
}

pub struct Batch {
    events: Vec<Interval>,
    more: bool,
    offset: u64,
    path: PathBuf,
    length: u64,
}

impl Batch {
    pub fn events(&self) -> &[Interval] {
        &self.events
    }
    pub fn more(&self) -> bool {
        self.more
    }
    // Single direct seek plus at most limit + 1 records. Drop to cancel.
    pub fn load(root: &Path, book: BookId, limit: usize) -> io::Result<Option<Self>> {
        if !(1..=128).contains(&limit) {
            return Err(ErrorKind::InvalidInput.into());
        }
        let path = path(root, book, false)?;
        if !inspect(&path, false, false)? {
            return Ok(None);
        }
        let mut file = File::open(&path)?;
        let length = file.metadata()?.len();
        if length > CAPACITY * SIZE || length % SIZE != 0 {
            return Err(INVALID.into());
        }
        if length == 0 {
            return Ok(None);
        }
        for ext in ["ack", "bak", "new"] {
            inspect(&path.with_extension(ext), false, true)?;
        }
        let mut offset = 0;
        if let Some((n, start)) = fat::load(&path.with_extension("ack"), cursor)?
            && n > 0
            && n < length / SIZE
        {
            file.seek(SeekFrom::Start((n - 1) * SIZE))?;
            if Interval::read(&mut file, book)?.start == start {
                offset = n
            }
        }
        file.seek(SeekFrom::Start(offset * SIZE))?;
        let count = limit.min((length / SIZE - offset) as usize);
        let mut events = Vec::new();
        events
            .try_reserve_exact(count)
            .map_err(|_| ErrorKind::OutOfMemory)?;
        for _ in 0..count {
            events.push(Interval::read(&mut file, book)?)
        }
        let offset = offset + count as u64;
        Ok(Some(Self {
            path,
            events,
            offset,
            length,
            more: offset * SIZE < length,
        }))
    }

    pub fn acknowledge(self) -> io::Result<()> {
        if !inspect(&self.path, false, true)? || self.path.metadata()?.len() != self.length {
            return Err(INVALID.into());
        }
        if self.more {
            let data = format!(
                "{}/{}",
                self.offset,
                self.events.last().ok_or(INVALID)?.start
            );
            fat::save(
                &self.path.with_extension("ack"),
                &format!("{data} {:08x}", crc32fast::hash(data.as_bytes())),
                cursor,
            )
        } else {
            // Remove the cursor first. A reset can only cause a safe replay.
            for ext in ["ack", "bak"] {
                let p = self.path.with_extension(ext);
                if inspect(&p, false, true)? {
                    fs::remove_file(p)?
                }
            }
            fs::remove_file(self.path)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::Publication;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn card(test: impl FnOnce(&Path, BookId)) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "x4-queue-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let book =
            Publication::open(&include_bytes!("../../../../examples/the-tide-clock.epub")[..])
                .unwrap()
                .book_id();
        test(&dir, book);
        fs::remove_dir_all(dir).unwrap();
    }

    const START: u32 = 1_800_000_000;
    fn sample(i: u32) -> Interval {
        Interval {
            start: START + i * 60,
            seconds: 48,
            permille: 80,
        }
    }

    #[test]
    fn lifetime_totals_do_not_create_events_and_loss_of_preferences_stops_capture() {
        card(|root, book| {
            assert!(!preference(root, book).unwrap().on);
            set_enabled(root, book, true, (12, 200_000)).unwrap();
            assert!(preference(root, book).unwrap().on);
            assert!(Batch::load(root, book, 128).unwrap().is_none());
            set_enabled(root, book, false, (14, 400_000)).unwrap();
            let pref = preference(root, book).unwrap();
            assert!(!pref.on);
            assert_eq!(pref.earlier, Some((12, 200_000)));
            fs::remove_file(preference_path(root, book, false).unwrap()).unwrap();
            assert!(!preference(root, book).unwrap().on);
        })
    }

    #[test]
    fn only_dated_credited_intervals_keep_the_preceding_page() {
        card(|root, book| {
            let mut recorder = Recorder::default();
            recorder.record(root, book, None, 50, 0);
            recorder.record(root, book, Some(START), 80, 15_000);
            assert!(recorder.failed);
            recorder.record(root, book, Some(START + 900), 180, 300_000);
            recorder.record(root, book, Some(START + 1500), 190, 0);
            recorder.record(root, book, Some(START + 1520), 200, 20_000);
            let b = Batch::load(root, book, 128).unwrap().unwrap();
            assert_eq!(
                b.events(),
                [
                    Interval {
                        start: START,
                        seconds: 300,
                        permille: 80
                    },
                    Interval {
                        start: START + 1500,
                        seconds: 20,
                        permille: 190
                    }
                ]
            );
        })
    }

    #[test]
    fn bounded_restart_replays_only_unacknowledged_batches() {
        card(|root, book| {
            let path = path(root, book, true).unwrap();
            let mut f = File::create_new(&path).unwrap();
            for i in 0..CAPACITY as u32 {
                f.write_all(&sample(i).bytes(book)).unwrap()
            }
            drop(f);
            assert!(append(root, book, sample(CAPACITY as u32)).is_err());
            let batch = || Batch::load(root, book, 128).unwrap().unwrap();
            // Measure Rust allocations for one host batch only. Excludes
            // setup, stack, kernel buffers, EPUB, serialization and TLS.
            let usage = allocation_counter::measure(|| drop(batch()));
            std::eprintln!("X4 time batch peak = {} bytes", usage.bytes_max);
            assert!(usage.bytes_max < 4096);
            assert_eq!(usage.bytes_current, 0);
            let first = batch();
            assert!(first.more());
            assert_eq!(first.events().len(), 128);
            assert_eq!(batch().events(), first.events());
            first.acknowledge().unwrap();
            assert_eq!(batch().events()[0], sample(128));
            for i in 1..64 {
                let b = batch();
                assert_eq!(b.events()[0], sample(i * 128));
                assert_eq!(b.more(), i != 63);
                b.acknowledge().unwrap();
            }
            assert!(Batch::load(root, book, 128).unwrap().is_none());
            append(root, book, sample(9000)).unwrap();
            assert_eq!(batch().events(), [sample(9000)]);
        })
    }

    #[test]
    fn torn_tail_is_repaired_on_append_but_damaged_full_records_are_preserved() {
        card(|root, book| {
            append(root, book, sample(0)).unwrap();
            let file = path(root, book, true).unwrap();
            File::options()
                .append(true)
                .open(&file)
                .unwrap()
                .write_all(b"torn")
                .unwrap();
            assert!(Batch::load(root, book, 1).is_err());
            append(root, book, sample(1)).unwrap();
            assert_eq!(
                Batch::load(root, book, 2).unwrap().unwrap().events(),
                [sample(0), sample(1)]
            );
            let mut damaged = fs::read(&file).unwrap();
            damaged[15] ^= 1;
            fs::write(&file, &damaged).unwrap();
            assert!(Batch::load(root, book, 128).is_err());
            assert!(append(root, book, sample(2)).is_err());
            assert_eq!(fs::read(&file).unwrap(), damaged);
        })
    }
}
