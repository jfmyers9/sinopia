//! Little-endian SNB1. Header, book key, previous exchange fingerprint,
//! row count, sorted rows, checksum. Checked lengths precede UTF-8 fields.
use super::{BookId, Color, Entry, MAX_ENTRIES, MAX_NOTE_BYTES, MAX_QUOTE_BYTES, Mark, copy, key};
use sinopia_core::ReadingPosition;
use sinopia_device::annotations::{MAX_EXCERPT_BYTES, MAX_MARKS};
use std::io::{self, ErrorKind::*};

pub(super) const MAX_BYTES: usize = 8 << 20;
// Leave room to merge a full device import while the user trims local rows.
const MAX_ROWS: usize = MAX_ENTRIES + MAX_MARKS;
const HEADER: usize = 4 + 16 + 8 + 2;
const FIXED: usize = 4 + 8 + 8 + 1 + 1 + 1 + 4 + 2;
const MAGIC: &[u8; 4] = b"SNB1";
const SEED: u64 = 0xcbf29ce484222325;

fn checksum(bytes: &[u8], start: u64) -> u64 {
    bytes.iter().fold(start, |v, b| {
        (v ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    })
}

pub(super) fn fingerprint(marks: &[Mark]) -> u64 {
    marks.iter().fold(SEED, |mut value, m| {
        value = checksum(&m.start.chapter.unwrap_or(u32::MAX).to_le_bytes(), value);
        value = checksum(&m.start.byte_offset.to_le_bytes(), value);
        value = checksum(&m.end.unwrap_or(0).to_le_bytes(), value);
        value = checksum(&[m.excerpt.len() as u8], value);
        checksum(m.excerpt.as_bytes(), value)
    })
}

fn valid(row: &Entry) -> bool {
    let m = &row.mark;
    m.start.chapter != Some(u32::MAX)
        && m.start.byte_offset != u64::MAX
        && m.end
            .is_none_or(|end| end != u64::MAX && end > m.start.byte_offset)
        && m.excerpt.len() <= MAX_EXCERPT_BYTES
        && !m.excerpt.contains('\0')
        && row.quote.len() <= MAX_QUOTE_BYTES
        && row.note.len() <= MAX_NOTE_BYTES
}

pub(super) fn encode(id: BookId, previous: &[Mark], rows: &[Entry]) -> io::Result<Vec<u8>> {
    if rows.len() > MAX_ROWS {
        return Err(StorageFull.into());
    }
    // Budget an entire extra exchange set and the largest possible
    // caption per private row. A full import or a changed device caption
    // must never leave an existing notebook too large to remove one row.
    let mut len = HEADER + 8;
    let mut budget = len + MAX_MARKS * (FIXED + MAX_EXCERPT_BYTES);
    let mut local = 0;
    for row in rows {
        if !valid(row) {
            return Err(InvalidInput.into());
        }
        len += FIXED + row.mark.excerpt.len() + row.quote.len() + row.note.len();
        if !row.shared || row.has_private_data() {
            local += 1;
            budget += FIXED + MAX_EXCERPT_BYTES + row.quote.len() + row.note.len();
        }
        if local > MAX_ENTRIES || budget > MAX_BYTES || len > MAX_BYTES {
            return Err(StorageFull.into());
        }
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(|_| OutOfMemory)?;
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(id.to_string().as_bytes());
    bytes.extend_from_slice(&fingerprint(previous).to_le_bytes());
    bytes.extend_from_slice(&(rows.len() as u16).to_le_bytes());
    for row in rows {
        let m = &row.mark;
        bytes.extend_from_slice(&m.start.chapter.unwrap_or(u32::MAX).to_le_bytes());
        bytes.extend_from_slice(&m.start.byte_offset.to_le_bytes());
        bytes.extend_from_slice(&m.end.unwrap_or(0).to_le_bytes());
        bytes.push(u8::from(row.shared));
        bytes.push(match row.color {
            Color::Yellow => 0,
            Color::Green => 1,
            Color::Blue => 2,
            Color::Pink => 3,
        });
        bytes.push(m.excerpt.len() as u8);
        bytes.extend_from_slice(&(row.quote.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(row.note.len() as u16).to_le_bytes());
        bytes.extend_from_slice(m.excerpt.as_bytes());
        bytes.extend_from_slice(row.quote.as_bytes());
        bytes.extend_from_slice(row.note.as_bytes());
    }
    bytes.extend_from_slice(&checksum(&bytes, SEED).to_le_bytes());
    debug_assert_eq!(len, bytes.len());
    Ok(bytes)
}

fn take<const N: usize>(input: &mut &[u8]) -> io::Result<[u8; N]> {
    let (head, rest) = input.split_first_chunk().ok_or(InvalidData)?;
    *input = rest;
    Ok(*head)
}

fn text(input: &mut &[u8], len: usize, limit: usize) -> io::Result<String> {
    if len > limit {
        return Err(InvalidData.into());
    }
    let (bytes, rest) = input.split_at_checked(len).ok_or(InvalidData)?;
    *input = rest;
    copy(std::str::from_utf8(bytes).map_err(|_| InvalidData)?)
}

pub(super) fn decode(id: BookId, bytes: &[u8]) -> io::Result<(u64, Vec<Entry>)> {
    let (mut data, tail) = bytes.split_last_chunk().ok_or(InvalidData)?;
    if bytes.len() > MAX_BYTES
        || checksum(data, SEED) != u64::from_le_bytes(*tail)
        || take::<4>(&mut data)? != *MAGIC
        || take::<16>(&mut data)? != id.to_string().as_bytes()
    {
        return Err(InvalidData.into());
    }
    let previous = u64::from_le_bytes(take(&mut data)?);
    let count = usize::from(u16::from_le_bytes(take(&mut data)?));
    if count > MAX_ROWS || count * FIXED > data.len() {
        return Err(InvalidData.into());
    }
    let mut rows: Vec<Entry> = Vec::new();
    rows.try_reserve_exact(count).map_err(|_| OutOfMemory)?;
    let mut shared_count = 0;
    for _ in 0..count {
        let chapter = u32::from_le_bytes(take(&mut data)?);
        let byte_offset = u64::from_le_bytes(take(&mut data)?);
        let end = u64::from_le_bytes(take(&mut data)?);
        let [shared, color, excerpt] = take(&mut data)?;
        let quote = u32::from_le_bytes(take(&mut data)?) as usize;
        let note = usize::from(u16::from_le_bytes(take(&mut data)?));
        let row = Entry {
            mark: Mark {
                start: ReadingPosition {
                    chapter: (chapter != u32::MAX).then_some(chapter),
                    byte_offset,
                },
                end: (end != 0).then_some(end),
                excerpt: text(&mut data, usize::from(excerpt), MAX_EXCERPT_BYTES)?,
            },
            quote: text(&mut data, quote, MAX_QUOTE_BYTES)?,
            note: text(&mut data, note, MAX_NOTE_BYTES)?,
            shared: shared == 1,
            color: match color {
                0 => Color::Yellow,
                1 => Color::Green,
                2 => Color::Blue,
                3 => Color::Pink,
                _ => return Err(InvalidData.into()),
            },
        };
        shared_count += usize::from(shared);
        if shared > 1
            || shared_count > MAX_MARKS
            || !valid(&row)
            || rows
                .last()
                .is_some_and(|prev| key(&prev.mark) >= key(&row.mark))
        {
            return Err(InvalidData.into());
        }
        rows.push(row);
    }
    if !data.is_empty() {
        return Err(InvalidData.into());
    }
    Ok((previous, rows))
}
