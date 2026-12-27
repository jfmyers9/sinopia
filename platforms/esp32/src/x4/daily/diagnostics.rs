//! Opt-in numeric observations. No console capture, user strings or identifiers.
use super::Reader;
use alloc::vec::Vec;
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
    time::Instant,
};

mod store;

const CAPACITY: usize = 256;
const BATCH: usize = 32;
const FLAG: &str = "x4diag.txt";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Boot = 1,
    Battery,
    Turn,
    Touch,
    Memory,
    SaveFailed,
    Cover,
    Recording,
}

impl Kind {
    fn from_code(code: u8) -> Option<Self> {
        use Kind::*;
        [
            Boot, Battery, Turn, Touch, Memory, SaveFailed, Cover, Recording,
        ]
        .into_iter()
        .find(|k| *k as u8 == code)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Record {
    ms: u32,
    kind: Kind,
    values: [u32; 4],
}

pub(super) struct Log {
    start: Instant,
    enabled: bool,
    pending: Vec<Record>,
    failed: bool,
}

impl Log {
    pub(super) fn open(root: &Path) -> Self {
        let mut flag = [0; 4];
        let enabled = crate::x4::preference_path(root, FLAG, false)
            .and_then(fs::File::open)
            .and_then(|mut file| {
                file.read_exact(&mut flag)?;
                file.read(&mut [0])
            })
            .is_ok_and(|n| n == 0 && &flag == b"on1\n");
        Self {
            start: Instant::now(),
            enabled,
            pending: Vec::new(),
            failed: false,
        }
    }

    pub(super) fn set_enabled(&mut self, root: &Path, enabled: bool) -> io::Result<()> {
        let path = crate::x4::preference_path(root, FLAG, true)?;
        if enabled {
            let mut file = fs::File::create(&path)?;
            file.write_all(b"on1\n")?;
            file.sync_all()?;
        } else if path.try_exists()? {
            fs::remove_file(path)?;
        }
        self.enabled = enabled;
        if enabled {
            self.record(root, Kind::Recording, [1, 0, 0, 0]);
        }
        self.flush(root);
        Ok(())
    }

    pub(super) fn clear(&mut self, root: &Path) -> io::Result<()> {
        self.pending.clear();
        store::clear(root)?;
        self.failed = false;
        Ok(())
    }

    fn record(&mut self, root: &Path, kind: Kind, values: [u32; 4]) {
        if !self.enabled {
            return;
        }
        if self
            .pending
            .try_reserve_exact(BATCH - self.pending.len())
            .is_err()
        {
            self.failed = true;
            return;
        }
        self.pending.push(Record {
            ms: self.start.elapsed().as_millis().min(u32::MAX as u128) as u32,
            kind,
            values,
        });
        if self.pending.len() == BATCH {
            self.flush(root);
        }
    }

    fn flush(&mut self, root: &Path) {
        if !self.pending.is_empty() {
            self.failed |= store::append(root, &self.pending).is_err();
            self.pending.clear();
        }
    }

    pub(super) fn export(&self, root: &Path) -> io::Result<Vec<u8>> {
        let saved = store::load(root)?;
        let mut csv = Vec::new();
        csv.try_reserve_exact(32 + CAPACITY * 72)
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        csv.extend_from_slice(b"elapsed_ms,event,a,b,c,d\n");
        let skip = (saved.len() + self.pending.len()).saturating_sub(CAPACITY);
        for r in saved.iter().chain(&self.pending).skip(skip) {
            let [a, b, c, d] = r.values;
            writeln!(csv, "{},{:?},{a},{b},{c},{d}", r.ms, r.kind)?;
        }
        Ok(csv)
    }
}

impl Reader<'_> {
    pub fn diagnostics_enabled(&self) -> bool {
        self.diagnostics.enabled
    }
    pub fn record_diagnostic(&mut self, kind: Kind, values: [u32; 4]) {
        self.diagnostics.record(self.root, kind, values);
    }
    pub fn flush_diagnostics(&mut self) {
        self.diagnostics.flush(self.root);
    }
}
