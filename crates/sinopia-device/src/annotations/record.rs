//! Little-endian v1: magic, book key, count, then (chapter, start, end,
//! byte length, UTF-8) entries and a checksum. None uses chapter MAX or end 0.
use super::{BookId, MAX_EXCERPT_BYTES, MAX_MARKS, Mark, ReadingPosition, excerpt};
use std::io::{
    self,
    ErrorKind::{InvalidData, OutOfMemory},
};

const MAGIC: &[u8; 4] = b"SNM1";
pub(super) const MAX_BYTES: usize =
    4 + 16 + 1 + MAX_MARKS * (4 + 8 + 8 + 1 + MAX_EXCERPT_BYTES) + 4;

// Detect accidental damage and torn writes.
fn checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c9dc5, |hash, &b| {
        (hash ^ u32::from(b)).wrapping_mul(0x01000193)
    })
}

pub(super) fn encode<'a>(
    id: BookId,
    entries: impl Iterator<Item = &'a Mark>,
) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    data.try_reserve_exact(MAX_BYTES).map_err(|_| OutOfMemory)?;
    data.extend_from_slice(MAGIC);
    data.extend_from_slice(id.to_string().as_bytes());
    let count = data.len();
    data.push(0);
    for mark in entries {
        data[count] += 1;
        data.extend_from_slice(&mark.start.chapter.unwrap_or(u32::MAX).to_le_bytes());
        data.extend_from_slice(&mark.start.byte_offset.to_le_bytes());
        data.extend_from_slice(&mark.end.unwrap_or(0).to_le_bytes());
        data.push(mark.excerpt.len() as u8);
        data.extend_from_slice(mark.excerpt.as_bytes());
    }
    data.extend_from_slice(&checksum(&data).to_le_bytes());
    Ok(data)
}

fn take<const N: usize>(input: &mut &[u8]) -> io::Result<[u8; N]> {
    let (value, rest) = input.split_first_chunk().ok_or(InvalidData)?;
    *input = rest;
    Ok(*value)
}

pub(super) fn decode(id: BookId, data: &[u8]) -> io::Result<Vec<Mark>> {
    let (mut input, check) = data.split_last_chunk::<4>().ok_or(InvalidData)?;
    if u32::from_le_bytes(*check) != checksum(input)
        || take::<4>(&mut input)? != *MAGIC
        || take::<16>(&mut input)? != id.to_string().as_bytes()
    {
        return Err(InvalidData.into());
    }
    let [count] = take(&mut input)?;
    if usize::from(count) > MAX_MARKS {
        return Err(InvalidData.into());
    }
    let mut entries = Vec::new();
    entries
        .try_reserve_exact(usize::from(count))
        .map_err(|_| OutOfMemory)?;
    for _ in 0..count {
        let chapter = u32::from_le_bytes(take(&mut input)?);
        let byte_offset = u64::from_le_bytes(take(&mut input)?);
        let end = u64::from_le_bytes(take(&mut input)?);
        let [len] = take(&mut input)?;
        if usize::from(len) > MAX_EXCERPT_BYTES {
            return Err(InvalidData.into());
        }
        let (text, rest) = input
            .split_at_checked(usize::from(len))
            .ok_or(InvalidData)?;
        input = rest;
        let mark = Mark {
            start: ReadingPosition {
                chapter: (chapter != u32::MAX).then_some(chapter),
                byte_offset,
            },
            end: (end != 0).then_some(end),
            excerpt: excerpt(std::str::from_utf8(text).map_err(|_| InvalidData)?)?,
        };
        if !mark.valid()
            || entries
                .last()
                .is_some_and(|prev: &Mark| prev.key() >= mark.key())
        {
            return Err(InvalidData.into());
        }
        entries.push(mark);
    }
    if !input.is_empty() {
        return Err(InvalidData.into());
    }
    Ok(entries)
}

#[cfg(test)]
#[test]
fn valid_checksum_cannot_hide_malformed_fields() {
    let id = BookId::from_key("ffff00000000ffff").unwrap();
    let mark = Mark {
        start: ReadingPosition {
            chapter: Some(1),
            byte_offset: 5,
        },
        end: Some(8),
        excerpt: "犬".to_owned(),
    };
    let mut data = encode(id, [&mark].into_iter()).unwrap();
    data.truncate(data.len() - 4);
    let reject = |mut body: Vec<u8>| {
        body.extend_from_slice(&checksum(&body).to_le_bytes());
        assert_eq!(decode(id, &body).unwrap_err().kind(), InvalidData);
    };
    for (offset, byte) in [(0, b'X'), (20, 33), (33, 4), (41, 4), (42, 255)] {
        let mut bad = data.clone();
        bad[offset] = byte;
        reject(bad);
    }
    for start in [4, 5] {
        let mut bad = data.clone();
        bad[20] = 2;
        bad.extend_from_slice(&data[21..]);
        bad[data.len() + 4] = start;
        reject(bad);
    }
    data.push(0);
    reject(data);
}
