use crate::{BookId, ReadingPosition, Record};
use alloc::{
    format,
    string::{String, ToString},
};

impl Record {
    /// Upper bound for a versioned session checkpoint, including day buckets.
    pub const MAX_BYTES: usize = 4096;

    /// Returns None if the session accumulated too many distinct calendar days.
    pub fn encode(&self) -> Option<String> {
        use core::fmt::Write;
        let chapter = self
            .position
            .chapter
            .map_or_else(|| "-".into(), |n| n.to_string());
        let mut data = format!(
            "1 {} {} {} {} {} {} {}",
            self.book,
            self.id,
            self.revision,
            self.closed,
            chapter,
            self.position.byte_offset,
            self.turns
        );
        for (day, ms) in &self.active_ms {
            let day = day.map_or_else(|| "-".into(), |n| n.to_string());
            write!(data, " {day}:{ms}").unwrap();
        }
        let checksum = crc32fast::hash(data.as_bytes());
        writeln!(data, " {checksum:08x}").unwrap();
        (data.len() <= Self::MAX_BYTES).then_some(data)
    }

    /// Verify the key, size, version and checksum before accepting a checkpoint.
    pub fn decode(book: BookId, id: u64, bytes: &[u8]) -> Option<Self> {
        if bytes.len() > Self::MAX_BYTES {
            return None;
        }
        let data = core::str::from_utf8(bytes).ok()?;
        let (data, checksum) = data.strip_suffix('\n')?.rsplit_once(' ')?;
        if crc32fast::hash(data.as_bytes()) != u32::from_str_radix(checksum, 16).ok()? {
            return None;
        }
        let mut fields = data.split(' ');
        if fields.next()? != "1"
            || fields.next()? != book.to_string()
            || fields.next()? != id.to_string()
        {
            return None;
        }
        let revision = fields.next()?.parse().ok()?;
        let closed = fields.next()?.parse().ok()?;
        let chapter = match fields.next()? {
            "-" => None,
            n => Some(n.parse().ok()?),
        };
        let byte_offset = fields.next()?.parse().ok()?;
        let turns = fields.next()?.parse().ok()?;
        if turns >= revision {
            return None;
        }
        let mut record = Record {
            book,
            id,
            revision,
            closed,
            position: ReadingPosition {
                chapter,
                byte_offset,
            },
            turns,
            active_ms: Default::default(),
        };
        let mut total = 0u64;
        for bucket in fields {
            let (day, value) = bucket.split_once(':')?;
            let day = match day {
                "-" => None,
                n => Some(n.parse().ok()?),
            };
            let ms = value.parse().ok()?;
            total = total.checked_add(ms)?;
            if record.active_ms.insert(day, ms).is_some() {
                return None;
            }
        }
        Some(record)
    }
}
