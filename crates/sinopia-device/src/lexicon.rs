//! Keep a single validated index in memory across visits, with all
//! open dictionary handles released on dismissal.
mod cache;
mod discovery;
use cache::Cache;
use discovery::Catalog;
use sinopia_core::ReadAt;
use sinopia_core::dictionary::{LookupError, SlotSelection, StarDict, StarDictOpen};
use sinopia_storage::ReadSeekReader;
use std::cell::RefCell;
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

// ReadSeekReader::size seeks to EOF and back. On FAT, seeking to the
// end of a large .dict may walk its cluster chain. Use the checked path
// lengths instead, and verify them again before publishing the result.
struct Source {
    reader: ReadSeekReader<File>,
    len: u64,
}

impl ReadAt for Source {
    type Error = io::Error;

    fn size(&self) -> io::Result<u64> {
        Ok(self.len)
    }

    fn read_exact_at(&self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
        self.reader.read_exact_at(pos, buf)
    }
}

struct Validation {
    job: StarDictOpen<Source, Source>,
    slot: u8,
    files: Files,
    key: Option<u64>,
}

const INFO_FILES: [&str; SlotSelection::CAPACITY] = [
    "dictionary.ifo",
    "dictionary2.ifo",
    "dictionary3.ifo",
    "dictionary4.ifo",
];

const RECORDS_PER_STEP: usize = 64;
// At most 255 UTF-8 bytes, a NUL, and two 32-bit fields per record.
const MAX_BATCH_BYTES: u64 = RECORDS_PER_STEP as u64 * (255 + 1 + 4 + 4);
// Reserve sparse index offsets plus prefix acceleration for both .idx
// and .syn. Only one selected set can be open.
const OPEN_HEAP: usize = 64 * 1024;
const MAX_METADATA: u64 = 8 * 1024;
const MAX_INDEX: u64 = 8 * 1024 * 1024;
// Keep every possible file position representable on signed 32-bit seek hosts.
const MAX_DATA: u64 = i32::MAX as u64;

const INSTALL: &str =
    "No dictionary installed.\n\nAdd a StarDict folder to Dictionaries in the state folder.";
const CARD_INSTALL: &str =
    "No dictionary installed.\n\nCopy a StarDict folder to /Sinopia/Dictionaries.";
const NO_INDEX: &str =
    "Missing .idx file. Add the matching uncompressed index next to the .ifo file.";
const NO_DATA: &str = "Missing definitions. Add .dict or .dict.dz beside the .ifo file.";
const UNREADABLE: &str = "Cannot read the dictionary. Check storage and try again.";
const DAMAGED: &str = "Invalid dictionary. Replace the three files with a matching StarDict set.";
const TOO_LARGE: &str = "Dictionary exceeds device limits. Try a smaller dictionary.";

fn guidance(error: LookupError) -> &'static str {
    match error {
        LookupError::Io => UNREADABLE,
        LookupError::Limit => TOO_LARGE,
        LookupError::Unsupported => {
            "Use StarDict with 32-bit offsets and plain text or HTML definitions."
        }
        _ => DAMAGED,
    }
}

// FAT on ESP-IDF has no links and need not support lstat. On other
// hosts reject linked dictionary components before opening them.
fn metadata(path: &Path) -> io::Result<fs::Metadata> {
    #[cfg(target_os = "espidf")]
    {
        path.metadata()
    }
    #[cfg(not(target_os = "espidf"))]
    path.symlink_metadata()
}

// Best-effort detection of interrupted replacements. FAT timestamps can
// be coarse or unavailable. The caller must still keep open sets stable.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Stamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    #[cfg(all(unix, not(target_os = "espidf")))]
    identity: (u64, u64),
}

impl Stamp {
    fn new(info: &fs::Metadata) -> Self {
        Self {
            len: info.len(),
            modified: info.modified().ok(),
            #[cfg(all(unix, not(target_os = "espidf")))]
            identity: {
                use std::os::unix::fs::MetadataExt;
                (info.dev(), info.ino())
            },
        }
    }
}

fn stamp(path: &Path, limit: u64, missing: &'static str) -> Result<Stamp, &'static str> {
    let info = metadata(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => missing,
        _ => UNREADABLE,
    })?;
    if !info.is_file() || info.len() == 0 {
        return Err(DAMAGED);
    }
    if info.len() > limit {
        return Err(TOO_LARGE);
    }
    Ok(Stamp::new(&info))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Files {
    info: Stamp,
    index: Stamp,
    data: Stamp,
    compressed: bool,
    syn: Option<Stamp>,
}

fn snapshot(path: &Path) -> Result<Files, &'static str> {
    let info = stamp(path, MAX_METADATA, UNREADABLE)?;
    let index = stamp(&path.with_extension("idx"), MAX_INDEX, NO_INDEX)?;
    let (data, compressed) = match stamp(&path.with_extension("dict"), MAX_DATA, NO_DATA) {
        Err(NO_DATA) => (
            stamp(&path.with_extension("dict.dz"), MAX_DATA, NO_DATA)?,
            true,
        ),
        result => (result?, false),
    };
    let syn = match stamp(&path.with_extension("syn"), MAX_INDEX, "missing") {
        Err("missing") => None,
        result => Some(result?),
    };
    Ok(Files {
        info,
        index,
        data,
        compressed,
        syn,
    })
}

fn begin(path: &Path, slot: u8, files: Files) -> Result<Box<Validation>, &'static str> {
    // Close metadata before holding two files (three with a synonym index).
    let len = files.info.len as usize;
    let mut metadata = Vec::new();
    metadata.try_reserve_exact(len).map_err(|_| TOO_LARGE)?;
    metadata.resize(len, 0);
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut metadata))
        .map_err(|_| UNREADABLE)?;

    let open = |ext, file: Stamp| -> Result<Source, &'static str> {
        let handle = File::open(path.with_extension(ext)).map_err(|_| UNREADABLE)?;
        Ok(Source {
            reader: ReadSeekReader::new(handle),
            len: file.len,
        })
    };
    let mut job = StarDict::begin_open_with_metadata(
        metadata,
        open("idx", files.index)?,
        open(
            if files.compressed { "dict.dz" } else { "dict" },
            files.data,
        )?,
        // Keep even the largest single plain index plus its serialized
        // checkpoint copy inside the existing small-device heap budget.
        // Smaller sets can still use prefixes. Rich sets get both indexes.
        if files.syn.is_none() && !files.compressed {
            20 * 1024
        } else {
            OPEN_HEAP
        },
    )
    .map_err(guidance)?;
    if let Some(syn) = files.syn {
        job = job.with_synonyms(open("syn", syn)?).map_err(guidance)?;
    }
    Ok(Box::new(Validation {
        job,
        slot,
        files,
        key: None,
    }))
}

struct Ready {
    slot: u8,
    dictionary: StarDict<Source, Source>,
    key: Option<u64>,
}

/// Retain only the chosen index or a probe failure until the next poll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Load {
    Slot(u8),
    Missing,
    Unreadable,
}

pub(super) struct Lexicon {
    root: Option<PathBuf>,
    // Keep the 2 KiB cursor buffer out of the resident tools object.
    pending: Option<Box<Validation>>,
    ready: Option<Box<Ready>>,
    catalog: RefCell<Box<Catalog>>,
    warm: Option<(u8, Cache)>,
}

