use super::{BookId, ProgressStore, ReadingPosition, record};
use sinopia_core::{CacheKey, MAX_CACHE_RECORD, ReaderCache};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

mod position;

/// One small record per book under a host-selected directory.
pub struct FileProgressStore {
    directory: PathBuf,
    fat: bool,
}

impl FileProgressStore {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
            fat: false,
        }
    }

    /// For a single writer on a FAT volume where rename cannot replace
    /// an existing file. Keep the preceding record for interrupted updates.
    pub fn on_fat(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
            fat: true,
        }
    }

    /// Stage a single-writer FAT position during a display refresh. Invoke
    /// the returned commit only after acknowledgement, before any other
    /// position write. Discarding it leaves an ignored, reusable .new file.
    pub fn stage_fat_position(
        &self,
        book: BookId,
        position: ReadingPosition,
    ) -> io::Result<impl FnOnce() -> io::Result<()> + use<>> {
        if !self.fat {
            return Err(io::ErrorKind::Unsupported.into());
        }
        fs::create_dir_all(&self.directory)?;
        let path = self.path(book);
        fat::stage(&path, &record::encode(position), record::decode)?;
        Ok(move || fat::publish(&path, record::decode))
    }

    fn path(&self, book: BookId) -> PathBuf {
        self.directory.join(format!("{book}.position"))
    }
}

fn read_record<T>(path: &Path, decode: fn(&str) -> Option<T>) -> io::Result<Option<T>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(65).read_to_end(&mut bytes)?;
    if bytes.len() > 64 {
        return Ok(None);
    }
    Ok(std::str::from_utf8(&bytes).ok().and_then(decode))
}

/// Small, single-writer FAT records (up to 64 bytes of UTF-8). Reserve
/// the same file stem with .new and .bak extensions for each record.
pub mod fat {
    use super::*;

    pub fn load<T>(path: &Path, decode: fn(&str) -> Option<T>) -> io::Result<Option<T>> {
        match read_record(path, decode)? {
            None => read_record(&path.with_extension("bak"), decode),
            value => Ok(value),
        }
    }

    pub fn save<T>(path: &Path, value: &str, decode: fn(&str) -> Option<T>) -> io::Result<()> {
        stage(path, value, decode)?;
        publish(path, decode)
    }

