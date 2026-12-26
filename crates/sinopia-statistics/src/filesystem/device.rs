//! Cumulative, undated activity imported from one reader of each kind.
//! These checkpoints never consume a Desktop session ID or start a timer.
use super::{BookId, FileStore, publish};
use crate::Totals;
use std::{
    format, fs,
    io::{self, Read},
    path::Path,
    string::ToString,
};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Device {
    X4Pro,
    Kindle,
}

impl Device {
    fn filename(self) -> &'static str {
        match self {
            Self::X4Pro => "x4-pro.device",
            Self::Kindle => "kindle.device",
        }
    }

    pub(crate) fn from_filename(name: &str) -> Option<Self> {
        [Self::X4Pro, Self::Kindle]
            .into_iter()
            .find(|slot| slot.filename() == name)
    }

    fn decode(self, book: BookId, bytes: &[u8]) -> Option<Totals> {
        let (data, crc) = core::str::from_utf8(bytes)
            .ok()?
            .strip_suffix('\n')?
            .rsplit_once(' ')?;
        if crc.len() != 8
            || crc32fast::hash(data.as_bytes()) != u32::from_str_radix(crc, 16).ok()?
        {
            return None;
        }
        let mut fields = data.split(' ');
        if fields.next()? != "1"
            || fields.next()? != book.to_string()
            || fields.next()? != self.filename()
        {
            return None;
        }
        let sessions = fields.next()?.parse().ok()?;
        let turns = fields.next()?.parse().ok()?;
        let active_ms = fields.next()?.parse().ok()?;
        (sessions > 0 && fields.next().is_none()).then_some(Totals {
            sessions,
            turns,
            active_ms,
            undated_ms: active_ms,
            today_ms: None,
        })
    }

    pub(crate) fn read(self, path: &Path, book: BookId) -> io::Result<Option<Totals>> {
        let meta = match path.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        if !meta.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&meta) > 1 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // Even three u64::MAX counters fit in 128 bytes. Refuse trailing bytes.
        let mut bytes = [0; 129];
        let mut reader = fs::File::open(path)?;
        let mut len = 0;
        loop {
            let n = reader.read(&mut bytes[len..])?;
            if n == 0 {
                return self
                    .decode(book, &bytes[..len])
                    .map(Some)
                    .ok_or_else(|| io::ErrorKind::InvalidData.into());
            }
            len += n;
            if len == bytes.len() {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
    }
}

impl Totals {
    /// Include a reader's lifetime counters without assigning calendar dates.
    pub fn include_undated(&mut self, saved: &Self) {
        self.sessions = self.sessions.saturating_add(saved.sessions);
        self.turns = self.turns.saturating_add(saved.turns);
        self.active_ms = self.active_ms.saturating_add(saved.active_ms);
        self.undated_ms = self.undated_ms.saturating_add(saved.active_ms);
    }
}

impl FileStore {
    /// Read one reader's checkpoint separately from the local session history.
    pub fn load_device(&self, book: BookId, device: Device) -> io::Result<Option<Totals>> {
        let dir = self.root.join(book.to_string());
        for path in [&self.root, &dir] {
            match path.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Ok(meta) if meta.is_dir() => {}
                Ok(_) => return Err(io::ErrorKind::NotADirectory.into()),
                Err(e) => return Err(e),
            }
        }
        device.read(&dir.join(device.filename()), book)
    }

    /// Serialize imports for the same device. Repeated and older snapshots
    /// are no-ops. Reject inconsistent data instead of combining two epochs.
    pub fn save_device(&self, book: BookId, device: Device, totals: &Totals) -> io::Result<bool> {
        if totals.sessions == 0
            || totals.today_ms.is_some()
            || totals.active_ms != totals.undated_ms
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        fs::create_dir_all(&self.root)?;
        if !self.root.symlink_metadata()?.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        let dir = self.root.join(book.to_string());
        fs::create_dir_all(&dir)?;
        if !dir.symlink_metadata()?.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        let path = dir.join(device.filename());
        let Totals {
            sessions,
            turns,
            active_ms,
            ..
        } = *totals;
        if let Some(old) = device.read(&path, book)? {
            if sessions <= old.sessions && turns <= old.turns && active_ms <= old.active_ms {
                return Ok(false);
            }
            if sessions < old.sessions || turns < old.turns || active_ms < old.active_ms {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "inconsistent reader counters",
                ));
            }
        }
        let slot = device.filename();
        let data = format!("1 {book} {slot} {sessions} {turns} {active_ms}");
        let crc = crc32fast::hash(data.as_bytes());
        publish(&path, &format!("{data} {crc:08x}\n"))?;
        Ok(true)
    }
}
