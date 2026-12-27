//! Opened titles displaced from the 64-entry recent list. This is a sorting
//! hint only. The reader still verifies the content key and loads its save.
use sinopia_core::BookId;
use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::Path,
};

const NAME: &str = "library-continue-v1";
const LIMIT: usize = 16_384;
const BYTES: usize = LIMIT * (16 + 1 + 100 + 1);

#[derive(Default)]
pub(super) struct Older {
    entries: Vec<(BookId, String)>,
    ids: Vec<usize>,
    stamps: Vec<usize>,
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
            let id = BookId::from_key(id).ok_or_else(invalid)?;
            if older.entries.len() >= LIMIT
                || stamp.len() > 100
                || !stamp.bytes().all(|b| b == b'-' || b.is_ascii_digit())
            {
                return Err(invalid());
            }
            older.entries.try_reserve(1).map_err(io::Error::other)?;
            older.entries.push((id, stamp.to_owned()));
        }
        older.index()?;
        Ok(older)
    }

    // Both indexes borrow the strings in the ordered records by rank.
    // No copy of the stamp and no allocation for a rank lookup.
    fn index(&mut self) -> io::Result<()> {
        self.ids
            .try_reserve(self.entries.len())
            .map_err(io::Error::other)?;
        self.stamps
            .try_reserve(self.entries.len())
            .map_err(io::Error::other)?;
        self.ids.extend(0..self.entries.len());
        self.stamps
            .extend((0..self.entries.len()).filter(|&i| !self.entries[i].1.is_empty()));
        self.ids.sort_unstable_by_key(|&i| self.entries[i].0);
        self.stamps
            .sort_unstable_by_key(|&i| (&self.entries[i].1, i));
        Ok(())
    }

    pub fn has_text(&self) -> bool {
        !self.stamps.is_empty()
    }

    pub fn id(&self, rank: usize) -> BookId {
        self.entries[rank].0
    }

    pub fn rank(&self, id: Option<BookId>, stamp: Option<&str>) -> Option<usize> {
        if let Some(id) = id {
            let index = self
                .ids
                .binary_search_by_key(&id, |&i| self.entries[i].0)
                .ok()?;
            return Some(self.ids[index]);
        }
        let stamp = stamp?;
        let index = self
            .stamps
            .partition_point(|&i| self.entries[i].1.as_str() < stamp);
        let rank = *self.stamps.get(index)?;
        (self.entries[rank].1 == stamp).then_some(rank)
    }

    pub fn push(&mut self, entry: (String, String), dir: Option<&Path>) -> io::Result<()> {
        let id =
            BookId::from_key(&entry.0).ok_or_else(|| io::Error::other("Invalid recent key"))?;
        let removed = self.rank(Some(id), None).unwrap_or(LIMIT - 1);
        self.entries.try_reserve(1).map_err(io::Error::other)?;
        self.ids.try_reserve(1).map_err(io::Error::other)?;
        self.stamps.try_reserve(1).map_err(io::Error::other)?;
        if removed < self.entries.len() {
            self.entries.remove(removed);
        }
        self.entries.insert(0, (id, entry.1));
        // Move the new record to the front, updating the two sorted
        // indexes in a single pass instead of sorting them on each open.
        for index in [&mut self.ids, &mut self.stamps] {
            index.retain_mut(|rank| {
                if *rank == removed {
                    return false;
                }
                *rank += usize::from(*rank < removed);
                true
            });
        }
        let index = self.ids.partition_point(|&i| self.entries[i].0 < id);
        self.ids.insert(index, 0);
        if !self.entries[0].1.is_empty() {
            let index = self
                .stamps
                .partition_point(|&i| self.entries[i].1 < self.entries[0].1);
            self.stamps.insert(index, 0);
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_history_uses_bounded_heap_and_keeps_sorted_lookups_across_eviction() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(NAME);
        let mut file = BufWriter::new(File::create(&path).unwrap());
        for i in (0..LIMIT).rev() {
            writeln!(file, "{i:016x} {i:0100}").unwrap();
        }
        file.flush().unwrap();
        drop(file);
        assert_eq!(path.metadata().unwrap().len(), BYTES as u64);
        // Count only the Rust heap for loading, indexing and releasing the
        // maximum snapshot. Excludes the fixture, stack, shelf and OS caches.
        let peak = allocation_counter::measure(|| {
            let older = Older::load(Some(dir.path())).unwrap();
            assert_eq!(older.entries.len(), LIMIT);
        });
        assert!(peak.bytes_max < 5 << 20, "{peak:?}");

        let mut older = Older::load(Some(dir.path())).unwrap();
        let key = |i: usize| BookId::from_key(&format!("{i:016x}")).unwrap();
        let first = key(1);
        let hint = format!("{:0100}", 1);
        let probe = allocation_counter::measure(|| {
            assert_eq!(older.rank(Some(first), None), Some(LIMIT - 2));
            assert_eq!(older.rank(None, Some(&hint)), Some(LIMIT - 2));
        });
        assert_eq!(probe.count_total, 0);
        older.push((first.to_string(), "1".into()), None).unwrap();
        assert_eq!(older.rank(None, Some(&hint)), None);
        assert_eq!(older.rank(None, Some("1")), Some(0));
        assert_eq!(older.rank(Some(first), None), Some(0));
        older
            .push((key(LIMIT).to_string(), String::new()), Some(dir.path()))
            .unwrap();
        assert_eq!(older.rank(None, Some("1")), Some(1));
        assert_eq!(older.rank(Some(key(0)), None), None);
        let reloaded = Older::load(Some(dir.path())).unwrap();
        assert_eq!(older.ids, reloaded.ids);
        assert_eq!(older.stamps, reloaded.stamps);
        assert_eq!(reloaded.entries.len(), LIMIT);
    }

    #[test]
    fn malformed_history_is_not_replaced_on_the_next_eviction() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(NAME);
        let damaged = "0000000000000001 3-5-7";
        fs::write(&path, damaged).unwrap();
        let mut recent = super::super::Recent::load(Some(dir.path().to_owned()));
        assert!(recent.history_error().is_some());
        for i in 0..64 {
            recent
                .opened(BookId::for_text(&i.to_string()), None)
                .unwrap();
        }
        assert!(recent.opened(BookId::for_text("overflow"), None).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), damaged);
        File::create(&path)
            .unwrap()
            .set_len(BYTES as u64 + 1)
            .unwrap();
        assert!(Older::load(Some(dir.path())).is_err());
    }
}
