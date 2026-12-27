//! Opened titles displaced from the 64-entry recent list. This is a sorting
//! hint only. The reader still verifies the content key and loads its save.
use sinopia_core::BookId;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::Path,
};

const NAME: &str = "library-continue-v1";
const LIMIT: usize = 16_384;
const BYTES: usize = LIMIT * (16 + 1 + 100 + 1);

#[derive(Default)]
pub(super) struct Older {
    entries: Vec<(String, String)>,
    ids: HashMap<String, usize>,
    stamps: HashMap<String, usize>,
}

impl Older {
    pub fn load(dir: Option<&Path>) -> io::Result<Self> {
        let Some(dir) = dir else {
            return Ok(Self::default());
        };
        let path = dir.join(NAME);
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let invalid = || io::Error::other("Invalid Continue Reading history");
        if !meta.is_file() || meta.len() > BYTES as u64 {
            return Err(invalid());
        }
        let mut data = String::new();
        data.try_reserve_exact(meta.len() as usize)
            .map_err(io::Error::other)?;
        File::open(path)?
            .take(BYTES as u64 + 1)
            .read_to_string(&mut data)?;
        if data.len() > BYTES || !data.ends_with('\n') {
            return Err(invalid());
        }
        let mut older = Self::default();
        for line in data.lines() {
            let (id, stamp) = line.split_once(' ').ok_or_else(invalid)?;
            if older.entries.len() >= LIMIT
                || BookId::from_key(id).is_none()
                || stamp.len() > 100
                || !stamp.bytes().all(|b| b == b'-' || b.is_ascii_digit())
            {
                return Err(invalid());
            }
            older.entries.try_reserve(1).map_err(io::Error::other)?;
            older.entries.push((id.to_owned(), stamp.to_owned()));
        }
        older.index()?;
        Ok(older)
    }

    fn index(&mut self) -> io::Result<()> {
        self.ids.clear();
        self.stamps.clear();
        self.ids
            .try_reserve(self.entries.len())
            .map_err(io::Error::other)?;
        self.stamps
            .try_reserve(self.entries.len())
            .map_err(io::Error::other)?;
        for (rank, (id, stamp)) in self.entries.iter().enumerate() {
            self.ids.insert(id.clone(), rank);
            if !stamp.is_empty() {
                self.stamps.entry(stamp.clone()).or_insert(rank);
            }
        }
        Ok(())
    }

    pub fn has_text(&self) -> bool {
        !self.stamps.is_empty()
    }

    pub fn rank(&self, id: Option<BookId>, stamp: Option<&str>) -> Option<usize> {
        match id {
            Some(id) => self.ids.get(&id.to_string()),
            None => self.stamps.get(stamp?),
        }
        .copied()
    }

    pub fn push(&mut self, entry: (String, String), dir: Option<&Path>) -> io::Result<()> {
        self.entries.retain(|(id, _)| *id != entry.0);
        self.entries.truncate(LIMIT - 1);
        self.entries.try_reserve(1).map_err(io::Error::other)?;
        self.entries.insert(0, entry);
        self.index()?;
        let Some(dir) = dir else { return Ok(()) };
        fs::create_dir_all(dir)?;
        let path = dir.join(NAME);
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = BufWriter::new(File::create_new(&temp)?);
        let result = (|| {
            for (id, hint) in &self.entries {
                writeln!(file, "{id} {hint}")?;
            }
            file.flush()?;
            drop(file);
            fs::rename(&temp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}