impl Lexicon {
    pub(super) fn new(root: Option<&Path>) -> Self {
        Self {
            root: root.map(Path::to_owned),
            pending: None,
            ready: None,
            catalog: RefCell::default(),
            warm: None,
        }
    }

    pub(super) fn slots(&self) -> io::Result<SlotSelection> {
        match &self.root {
            Some(root) => self.catalog.borrow_mut().probe(root),
            None => Ok(SlotSelection::Missing),
        }
    }

    pub(super) fn labels<T>(&self, draw: impl FnOnce([&str; 4]) -> T) -> T {
        draw(self.catalog.borrow().labels())
    }

    pub(super) fn step(&mut self, load: Load) -> Result<bool, &'static str> {
        self.validate(load, false)
    }

    /// Resolve setup errors and one-batch dictionaries before painting.
    /// Large indexes can be cancelled before opening any files.
    pub(super) fn start_touch(&mut self, load: Load) -> Result<bool, &'static str> {
        self.validate(load, true)
    }

    fn validate(&mut self, load: Load, on_touch: bool) -> Result<bool, &'static str> {
        let root = self
            .root
            .as_deref()
            .ok_or("Dictionary storage is unavailable.")?;
        let slot = match load {
            Load::Slot(slot) => slot,
            // Mounted cards have a known, user-visible directory. Other
            // hosts can provide arbitrary state paths, which stay private.
            Load::Missing if root.ends_with("Sinopia") => return Err(CARD_INSTALL),
            Load::Missing => return Err(INSTALL),
            Load::Unreadable => return Err(UNREADABLE),
        };
        if self.ready.is_some() {
            return Ok(true);
        }
        // A failed batch drops the job here. The next attempt starts fresh.
        let mut validation = match self.pending.take() {
            Some(job) => job,
            None => {
                let path = self
                    .catalog
                    .borrow()
                    .path(root, slot as usize)
                    .map_err(|_| UNREADABLE)?;
                let files = snapshot(&path)?;
                let large = files.index.len > MAX_BATCH_BYTES;
                // A sufficiently small set validates in one poll and never
                // needs a sidecar. Big cold sets offer Cancel before opening.
                let candidate = self
                    .warm
                    .take()
                    .filter(|(previous, _)| *previous == slot)
                    .map(|(_, cache)| cache)
                    .or_else(|| {
                        if files.index.len <= (RECORDS_PER_STEP * 10) as u64 && files.syn.is_none()
                        {
                            return None;
                        }
                        Cache::read(&cache::path(root, slot))
                    });
                if on_touch && large && candidate.is_none() {
                    return Ok(false);
                }
                let key = if candidate.is_some() {
                    cache::key(&path, &files).ok()
                } else {
                    None
                };
                if let Some(cache) = candidate
                    && Some(cache.key) == key
                {
                    let validation = begin(&path, slot, files)?;
                    if let Ok(dictionary) = validation.job.restore(&cache.bytes) {
                        if snapshot(&path)? != files {
                            return Err(UNREADABLE);
                        }
                        self.ready = Some(Box::new(Ready {
                            slot,
                            dictionary,
                            key,
                        }));
                        return Ok(true);
                    }
                    // Invalid cache contents cannot block fresh validation.
                }
                if on_touch && large {
                    return Ok(false);
                }
                let mut validation = begin(&path, slot, files)?;
                if validation.job.remaining() > RECORDS_PER_STEP {
                    validation.key = key.or_else(|| cache::key(&path, &files).ok());
                }
                validation
            }
        };
        if (on_touch && validation.job.remaining() > RECORDS_PER_STEP)
            || !validation.job.step(RECORDS_PER_STEP).map_err(guidance)?
        {
            self.pending = Some(validation);
            return Ok(false);
        }
        // Even a fully buffered index may have changed between polls.
        let path = self
            .catalog
            .borrow()
            .path(root, validation.slot as usize)
            .map_err(|_| UNREADABLE)?;
        if snapshot(&path)? != validation.files {
            return Err(UNREADABLE);
        }
        let key = validation.key;
        let dictionary = validation.job.finish().map_err(guidance)?;
        if let Some(key) = key
            && let Ok(bytes) = dictionary.checkpoints()
        {
            let _ = Cache { key, bytes }.save(&cache::path(root, slot));
        }
        self.ready = Some(Box::new(Ready {
            slot,
            dictionary,
            key,
        }));
        Ok(true)
    }

    pub(super) fn cancel(&mut self) {
        self.pending = None;
        if let Some(ready) = self.ready.take() {
            self.warm = ready.key.and_then(|key| {
                ready
                    .dictionary
                    .checkpoints()
                    .ok()
                    .map(|bytes| (ready.slot, Cache { key, bytes }))
            });
        }
    }

    pub(super) fn lookup(&self, word: &str) -> Result<Option<String>, LookupError> {
        match &self.ready {
            Some(ready) => ready.dictionary.lookup(word),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Tools, menu::Panel};
    use sinopia_core::{
        Frame, Input, PixelFormat, ReadingPosition, TextReader, TextStyle,
        controls::{Change, Command, ReaderScreen},
    };
    const FONT: &[u8] = sinopia_fonts::SERIF;
    use std::{
        io::{Seek, SeekFrom, Write},
        sync::atomic::{AtomicUsize, Ordering},
    };

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "sinopia-lexicon-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn path(&self, ext: &str) -> PathBuf {
            self.0.join("dictionary").with_extension(ext)
        }

        fn metadata(&self, count: usize, size: usize) {
            let metadata = format!(
                "StarDict's dict ifo file\nversion=3.0.0\nbookname=Test\nwordcount={count}\nidxfilesize={size}\nsametypesequence=m\n"
            );
            fs::write(self.path("ifo"), metadata).unwrap();
        }

        fn move_set(&self, stem: &str) {
            for ext in ["ifo", "idx", "dict"] {
                fs::rename(self.path(ext), self.0.join(stem).with_extension(ext)).unwrap();
            }
        }

        fn install(&self, entries: &[(&str, &[u8])]) {
            let mut index = Vec::new();
            let mut data = Vec::new();
            for &(word, body) in entries {
                index.extend_from_slice(word.as_bytes());
                index.push(0);
                index.extend_from_slice(&(data.len() as u32).to_be_bytes());
                index.extend_from_slice(&(body.len() as u32).to_be_bytes());
                data.extend_from_slice(body);
            }
            self.metadata(entries.len(), index.len());
            fs::write(self.path("idx"), index).unwrap();
            fs::write(self.path("dict"), data).unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn missing_invalid_and_oversized_files_allow_retry() {
        assert!(Lexicon::new(None).step(Load::Slot(0)).is_err());
        let files = Fixture::new();
        let mut lexicon = Lexicon::new(Some(&files.0));
        assert_eq!(lexicon.step(Load::Missing), Err(INSTALL));
        let install = || files.install(&[("sea", b"Ocean")]);
        for (ext, missing) in [("ifo", UNREADABLE), ("idx", NO_INDEX), ("dict", NO_DATA)] {
            install();
            fs::remove_file(files.path(ext)).unwrap();
            assert_eq!(lexicon.step(Load::Slot(0)), Err(missing));
            File::create(files.path(ext)).unwrap();
            assert_eq!(lexicon.step(Load::Slot(0)), Err(DAMAGED));
        }
        for (ext, limit) in [("ifo", MAX_METADATA), ("idx", MAX_INDEX)] {
            install();
            File::create(files.path(ext))
                .unwrap()
                .set_len(limit + 1)
                .unwrap();
            assert_eq!(lexicon.step(Load::Slot(0)), Err(TOO_LARGE));
        }
        install();
        fs::write(files.path("ifo"), b"invalid").unwrap();
        assert_eq!(lexicon.step(Load::Slot(0)), Err(DAMAGED));
        files.metadata(250_001, 12);
        assert_eq!(lexicon.step(Load::Slot(0)), Err(TOO_LARGE));
        install();
        assert_eq!(lexicon.step(Load::Slot(0)), Ok(true));
        assert_eq!(lexicon.lookup("Sea").unwrap().as_deref(), Some("Ocean"));
    }

    #[test]
    fn large_touch_can_cancel_before_reading_metadata_or_allocating_the_job() {
        use sinopia_core::touch::Gesture::{Hold, Tap};
        let files = Fixture::new();
        let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let reader = TextReader::new("Sea", FONT, &frame, TextStyle::new(24)).unwrap();
        let mut tools = Tools::new(Some(&files.0));
        let send = |tools: &mut Tools, gesture| tools.touch(gesture, &reader, &frame, FONT);
        let longest = "x".repeat(255);
        let record = (longest.as_str(), b"word".as_slice());
        files.install(&[record; RECORDS_PER_STEP]);
        assert_eq!(
            fs::metadata(files.path("idx")).unwrap().len(),
            MAX_BATCH_BYTES
        );
        assert_eq!(send(&mut tools, Hold(45, 45)), Change::Opened);
        assert!(tools.lexicon.ready.is_some());
        assert_eq!(send(&mut tools, Tap(240, 400)), Change::Closed);

        files.install(&[record; RECORDS_PER_STEP + 1]);
        fs::write(files.path("ifo"), b"damaged").unwrap();
        // A malformed header would immediately fail if the touch opened it.
        for cancel in [true, false] {
            assert_eq!(send(&mut tools, Hold(45, 45)), Change::Opened);
            assert!(tools.loading());
            assert!(tools.lexicon.pending.is_none() && tools.lexicon.ready.is_none());
            if cancel {
                assert_eq!(send(&mut tools, Tap(240, 448)), Change::Closed);
            } else {
                assert_eq!(tools.advance(&reader), Change::Redraw);
                assert!(!tools.loading());
                assert_eq!(tools.overlay.selected_word(&reader), Some("Sea"));
                assert_eq!(send(&mut tools, Tap(240, 400)), Change::Closed);
            }
            assert_eq!(tools.advance(&reader), Change::None);
            assert!(tools.lexicon.pending.is_none() && tools.lexicon.ready.is_none());
        }
    }

    #[test]
    fn cancel_and_invalid_record_at_batch_boundary_discard_partial_index() {
        let files = Fixture::new();
        let mut lexicon = Lexicon::new(Some(&files.0));
        let mut entries = vec![("sea", b"Ocean".as_slice()); RECORDS_PER_STEP];
        entries.push(("apple", b"Out of order"));
        files.install(&entries);
        assert_eq!(lexicon.step(Load::Slot(0)), Ok(false));
        assert_eq!(lexicon.pending.as_ref().unwrap().job.remaining(), 1);
        assert_eq!(lexicon.lookup("sea"), Ok(None));
        lexicon.cancel();
        assert!(lexicon.pending.is_none());
        assert_eq!(lexicon.step(Load::Slot(0)), Ok(false));
        assert_eq!(lexicon.step(Load::Slot(0)), Err(DAMAGED));
        assert!(lexicon.pending.is_none());
        assert_eq!(lexicon.lookup("sea"), Ok(None));

        files.install(&entries[..RECORDS_PER_STEP]);
        assert_eq!(lexicon.step(Load::Slot(0)), Ok(true));
        assert_eq!(lexicon.step(Load::Slot(0)), Ok(true));
        assert_eq!(lexicon.lookup("sea").unwrap().as_deref(), Some("Ocean"));
        lexicon.cancel();
        assert_eq!(lexicon.lookup("sea"), Ok(None));
        files.install(&[("sky", b"Blue")]);
        assert_eq!(lexicon.step(Load::Slot(0)), Ok(true));
        assert_eq!(lexicon.lookup("sky").unwrap().as_deref(), Some("Blue"));
        assert_eq!(lexicon.lookup("sea"), Ok(None));
    }

    #[test]
    fn finishing_a_buffered_index_rechecks_all_three_files_and_releases_the_job() {
        let files = Fixture::new();
        let mut lexicon = Lexicon::new(Some(&files.0));
        for ext in ["ifo", "idx", "dict"] {
            // All 65 records fit in one read. Even without another refill,
            // a changed file must prevent the partially validated set going live.
            files.install(&[("sea", b"Ocean".as_slice()); RECORDS_PER_STEP + 1]);
            assert_eq!(lexicon.step(Load::Slot(0)), Ok(false));
            let path = files.path(ext);
            let len = fs::metadata(&path).unwrap().len();
            File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_len(len - 1)
                .unwrap();
            assert_eq!(lexicon.step(Load::Slot(0)), Err(UNREADABLE), "{ext}");
            assert!(lexicon.pending.is_none() && lexicon.ready.is_none());
            assert_eq!(lexicon.lookup("sea"), Ok(None));
        }
        files.install(&[("sea", b"Repaired")]);
        assert_eq!(lexicon.step(Load::Slot(0)), Ok(true));
        assert_eq!(lexicon.lookup("sea").unwrap().as_deref(), Some("Repaired"));
    }

    #[cfg(all(unix, not(target_os = "espidf")))]
    #[test]
    fn same_size_and_timestamp_replacement_does_not_publish_an_unlinked_file() {
        let files = Fixture::new();
        files.install(&[("sea", b"Ocean".as_slice()); RECORDS_PER_STEP + 1]);
        let mut lexicon = Lexicon::new(Some(&files.0));
        assert_eq!(lexicon.step(Load::Slot(0)), Ok(false));
        let path = files.path("dict");
        let replacement = files.path("new");
        fs::write(&replacement, b"Water".repeat(RECORDS_PER_STEP + 1)).unwrap();
        File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_modified(fs::metadata(&path).unwrap().modified().unwrap())
            .unwrap();
        fs::rename(replacement, path).unwrap();
        assert_eq!(lexicon.step(Load::Slot(0)), Err(UNREADABLE));
        assert_eq!(lexicon.step(Load::Slot(0)), Ok(false));
        assert_eq!(lexicon.step(Load::Slot(0)), Ok(true));
        assert_eq!(lexicon.lookup("sea").unwrap().as_deref(), Some("Water"));
    }

    #[test]
    fn index_and_definitions_remain_file_backed_and_bad_entries_are_isolated() {
        let files = Fixture::new();
        files.install(&[("sea", b"Ocean".as_slice()); 256]);
        let mut lexicon = Lexicon::new(Some(&files.0));
        assert_eq!(lexicon.step(Load::Slot(0)), Ok(false));
        // Truncate after the first 2 KiB read. Validation must read again.
        File::create(files.path("idx")).unwrap();
        assert_eq!(lexicon.step(Load::Slot(0)), Ok(false));
        assert_eq!(lexicon.step(Load::Slot(0)), Err(UNREADABLE));

        files.install(&[
            ("bad", &[0xff]),
            ("large", &vec![b'x'; 128 * 1024 + 1]),
            ("sea", b"Ocean"),
        ]);
        assert_eq!(lexicon.step(Load::Slot(0)), Ok(true));
        assert_eq!(lexicon.lookup("bad"), Err(LookupError::Definition));
        assert_eq!(lexicon.lookup("large"), Err(LookupError::Limit));
        assert_eq!(lexicon.lookup("sea").unwrap().as_deref(), Some("Ocean"));
        File::create(files.path("dict")).unwrap();
        assert_eq!(lexicon.lookup("sea"), Err(LookupError::Io));
        File::create(files.path("idx")).unwrap();
        assert_eq!(lexicon.lookup("absent"), Err(LookupError::Io));
    }

    fn open_dictionary(tools: &mut Tools, reader: &TextReader<'_>, frame: &Frame) {
        assert_eq!(tools.open(), Change::Opened);
        for key in [Command::Down, Command::Select] {
            assert_eq!(tools.command(key, reader, frame, FONT), Change::Redraw);
        }
        assert!(tools.lexicon.pending.is_none());
        assert!(tools.lexicon.ready.is_none());
    }

    #[test]
    fn unreadable_directory_is_not_an_empty_installation() {
        let files = Fixture::new();
        let root = files.0.join("state");
        fs::write(&root, b"not a directory").unwrap();
        let mut lexicon = Lexicon::new(Some(&root));
        let Panel::Loading(load) = Panel::dictionary(&lexicon) else {
            panic!("unexpected chooser");
        };
        assert_eq!(lexicon.step(load), Err(UNREADABLE));
        fs::remove_file(&root).unwrap();
        fs::create_dir(&root).unwrap();
        assert_eq!(lexicon.slots().unwrap(), SlotSelection::Missing);
        assert_eq!(lexicon.step(Load::Missing), Err(INSTALL));
    }

    #[test]
    fn empty_snapshot_never_opens_a_late_install_and_retries_on_next_visit() {
        use sinopia_core::{dictionary::DictionaryOverlay, touch::Gesture::Hold};
        let files = Fixture::new();
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let reader = TextReader::new("First Reader’s", FONT, &frame, TextStyle::new(24)).unwrap();
        let mut tools = Tools::new(Some(&files.0));
        let anchor = reader.position();
        let hold = Hold(115, 45);
        // An interrupted copy has no publication marker yet.
        fs::write(files.path("idx"), b"incomplete").unwrap();
        assert_eq!(tools.touch(hold, &reader, &frame, FONT), Change::Opened);
        assert_eq!(tools.panel, Panel::Dictionary);
        files.install(&[("reader's", b"Possessive")]);
        assert_eq!(tools.advance(&reader), Change::None);
        assert!(tools.lexicon.pending.is_none() && tools.lexicon.ready.is_none());
        assert_eq!(tools.overlay.selected_word(&reader), Some("Reader’s"));
        let mut expected = DictionaryOverlay::default();
        expected.open_at(&reader, 115, 45);
        expected.message_at_selection(INSTALL);
        let mut reference = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        assert!(expected.draw(&reader, &mut reference, FONT).unwrap());
        assert!(tools.draw(&reader, &mut frame, FONT).unwrap());
        assert!(frame.pixels() == reference.pixels());
        assert_eq!(
            tools.command(Command::Select, &reader, &frame, FONT),
            Change::Closed
        );

        assert_eq!(tools.touch(hold, &reader, &frame, FONT), Change::Opened);
        assert_eq!(tools.panel, Panel::Dictionary);
        assert_eq!(tools.advance(&reader), Change::None);
        assert_eq!(tools.overlay.selected_word(&reader), Some("Reader’s"));
        assert_eq!(
            tools.lexicon.lookup("Reader’s").unwrap().as_deref(),
            Some("Possessive")
        );
        assert_eq!(
            tools.command(Command::Back, &reader, &frame, FONT),
            Change::Closed
        );
        assert!(!tools.active());
        assert_eq!(reader.position(), anchor);
        assert_eq!(tools.totals().turns, 0);
    }

    #[test]
    fn portrait_back_releases_a_missing_source_and_change_word_reuses_the_open_index() {
        use sinopia_core::touch::Gesture::{Hold, Tap};
        let files = Fixture::new();
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let reader = TextReader::new("First Reader’s", FONT, &frame, TextStyle::new(24)).unwrap();
        let anchor = reader.position();
        let mut tools = Tools::new(Some(&files.0));
        let mut touch = |tools: &mut Tools, gesture| {
            let change = tools.touch(gesture, &reader, &frame, FONT);
            assert_eq!(
                tools.draw(&reader, &mut frame, FONT).unwrap(),
                tools.active()
            );
            change
        };
        assert_eq!(touch(&mut tools, Hold(115, 45)), Change::Opened);
        assert_eq!(tools.overlay.selected_word(&reader), Some("Reader’s"));
        // Setup keeps the held word in view but never offers a new lookup.
        assert_eq!(touch(&mut tools, Tap(120, 750)), Change::Closed);
        files.install(&[("first", b"Entry")]);
        assert_eq!(touch(&mut tools, Hold(115, 45)), Change::Opened);
        assert_eq!(tools.overlay.selected_word(&reader), Some("Reader’s"));
        assert_eq!(touch(&mut tools, Tap(120, 750)), Change::Redraw);
        assert_eq!(touch(&mut tools, Tap(140, 400)), Change::Redraw);
        assert_eq!(tools.overlay.selected_word(&reader), Some("First"));
        assert_eq!(touch(&mut tools, Tap(320, 450)), Change::Redraw);
        assert!(tools.lexicon.ready.is_some() && !tools.loading());
        assert_eq!(touch(&mut tools, Tap(350, 750)), Change::Redraw);
        assert_eq!(touch(&mut tools, Tap(350, 750)), Change::Closed);
        assert!(tools.lexicon.ready.is_none() && !tools.active());
        assert_eq!(reader.position(), anchor);
        assert_eq!(tools.totals().turns, 0);
    }

    #[test]
    fn full_entry_switches_sparse_sources_without_losing_the_word_or_pinning_an_index() {
        use sinopia_core::touch::Gesture::{Hold, Tap};
        let files = Fixture::new();
        files.install(&[("sea", b"Fourth".as_slice()); RECORDS_PER_STEP + 1]);
        files.move_set("dictionary4");
        files.install(&[("sea", b"First")]);
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48000).unwrap();
        let reader = TextReader::new("Sea", FONT, &frame, TextStyle::new(24)).unwrap();
        let anchor = reader.position();
        let mut tools = Tools::new(Some(&files.0));
        let send = |tools: &mut Tools, frame: &mut Frame, g| {
            let result = tools.touch(g, &reader, frame, FONT);
            assert_eq!(tools.draw(&reader, frame, FONT).unwrap(), tools.active());
            result
        };
        assert_eq!(send(&mut tools, &mut frame, Hold(45, 45)), Change::Opened);
        assert_eq!(send(&mut tools, &mut frame, Tap(240, 400)), Change::Redraw);
        assert_eq!(send(&mut tools, &mut frame, Tap(350, 750)), Change::Redraw);
        let first = frame.pixels().to_vec();
        assert_eq!(send(&mut tools, &mut frame, Tap(220, 30)), Change::Redraw);
        assert!(tools.lexicon.pending.is_none() && tools.lexicon.ready.is_none());
        let Panel::Choose(picker) = tools.panel else {
            panic!("Missing picker")
        };
        assert_eq!(picker.slots(), &[0, 3]);
        assert_eq!(picker.focus(), 0);
        assert_eq!(send(&mut tools, &mut frame, Tap(240, 448)), Change::Redraw);
        assert_eq!(tools.panel, Panel::Loading(Load::Slot(3)));
        assert_eq!(tools.advance(&reader), Change::None);
        assert_eq!(tools.advance(&reader), Change::Redraw);
        assert_eq!(tools.overlay.selected_word(&reader), Some("Sea"));
        assert_eq!(
            tools.lexicon.lookup("sea").unwrap().as_deref(),
            Some("Fourth")
        );
        assert!(tools.draw(&reader, &mut frame, FONT).unwrap());
        assert!(first != frame.pixels());
        assert_eq!(send(&mut tools, &mut frame, Tap(220, 30)), Change::Redraw);
        let Panel::Choose(picker) = tools.panel else {
            panic!("Missing picker")
        };
        assert_eq!(picker.focus(), 1);
        assert_eq!(send(&mut tools, &mut frame, Tap(240, 400)), Change::Redraw);
        assert!(first == frame.pixels());
        assert_eq!(reader.position(), anchor);
        assert_eq!(tools.totals().turns, 0);
    }

    #[test]
    fn held_heading_survives_choice_and_batches_then_opens_the_chosen_definition() {
        use sinopia_core::{
            Publication,
            dictionary::DictionaryOverlay,
            touch::{Direction, Gesture::*},
        };
        let files = Fixture::new();
        let long = "Sheltered water.\n".repeat(50);
        files.install(&[("harbour", long.as_bytes()); RECORDS_PER_STEP + 1]);
        files.move_set("dictionary3");
        files.install(&[("harbour", b"First source")]);
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let epub = include_bytes!("../../../examples/the-tide-clock.epub");
        let book = Publication::open(&epub[..]).unwrap();
        let reader =
            TextReader::from_publication(book.into(), 0, FONT, &frame, TextStyle::new(24)).unwrap();
        let anchor = reader.position();
        let mut tools = Tools::new(Some(&files.0));
        let hold = Hold(135, 50);
        assert_eq!(
            tools.touch(Hold(450, 50), &reader, &frame, FONT),
            Change::None
        );
        assert!(!tools.active());
        assert_eq!(tools.touch(hold, &reader, &frame, FONT), Change::Opened);
        assert_eq!(tools.overlay.selected_word(&reader), Some("Harbour"));
        assert_eq!(
            tools.touch(Tap(0, 448), &reader, &frame, FONT),
            Change::None
        );
        assert_eq!(
            tools.touch(Tap(240, 448), &reader, &frame, FONT),
            Change::Redraw
        );
        assert_eq!(tools.panel, Panel::Loading(Load::Slot(2)));
        assert_eq!(
            tools.lexicon.pending.as_ref().unwrap().job.remaining(),
            RECORDS_PER_STEP + 1
        );
        assert_eq!(tools.advance(&reader), Change::None);
        assert_eq!(tools.overlay.selected_range(&reader), Some(4..11));
        assert_eq!(tools.advance(&reader), Change::Redraw);

        // A button-driven reference independent of touch and file lookup.
        let mut reference = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let mut overlay = DictionaryOverlay::default();
        overlay.open(&reader);
        overlay.command(Command::Down, &reader, &reference, FONT, |_| unreachable!());
        let mut check = |tools: &Tools, frame: &mut Frame, body: &str, source: usize| {
            let sinopia_core::dictionary::SlotSelection::Choose(mut slots) =
                sinopia_core::dictionary::SlotSelection::probe(|n| matches!(n, 0 | 2))
            else {
                unreachable!()
            };
            assert!(slots.focus_row(source));
            overlay.set_sources(slots);
            overlay.command(Command::Select, &reader, &reference, FONT, |word| {
                assert_eq!(word, "Harbour");
                Ok(Some(body.to_owned()))
            });
            assert!(overlay.draw(&reader, &mut reference, FONT).unwrap());
            assert!(tools.draw(&reader, frame, FONT).unwrap());
            assert!(frame.pixels() == reference.pixels());
            overlay.command(
                Command::Select,
                &reader,
                &reference,
                FONT,
                |_| unreachable!(),
            );
        };
        check(&tools, &mut frame, &long, 1);
        let first = frame.pixels().to_vec();
        assert_eq!(
            tools.touch(Tap(350, 750), &reader, &frame, FONT),
            Change::Redraw
        );
        tools.draw(&reader, &mut frame, FONT).unwrap();
        assert!(frame.pixels() != first);
        assert_eq!(
            tools.touch(Swipe(Direction::Down), &reader, &frame, FONT),
            Change::Redraw
        );
        tools.draw(&reader, &mut frame, FONT).unwrap();
        assert!(frame.pixels() == first);
        assert_eq!(
            tools.touch(Tap(240, 400), &reader, &frame, FONT),
            Change::Closed
        );
        assert!(tools.lexicon.ready.is_none());

        assert_eq!(tools.touch(hold, &reader, &frame, FONT), Change::Opened);
        assert_eq!(
            tools.touch(Tap(240, 400), &reader, &frame, FONT),
            Change::Redraw
        );
        assert_eq!(tools.advance(&reader), Change::None);
        check(&tools, &mut frame, "First source", 0);
        assert_eq!(
            tools.touch(Tap(120, 740), &reader, &frame, FONT),
            Change::Redraw
        );
        assert_eq!(
            tools.touch(Tap(135, 50), &reader, &frame, FONT),
            Change::Redraw
        );
        check(&tools, &mut frame, "First source", 0);
        // The compact panel can reopen the same sparse source picker.
        assert_eq!(
            tools.touch(Tap(80, 492), &reader, &frame, FONT),
            Change::Redraw
        );
        assert!(tools.lexicon.ready.is_none());
        assert_eq!(
            tools.touch(Tap(240, 448), &reader, &frame, FONT),
            Change::Redraw
        );
        // Reopening this validated source restores its sparse checkpoint.
        assert!(tools.lexicon.ready.is_some());
        assert_eq!(tools.advance(&reader), Change::None);
        check(&tools, &mut frame, &long, 1);
        assert_eq!(
            tools.touch(Tap(470, 400), &reader, &frame, FONT),
            Change::Closed
        );
        assert_eq!(reader.position(), anchor);
        assert_eq!(tools.totals().turns, 0);
    }

    #[test]
    fn cancelling_a_hold_releases_the_job_and_the_next_menu_has_no_pending_word() {
        use sinopia_core::touch::Gesture::*;
        let files = Fixture::new();
        files.install(&[("reader's", b"Possessive".as_slice()); RECORDS_PER_STEP + 1]);
        let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let reader = TextReader::new("First Reader’s", FONT, &frame, TextStyle::new(24)).unwrap();
        let mut tools = Tools::new(Some(&files.0));
        let send = |tools: &mut Tools, gesture| tools.touch(gesture, &reader, &frame, FONT);
        assert_eq!(send(&mut tools, Hold(115, 45)), Change::Opened);
        assert_eq!(tools.overlay.selected_word(&reader), Some("Reader’s"));
        assert_eq!(send(&mut tools, Hold(115, 45)), Change::None);
        assert_eq!(send(&mut tools, Tap(240, 400)), Change::None);
        assert_eq!(
            tools.lexicon.pending.as_ref().unwrap().job.remaining(),
            RECORDS_PER_STEP + 1
        );
        assert_eq!(send(&mut tools, Tap(240, 448)), Change::Closed);
        assert!(tools.lexicon.pending.is_none());
        assert_eq!(send(&mut tools, Hold(115, 45)), Change::Opened);
        assert_eq!(tools.advance(&reader), Change::None);
        assert!(tools.lexicon.pending.is_some());
        assert_eq!(send(&mut tools, Tap(240, 400)), Change::None);
        assert_eq!(send(&mut tools, Tap(240, 448)), Change::Closed);
        assert!(tools.lexicon.pending.is_none());
        assert!(!tools.overlay.is_open());
        assert_eq!(tools.advance(&reader), Change::None);
        assert_eq!(tools.open(), Change::Opened);
        assert_eq!(send(&mut tools, Tap(240, 424)), Change::Redraw);
        assert_eq!(tools.advance(&reader), Change::None);
        assert_eq!(tools.advance(&reader), Change::Redraw);
        assert_eq!(tools.overlay.selected_word(&reader), Some("First"));
        assert_eq!(send(&mut tools, Tap(115, 45)), Change::Redraw);
        assert_eq!(tools.overlay.selected_word(&reader), Some("Reader’s"));
        assert_eq!(send(&mut tools, Tap(240, 400)), Change::Closed);
        // A failed open replaces the pending selection with setup guidance.
        fs::remove_file(files.path("dict")).unwrap();
        assert_eq!(send(&mut tools, Hold(115, 45)), Change::Opened);
        assert_eq!(tools.advance(&reader), Change::None);
        assert_eq!(tools.overlay.selected_word(&reader), Some("Reader’s"));
        assert_eq!(send(&mut tools, Tap(240, 400)), Change::Closed);
    }

    #[test]
    fn a_lone_secondary_opens_directly_and_discovery_refreshes_in_slot_order() {
        use Command::{Back, Down, Select, Up};
        let files = Fixture::new();
        let frame = Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap();
        let reader = TextReader::new("sea", FONT, &frame, TextStyle::new(24)).unwrap();
        let mut tools = Tools::new(Some(&files.0));
        let press = |tools: &mut Tools, key| tools.command(key, &reader, &frame, FONT);
        files.install(&[("sea", b"Fourth")]);
        files.move_set("dictionary4");
        for name in [
            "dictionary.idx",
            "dictionary3.dict",
            "dictionary5.ifo",
            "other.ifo",
        ] {
            fs::write(files.0.join(name), b"ignored").unwrap();
        }
        open_dictionary(&mut tools, &reader, &frame);
        assert!(tools.loading());
        assert_eq!(tools.advance(&reader), Change::Redraw);
        assert_eq!(
            tools.lexicon.lookup("sea").unwrap().as_deref(),
            Some("Fourth")
        );
        assert_eq!(press(&mut tools, Back), Change::Closed);
        assert!(tools.lexicon.ready.is_none());

        files.install(&[("sea", b"Second")]);
        files.move_set("dictionary2");
        for (moves, definition) in [
            (&[Up][..], "Second"),
            (&[Down, Down], "Fourth"),
            (&[Down, Up], "Second"),
        ] {
            open_dictionary(&mut tools, &reader, &frame);
            assert!(matches!(tools.panel, Panel::Choose(picker) if picker.focus() == 0));
            assert_eq!(tools.advance(&reader), Change::None);
            for &key in moves {
                press(&mut tools, key);
            }
            assert_eq!(press(&mut tools, Select), Change::Redraw);
            assert!(tools.loading());
            assert_eq!(tools.advance(&reader), Change::Redraw);
            assert_eq!(
                tools.lexicon.lookup("sea").unwrap().as_deref(),
                Some(definition)
            );
            assert_eq!(press(&mut tools, Back), Change::Closed);
            assert!(tools.lexicon.ready.is_none());
        }
    }

    #[test]
    fn removing_a_slot_while_choosing_does_not_redirect_the_selection() {
        use Command::{Back, Down, Select};
        let files = Fixture::new();
        for stem in ["dictionary4", "dictionary3", "dictionary2"] {
            files.install(&[("sea", stem.as_bytes())]);
            files.move_set(stem);
        }
        files.install(&[("sea", b"First")]);
        let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let reader = TextReader::new("sea", FONT, &frame, TextStyle::new(24)).unwrap();
        let mut tools = Tools::new(Some(&files.0));
        let press = |tools: &mut Tools, key| tools.command(key, &reader, &frame, FONT);
        open_dictionary(&mut tools, &reader, &frame);
        let SlotSelection::Choose(picker) = tools.lexicon.slots().unwrap() else {
            panic!("expected four sets")
        };
        assert_eq!(picker.slots(), &[0, 1, 2, 3]);
        assert_eq!(press(&mut tools, Down), Change::Redraw);
        fs::remove_file(files.0.join("dictionary2.ifo")).unwrap();
        assert_eq!(press(&mut tools, Select), Change::Redraw);
        assert_eq!(tools.advance(&reader), Change::Redraw);
        assert!(tools.overlay.is_open());
        assert!(tools.lexicon.ready.is_none());
        assert_eq!(press(&mut tools, Back), Change::Closed);

        // A fresh visit picks up the removal. The second row is now slot 3.
        open_dictionary(&mut tools, &reader, &frame);
        assert_eq!(press(&mut tools, Down), Change::Redraw);
        assert_eq!(press(&mut tools, Select), Change::Redraw);
        assert_eq!(tools.advance(&reader), Change::Redraw);
        assert_eq!(
            tools.lexicon.lookup("sea").unwrap().as_deref(),
            Some("dictionary3")
        );
        assert_eq!(press(&mut tools, Back), Change::Closed);
    }

    #[test]
    fn choosing_cancelling_and_failing_validation_never_disturb_another_set() {
        use Command::{Back, Down, Select, Turn};
        let files = Fixture::new();
        files.install(&[("sea", b"Ocean")]);
        files.move_set("dictionary3");
        let mut entries = vec![("sea", b"Wrong".as_slice()); RECORDS_PER_STEP];
        entries.push(("apple", b"Out of order"));
        files.install(&entries);
        let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        let reader = TextReader::new("sea", FONT, &frame, TextStyle::new(24)).unwrap();
        let anchor = reader.position();
        let mut tools = Tools::new(Some(&files.0));
        let press = |tools: &mut Tools, key| tools.command(key, &reader, &frame, FONT);
        open_dictionary(&mut tools, &reader, &frame);
        assert_eq!(press(&mut tools, Down), Change::Redraw);
        assert_eq!(press(&mut tools, Turn(Input::Next)), Change::None);
        assert_eq!(press(&mut tools, Back), Change::Closed);
        assert_eq!(tools.advance(&reader), Change::None);

        for cancel in [true, false] {
            open_dictionary(&mut tools, &reader, &frame);
            assert_eq!(press(&mut tools, Select), Change::Redraw);
            assert_eq!(tools.advance(&reader), Change::None);
            assert_eq!(tools.lexicon.pending.as_ref().unwrap().job.remaining(), 1);
            assert_eq!(tools.lexicon.lookup("sea"), Ok(None));
            if !cancel {
                assert_eq!(tools.advance(&reader), Change::Redraw);
                assert!(tools.overlay.is_open());
                assert!(tools.overlay.selected_word(&reader).is_none());
                assert!(tools.lexicon.pending.is_none());
            }
            assert_eq!(press(&mut tools, Back), Change::Closed);
            assert!(tools.lexicon.pending.is_none());
            assert!(tools.lexicon.ready.is_none());
            assert_eq!(tools.advance(&reader), Change::None);
        }

        open_dictionary(&mut tools, &reader, &frame);
        assert_eq!(press(&mut tools, Down), Change::Redraw);
        assert_eq!(press(&mut tools, Select), Change::Redraw);
        assert_eq!(tools.advance(&reader), Change::Redraw);
        assert_eq!(tools.overlay.selected_word(&reader), Some("sea"));
        assert_eq!(
            tools.lexicon.lookup("sea").unwrap().as_deref(),
            Some("Ocean")
        );
        assert_eq!(press(&mut tools, Select), Change::Redraw);
        assert_eq!(press(&mut tools, Back), Change::Closed);
        assert!(tools.lexicon.ready.is_none());
        assert_eq!(reader.position(), anchor);
    }

    #[cfg(all(unix, not(target_os = "espidf")))]
    #[test]
    fn linked_components_do_not_mix_sets() {
        let files = Fixture::new();
        files.install(&[("sea", b"Ocean")]);
        files.move_set("dictionary4");
        let mut lexicon = Lexicon::new(Some(&files.0));
        for ext in ["ifo", "idx", "dict"] {
            files.install(&[("sea", b"Other")]);
            let path = files.path(ext);
            fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(files.0.join("dictionary4").with_extension(ext), &path)
                .unwrap();
            assert_eq!(lexicon.step(Load::Slot(0)), Err(DAMAGED));
            fs::remove_file(path).unwrap();
        }
        assert_eq!(lexicon.step(Load::Slot(3)), Ok(true));
        assert_eq!(lexicon.lookup("sea").unwrap().as_deref(), Some("Ocean"));
    }

    #[test]
    fn tools_dismiss_loading_and_unicode_definition_at_the_same_anchor() {
        let files = Fixture::new();
        let text = "À — “Cafe\u{301},” anyone?";
        let word = "Cafe\u{301}";
        let start = text.find(word).unwrap();
        let anchor = ReadingPosition {
            chapter: None,
            byte_offset: (start + 2) as u64,
        };
        for (width, height, format, size) in [
            (480, 800, PixelFormat::Mono1, 24),
            (800, 480, PixelFormat::Mono1, 24),
            (1236, 1648, PixelFormat::Gray8, 42),
        ] {
            let mut frame = Frame::with_format(width, height, format, usize::MAX).unwrap();
            let reader = TextReader::new(text, FONT, &frame, TextStyle::new(size)).unwrap();
            let mut screen = ReaderScreen::new(reader, FONT, size);
            assert_eq!(screen.restore(anchor), Ok(true));
            let reader = screen.reader();
            let mut tools = Tools::new(Some(&files.0));
            let send = |tools: &mut Tools, key| tools.command(key, reader, &frame, FONT);
            let open = |tools: &mut Tools| {
                assert_eq!(tools.open(), Change::Opened);
                assert_eq!(send(tools, Command::Down), Change::Redraw);
                assert_eq!(send(tools, Command::Select), Change::Redraw);
                assert!(tools.loading());
            };
            files.install(&[("old", b"old".as_slice()); RECORDS_PER_STEP + 1]);
            open(&mut tools);
            assert_eq!(tools.advance(reader), Change::None);
            assert_eq!(send(&mut tools, Command::Back), Change::Closed);
            assert!(tools.lexicon.pending.is_none());

            files.install(&[("cafe\u{301}", "Café".as_bytes())]);
            open(&mut tools);
            assert_eq!(tools.advance(reader), Change::Redraw);
            assert_eq!(send(&mut tools, Command::Down), Change::Redraw);
            assert_eq!(
                tools.overlay.selected_range(reader),
                Some(start..start + word.len())
            );
            let selected = tools.overlay.selected_word(reader).unwrap();
            assert_eq!(
                tools.lexicon.lookup(selected).unwrap().as_deref(),
                Some("Café")
            );
            assert_eq!(send(&mut tools, Command::Select), Change::Redraw);
            assert!(tools.draw(reader, &mut frame, FONT).unwrap());
            assert_eq!(
                tools.command(Command::Back, reader, &frame, FONT),
                Change::Closed
            );
            assert!(tools.lexicon.ready.is_none());
            assert_eq!(screen.anchor(), anchor);
        }
    }

    #[test]
    fn maximum_word_count_metadata_and_lookup_on_a_small_host_stack() {
        const WORDS: usize = 250_000;
        const OFFSET: u32 = 32 * 1024 * 1024;
        const SIZE: usize = 8192;
        let files = Fixture::new();
        // The repeated keys share a definition far into a sparse file. Build the
        // 3 MB index in small chunks outside the constrained thread.
        let mut record = b"sea\0".to_vec();
        record.extend_from_slice(&OFFSET.to_be_bytes());
        record.extend_from_slice(&(SIZE as u32).to_be_bytes());
        let chunk = record.repeat(250);
        let mut index = File::create(files.path("idx")).unwrap();
        for _ in 0..WORDS / 250 {
            index.write_all(&chunk).unwrap();
        }
        drop(index);
        files.metadata(WORDS, WORDS * record.len());
        let mut metadata = fs::read(files.path("ifo")).unwrap();
        metadata.resize(MAX_METADATA as usize, b'\n');
        fs::write(files.path("ifo"), metadata).unwrap();
        let mut data = File::create(files.path("dict")).unwrap();
        data.seek(SeekFrom::Start(u64::from(OFFSET))).unwrap();
        data.write_all(&[b'x'; SIZE]).unwrap();
        drop(data);

        let stack = if cfg!(debug_assertions) {
            128 * 1024
        } else {
            32 * 1024
        };
        println!(
            "Lexicon {} bytes, boxed validation {} bytes, requested stack {stack} bytes",
            size_of::<Lexicon>(),
            size_of::<Validation>()
        );
        assert!(size_of::<Lexicon>() <= 128);
        // Includes the optional second sparse index and all four file stamps.
        assert!(size_of::<Validation>() <= 3072);
        std::thread::Builder::new()
            .stack_size(stack)
            .spawn(move || {
                let mut lexicon = Lexicon::new(Some(&files.0));
                for _ in 1..WORDS.div_ceil(RECORDS_PER_STEP) {
                    assert_eq!(lexicon.step(Load::Slot(0)), Ok(false));
                }
                assert_eq!(lexicon.step(Load::Slot(0)), Ok(true));
                let definition = lexicon.lookup("Sea").unwrap().unwrap();
                assert_eq!(definition.len(), SIZE);
                assert!(definition.bytes().all(|b| b == b'x'));
                lexicon.cancel();
            })
            .unwrap()
            .join()
            .unwrap();
    }
    #[test]
    fn named_sets_fill_unused_slots_and_keep_selected_paths_until_dismissed() {
        let files = Fixture::new();
        let dir = files.0.join("Dictionaries");
        fs::create_dir_all(dir.join("Marine")).unwrap();
        files.install(&[("sea", b"<p>Ocean &amp; tide</p>")]);
        let info = fs::read_to_string(files.path("ifo")).unwrap();
        fs::write(
            files.path("ifo"),
            info.replace("sequence=m", "sequence=h\nsynwordcount=1"),
        )
        .unwrap();
        files.move_set("Dictionaries/Marine/words");
        fs::write(dir.join("Marine/words.syn"), b"waters\0\0\0\0\0").unwrap();
        files.install(&[("sea", b"Legacy")]);
        files.move_set("dictionary2");
        files.install(&[("sea", b"Another")]);
        files.move_set("Dictionaries/World");
        for ignored in [".index.ifo", "._gcide.ifo", "partial.idx"] {
            fs::write(dir.join(ignored), b"ignored").unwrap();
        }
        let mut lex = Lexicon::new(Some(&files.0));
        let SlotSelection::Choose(choices) = lex.slots().unwrap() else {
            panic!()
        };
        assert_eq!(choices.slots(), &[0, 1, 2]);
        lex.labels(|titles| assert_eq!(&titles[..3], ["Marine", "Dictionary 2", "World"]));
        for (slot, word, text) in [
            (0, "waters", "Ocean & tide"),
            (1, "Sea", "Legacy"),
            (2, "sea", "Another"),
        ] {
            assert_eq!(lex.start_touch(Load::Slot(slot)), Ok(true));
            assert_eq!(lex.lookup(word).unwrap().as_deref(), Some(text));
            lex.cancel();
        }
        fs::remove_file(dir.join("Marine/words.ifo")).unwrap();
        assert_eq!(lex.start_touch(Load::Slot(0)), Err(UNREADABLE));
    }

    #[test]
    fn checkpoints_survive_restart_but_damage_restarts_validation() {
        let files = Fixture::new();
        files.install(&[("sea", b"Ocean".as_slice()); 129]);
        let path = cache::path(&files.0, 0);
        let mut lex = Lexicon::new(Some(&files.0));
        let slot = Load::Slot(0);
        assert_eq!(lex.start_touch(slot), Ok(false));
        assert_eq!(lex.step(slot), Ok(false));
        lex.cancel();
        assert!(!path.exists());
        for expected in [false, false, true] {
            assert_eq!(lex.step(slot), Ok(expected));
        }
        let bytes = fs::read(&path).unwrap();
        assert!(bytes.len() < 128 && !bytes.windows(5).any(|w| w == b"Ocean"));
        lex.cancel();
        // Forget the SD copy to confirm the warm path survives by itself.
        fs::remove_file(&path).unwrap();
        assert_eq!(lex.start_touch(slot), Ok(true));
        assert_eq!(lex.lookup("Sea").unwrap().as_deref(), Some("Ocean"));
        assert!(!path.exists());
        drop(lex);
        fs::write(&path, &bytes).unwrap();
        let mut fresh = Lexicon::new(Some(&files.0));
        assert_eq!(fresh.start_touch(slot), Ok(true));
        assert_eq!(fresh.lookup("Sea").unwrap().as_deref(), Some("Ocean"));
        drop(fresh);
        let mut damaged = bytes.clone();
        damaged[18] ^= 1;
        fs::write(&path, &damaged).unwrap();
        let mut retry = Lexicon::new(Some(&files.0));
        assert_eq!(retry.start_touch(slot), Ok(false));
        for expected in [false, false, true] {
            assert_eq!(retry.step(slot), Ok(expected));
        }
        assert_eq!(fs::read(&path).unwrap(), bytes);
        retry.cancel();
        // Equal size and timestamp on a FAT-like replacement: sample the tail.
        let index = files.path("idx");
        let prior = fs::metadata(&index).unwrap().modified().unwrap();
        let mut fh = File::options().write(true).open(&index).unwrap();
        fh.seek(SeekFrom::End(-12)).unwrap();
        fh.write_all(b"air").unwrap();
        fh.set_modified(prior).unwrap();
        drop(fh);
        assert_eq!(retry.start_touch(slot), Ok(false));
        assert_eq!(retry.step(slot), Ok(false));
        assert_eq!(retry.step(slot), Ok(false));
        assert_eq!(retry.step(slot), Err(DAMAGED));
    }

    #[test]
    fn blocked_cache_path_never_prevents_lookup_or_warm_reuse() {
        let files = Fixture::new();
        files.install(&[("sea", b"Ocean".as_slice()); 65]);
        let path = cache::path(&files.0, 0);
        fs::write(&path, b"unrelated file, do not overwrite").unwrap();
        let mut lex = Lexicon::new(Some(&files.0));
        assert_eq!(lex.step(Load::Slot(0)), Ok(false));
        assert_eq!(lex.step(Load::Slot(0)), Ok(true));
        lex.cancel();
        assert_eq!(lex.start_touch(Load::Slot(0)), Ok(true));
        assert_eq!(lex.lookup("sea").unwrap().as_deref(), Some("Ocean"));
        assert_eq!(fs::read(path).unwrap(), b"unrelated file, do not overwrite");
    }

    #[cfg(all(unix, not(target_os = "espidf")))]
    #[test]
    fn named_parent_replacement_and_cache_links_never_escape_state() {
        use std::os::unix::fs::symlink;
        let files = Fixture::new();
        let external = Fixture::new();
        external.install(&[("sea", b"Other")]);
        let dir = files.0.join("Dictionaries");
        fs::create_dir_all(dir.join("Marine")).unwrap();
        symlink(&external.0, dir.join("Linked")).unwrap();
        files.install(&[("sea", b"Ocean".as_slice()); 65]);
        files.move_set("Dictionaries/Marine/dictionary");
        let cache = cache::path(&files.0, 0);
        symlink(external.path("dict"), &cache).unwrap();
        let mut lex = Lexicon::new(Some(&files.0));
        assert_eq!(lex.slots().unwrap(), SlotSelection::Open(0));
        assert_eq!(lex.step(Load::Slot(0)), Ok(false));
        assert_eq!(lex.step(Load::Slot(0)), Ok(true));
        lex.cancel();
        assert_eq!(fs::read(external.path("dict")).unwrap(), b"Other");
        assert!(cache.is_symlink());
        fs::rename(dir.join("Marine"), dir.join("Old")).unwrap();
        symlink(&external.0, dir.join("Marine")).unwrap();
        assert_eq!(lex.start_touch(Load::Slot(0)), Err(UNREADABLE));
    }
}
