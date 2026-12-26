//! Named collections belong to the local library profile. Member identity is
//! always the content BookId. Stamps only help identify unchecked text rows.
//! The file is bounded independently of the number of files in the folder.
use sinopia_core::BookId;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{BufWriter, Read, Write},
    path::Path,
};

const FILE: &str = "library-collections-v1";
// Even a full set of 100-byte stamps and 4-byte Unicode names fits 1 MiB.
const MAX_BYTES: usize = 1 << 20;
const MAX_COLLECTIONS: usize = 128;
const MAX_MEMBERS: usize = 8192; // total across collections
const INVALID: &str = "Cannot read collections";
const FULL: &str = "Collections full";
const SAVE: &str = "Could not save collections";
const CHANGED: &str = "Collections changed. Reopen library";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(PartialEq, Eq)]
pub struct Collection {
    name: String,
    // Sorted by BookId for lookup during in-memory filtering.
    members: Vec<(BookId, String)>,
}

impl Collection {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn len(&self) -> usize {
        self.members.len()
    }

    pub fn contains(&self, id: BookId) -> bool {
        self.members.binary_search_by_key(&id, |m| m.0).is_ok()
    }
}

#[derive(Default)]
pub struct Collections {
    entries: Vec<Collection>,
    hints: HashMap<String, String>,
}

impl Collections {
    pub fn entries(&self) -> &[Collection] {
        &self.entries
    }

    pub fn has_text(&self) -> bool {
        !self.hints.is_empty()
    }

    pub fn key(&self, stamp: Option<&str>) -> Option<&str> {
        self.hints.get(stamp?).map(String::as_str)
    }

    fn index(&mut self) -> Result<()> {
        self.hints.clear();
        for (id, stamp) in self.entries.iter().flat_map(|c| &c.members) {
            if !stamp.is_empty() {
                self.hints.try_reserve(1).map_err(|_| FULL)?;
                self.hints.insert(stamp.clone(), id.to_string());
            }
        }
        Ok(())
    }

    fn name(&self, name: &str, except: Option<usize>) -> Result<String> {
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            return Err("Enter a collection name");
        }
        let name = name.trim();
        if name.chars().count() > 48 {
            return Err("Use at most 48 characters");
        }
        let key = name.to_lowercase();
        if self
            .entries
            .iter()
            .enumerate()
            .any(|(i, c)| Some(i) != except && c.name.to_lowercase() == key)
        {
            return Err("That name is already in use");
        }
        Ok(name.to_owned())
    }

    pub fn create(&mut self, name: &str) -> Result<usize> {
        let name = self.name(name, None)?;
        let index = self.entries.len();
        if index >= MAX_COLLECTIONS {
            return Err(FULL);
        }
        self.entries.try_reserve(1).map_err(|_| FULL)?;
        self.entries.push(Collection {
            name,
            members: Vec::new(),
        });
        Ok(index)
    }

    pub fn rename(&mut self, index: usize, name: &str) -> Result<()> {
        let name = self.name(name, Some(index))?;
        self.entries.get_mut(index).ok_or(CHANGED)?.name = name;
        Ok(())
    }

    pub fn delete(&mut self, index: usize) -> Result<()> {
        if index >= self.entries.len() {
            return Err(CHANGED);
        }
        self.entries.remove(index);
        Ok(())
    }

    pub fn toggle(&mut self, index: usize, id: BookId, stamp: Option<&str>) -> Result<bool> {
        let full = self.entries.iter().map(Collection::len).sum::<usize>() >= MAX_MEMBERS;
        let members = &mut self.entries.get_mut(index).ok_or(CHANGED)?.members;
        match members.binary_search_by_key(&id, |m| m.0) {
            Ok(at) => {
                members.remove(at);
                Ok(false)
            }
            Err(at) => {
                if full {
                    return Err(FULL);
                }
                members.try_reserve(1).map_err(|_| FULL)?;
                members.insert(at, (id, stamp.unwrap_or_default().to_owned()));
                Ok(true)
            }
        }
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join(FILE);
        let len = match path.symlink_metadata() {
            Ok(meta) if meta.is_file() && meta.len() <= MAX_BYTES as u64 => meta.len() as usize,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            _ => return Err(INVALID),
        };
        let mut text = String::new();
        text.try_reserve_exact(len + 1).map_err(|_| FULL)?;
        File::open(path)
            .and_then(|f| f.take(len as u64 + 1).read_to_string(&mut text))
            .map_err(|_| INVALID)?;
        if text.len() != len {
            return Err(INVALID);
        }
        let mut next = Self::default();
        let mut count = 0;
        // An explicit terminator catches a write truncated on a line boundary.
        let records = text.strip_suffix("end\n").ok_or(INVALID)?;
        if !records.is_empty() && !records.ends_with('\n') {
            return Err(INVALID);
        }
        for line in records.lines() {
            if let Some(name) = line.strip_prefix("+ ") {
                next.create(name).map_err(|_| INVALID)?;
            } else {
                count += 1;
                let (key, stamp) = line.split_once(' ').ok_or(INVALID)?;
                let id = BookId::from_key(key).ok_or(INVALID)?;
                let members = &mut next.entries.last_mut().ok_or(INVALID)?.members;
                if count > MAX_MEMBERS
                    || stamp.len() > 100
                    || !stamp.bytes().all(|b| b.is_ascii_digit() || b == b'-')
                    || members.last().is_some_and(|m| m.0 >= id)
                {
                    return Err(INVALID);
                }
                members.try_reserve(1).map_err(|_| FULL)?;
                members.push((id, stamp.to_owned()));
            }
        }
        next.index()?;
        Ok(next)
    }

    fn write(&self, file: File) -> std::io::Result<()> {
        let mut out = BufWriter::new(file);
        for entry in &self.entries {
            writeln!(out, "+ {}", entry.name)?;
            for (id, stamp) in &entry.members {
                writeln!(out, "{id} {stamp}")?;
            }
        }
        writeln!(out, "end")?;
        out.flush()?;
        out.get_ref().sync_all()
    }

    /// A stale menu index must never delete a different collection. Compare
    /// against a fresh read under the writer lock, then publish only on rename.
    pub fn edit<T>(
        &mut self,
        dir: Option<&Path>,
        apply: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let dir = dir.ok_or("No library state directory")?;
        fs::create_dir_all(dir).map_err(|_| SAVE)?;
        let lock_path = dir.join("library-collections-v1.lock");
        match lock_path.symlink_metadata() {
            Ok(meta) if meta.is_file() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(SAVE),
        }
        let lock = File::options()
            .read(true)
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock_path)
            .map_err(|_| SAVE)?;
        lock.try_lock().map_err(|_| "Collections busy. Try again")?;
        let mut next = Self::load(dir)?;
        if self.entries != next.entries {
            return Err(CHANGED);
        }
        let result = apply(&mut next)?;
        next.index()?;
        let path = dir.join(FILE);
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        let file = File::create_new(&temp).map_err(|_| SAVE)?;
        if next
            .write(file)
            .and_then(|()| fs::rename(&temp, path))
            .is_err()
        {
            let _ = fs::remove_file(temp);
            return Err(SAVE);
        }
        *self = next;
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