    pub(super) fn stage<T>(
        path: &Path,
        value: &str,
        decode: fn(&str) -> Option<T>,
    ) -> io::Result<()> {
        if value.len() > 64 || decode(value).is_none() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let staged = path.with_extension("new");
        // A host-backed card can have links that FAT cannot represent.
        // Truncating an alias here could destroy the sole committed backup
        // before rotation even begins. ESP-IDF needs no lstat support.
        #[cfg(not(target_os = "espidf"))]
        match staged.symlink_metadata() {
            Ok(meta) => {
                if !meta.is_file() {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                #[cfg(unix)]
                if std::os::unix::fs::MetadataExt::nlink(&meta) > 1 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let mut file = File::create(&staged)?;
        file.write_all(value.as_bytes())?;
        file.sync_all()
    }

    pub(super) fn publish<T>(path: &Path, decode: fn(&str) -> Option<T>) -> io::Result<()> {
        let staged = path.with_extension("new");
        let backup = path.with_extension("bak");
        // Never remove the only valid record. A reset between the two
        // renames leaves the backup readable and the staging file reusable.
        if read_record(path, decode)?.is_some() {
            if backup.try_exists()? {
                fs::remove_file(&backup)?;
            }
            fs::rename(path, backup)?;
        } else if path.try_exists()? {
            fs::remove_file(path)?;
        }
        fs::rename(staged, path)
    }
}

impl ProgressStore for FileProgressStore {
    type Error = io::Error;

    fn has_legacy_epub(&self) -> io::Result<bool> {
        let entries = match fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "position")
                && entry.file_type().is_ok_and(|t| t.is_file())
                && let Ok(mut file) = File::open(path)
            {
                let mut buf = [0; 64];
                if let Ok(n) = file.read(&mut buf)
                    && let Ok(value) = std::str::from_utf8(&buf[..n])
                    && record::legacy(value)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn load(&self, book: BookId) -> io::Result<Option<ReadingPosition>> {
        let path = self.path(book);
        if self.fat {
            fat::load(&path, record::decode)
        } else {
            read_record(&path, record::decode)
        }
    }

    fn save(&mut self, book: BookId, position: ReadingPosition) -> io::Result<()> {
        fs::create_dir_all(&self.directory)?;
        let path = self.path(book);
        if self.fat {
            return fat::save(&path, &record::encode(position), record::decode);
        }
        position::publish(&path, position, || Ok(()))
    }
}

/// Fixed slots in a disposable, seekable file. No directory scan or in-memory
/// table is needed, even on an SD card. The core's checksum rejects torn
/// writes and collisions. The progress store lives in a separate file.
pub struct FileCache {
    file: std::cell::RefCell<File>,
    text_slots: u32,
    index_slots: u32,
}

impl FileCache {
    pub fn open(directory: impl AsRef<std::path::Path>) -> io::Result<Self> {
        Self::with_slots(directory, 8192, 128)
    }

    /// Choose the maximum number of text and layout records on the device.
    pub fn with_slots(
        directory: impl AsRef<std::path::Path>,
        text_slots: u32,
        index_slots: u32,
    ) -> io::Result<Self> {
        if text_slots == 0 || index_slots == 0 || text_slots.checked_add(index_slots).is_none() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        fs::create_dir_all(&directory)?;
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(directory.as_ref().join("sinopia-epub-v1.cache"))?;
        Ok(Self {
            file: file.into(),
            text_slots,
            index_slots,
        })
    }

    fn slot(&self, key: CacheKey) -> io::Result<std::cell::RefMut<'_, File>> {
        let mut file = self.file.borrow_mut();
        let slot = key.slot(self.text_slots, self.index_slots);
        file.seek(SeekFrom::Start(
            u64::from(slot) * (MAX_CACHE_RECORD as u64 + 2),
        ))?;
        Ok(file)
    }
}

impl ReaderCache for FileCache {
    fn load(&self, key: CacheKey) -> Option<Vec<u8>> {
        let mut file = self.slot(key).ok()?;
        let mut len = [0; 2];
        file.read_exact(&mut len).ok()?;
        let n = u16::from_le_bytes(len) as usize;
        if !(1..=MAX_CACHE_RECORD).contains(&n) {
            return None;
        }
        let mut bytes = vec![0; n];
        file.read_exact(&mut bytes).ok()?;
        Some(bytes)
    }

    fn store(&self, key: CacheKey, record: &[u8]) {
        if record.len() <= MAX_CACHE_RECORD
            && let Ok(mut file) = self.slot(key)
        {
            let _ = file
                .write_all(&(record.len() as u16).to_le_bytes())
                .and_then(|()| file.write_all(record));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::{Frame, Publication, ReadAt, TextReader, TextStyle};
    use std::{cell::Cell, env, rc::Rc, time::SystemTime};

    const SAMPLE: &[u8] = include_bytes!("../tests/fixtures/the-tide-clock.epub");
    const FONT: &[u8] = include_bytes!("../tests/fixtures/LiberationSerif-Regular.ttf");

    struct Source<'a>(&'a Cell<usize>);

    impl ReadAt for Source<'_> {
        type Error = &'static str;
        fn size(&self) -> Result<u64, Self::Error> {
            Ok(SAMPLE.len() as u64)
        }
        fn read_exact_at(&self, at: u64, out: &mut [u8]) -> Result<(), Self::Error> {
            self.0.set(self.0.get() + out.len());
            SAMPLE.read_exact_at(at, out).map_err(|_| "short read")
        }
    }

    #[test]
    fn file_cache_reopens_and_rejects_collisions_and_truncation() {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("sinopia-cache-{}-{stamp}", std::process::id()));
        let reads = Cell::new(0);
        let frame = Frame::new(480, 800, 384000).unwrap();
        let open = |chapter| {
            let cache = FileCache::with_slots(&dir, 1, 1).unwrap();
            let book = Publication::open(Source(&reads)).unwrap().with_cache(cache);
            reads.set(0); // Exclude discovery of the container and ZIP directory.
            let mut reader = TextReader::from_publication(
                Rc::new(book),
                chapter,
                FONT,
                &frame,
                TextStyle::new(24),
            )
            .unwrap();
            reader.try_index_more(100).unwrap();
            reader.page_text().to_owned()
        };
        let original = open(1);
        assert!(reads.get() > 0);
        assert_eq!(open(1), original);
        assert_eq!(reads.get(), 0);
        assert_ne!(open(2), original);
        assert_eq!(open(1), original);
        assert!(reads.get() > 0);
        let path = dir.join("sinopia-epub-v1.cache");
        assert!(fs::metadata(&path).unwrap().len() <= 2 * 6144);
        fs::write(path, [0xff; 8]).unwrap();
        assert_eq!(open(1), original);
        assert!(reads.get() > 0);
        fs::remove_dir_all(dir).unwrap();
    }
}
