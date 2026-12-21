//! Bounded random-access reader for uncompressed StarDict plain-text data.
use crate::ReadAt;
use alloc::{string::String, vec::Vec};
use core::{cmp::Ordering, fmt, str};

const MAX_IFO_BYTES: usize = 8 * 1024;
const MAX_INDEX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_WORDS: usize = 250_000;
const MAX_WORD_BYTES: usize = 255;
const MAX_RECORD_BYTES: usize = MAX_WORD_BYTES + 1 + 8;
const MAX_DEFINITION_BYTES: usize = 8 * 1024;
const STRIDE: usize = 64;
const READ_BUFFER: usize = 2048;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LookupError {
    Io,
    Metadata,
    Unsupported,
    Index,
    Definition,
    Limit,
}

impl fmt::Display for LookupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Io => "Could not read dictionary files.",
            Self::Metadata => "Invalid dictionary metadata.",
            Self::Unsupported => "Unsupported StarDict format.",
            Self::Index => "Invalid dictionary index.",
            Self::Definition => "Damaged dictionary entry.",
            Self::Limit => "Dictionary size limit exceeded.",
        })
    }
}

impl core::error::Error for LookupError {}

/// One StarDict 2.4.2 or 3.0.0 dictionary with 32-bit offsets and
/// `sametypesequence=m`. Supply stable uncompressed .ifo, .idx and .dict
/// sources. Only one offset per 64 index entries is retained in memory.
pub struct StarDict<I, D> {
    index: I,
    data: D,
    index_len: u32,
    data_len: u64,
    checkpoints: Vec<u32>,
}

impl<I: ReadAt, D: ReadAt> StarDict<I, D> {
    pub fn open(ifo: impl ReadAt, index: I, data: D) -> Result<Self, LookupError> {
        let ifo_len = ifo.size().map_err(|_| LookupError::Io)?;
        let index_len = index.size().map_err(|_| LookupError::Io)?;
        if ifo_len > MAX_IFO_BYTES as u64 || index_len > MAX_INDEX_BYTES {
            return Err(LookupError::Limit);
        }
        let mut bytes = buffer(ifo_len as usize)?;
        ifo.read_exact_at(0, &mut bytes)
            .map_err(|_| LookupError::Io)?;
        let words = parse_ifo(&bytes, index_len)?;
        drop(bytes);

        let index_len = index_len as u32;
        let mut checkpoints = Vec::new();
        checkpoints
            .try_reserve_exact(words.div_ceil(STRIDE))
            .map_err(|_| LookupError::Limit)?;
        let mut cursor = IndexCursor::new(&index, index_len, 0);
        let mut previous = [0; MAX_WORD_BYTES];
        let mut previous_len = 0;
        for number in 0..words {
            let at = cursor.at;
            let record = cursor.next()?.ok_or(LookupError::Index)?;
            let word = record.word.as_bytes();
            if compare(&previous[..previous_len], word) == Ordering::Greater {
                return Err(LookupError::Index);
            }
            if number % STRIDE == 0 {
                checkpoints.push(at);
            }
            previous[..word.len()].copy_from_slice(word);
            previous_len = word.len();
        }
        if cursor.at != index_len {
            return Err(LookupError::Index);
        }
        let data_len = data.size().map_err(|_| LookupError::Io)?;
        Ok(Self {
            index,
            data,
            index_len,
            data_len,
            checkpoints,
        })
    }

    /// Try the exact spelling first, then ASCII lowercase. The first
    /// duplicate entry wins. Non-ASCII bytes are compared as supplied.
    pub fn lookup(&self, word: &str) -> Result<Option<String>, LookupError> {
        if word.is_empty() || word.len() > MAX_WORD_BYTES {
            return Ok(None);
        }
        let exact = self.find(word.as_bytes())?;
        let entry = if exact.is_none() && word.bytes().any(|b| b.is_ascii_uppercase()) {
            let mut lower = [0; MAX_WORD_BYTES];
            lower[..word.len()].copy_from_slice(word.as_bytes());
            lower[..word.len()].make_ascii_lowercase();
            self.find(&lower[..word.len()])?
        } else {
            exact
        };
        let Some((offset, size)) = entry else {
            return Ok(None);
        };
        if size == 0 || u64::from(offset) + u64::from(size) > self.data_len {
            return Err(LookupError::Definition);
        }
        if size > MAX_DEFINITION_BYTES as u32 {
            return Err(LookupError::Limit);
        }
        let mut bytes = buffer(size as usize)?;
        self.data
            .read_exact_at(u64::from(offset), &mut bytes)
            .map_err(|_| LookupError::Io)?;
        let definition = String::from_utf8(bytes).map_err(|_| LookupError::Definition)?;
        if definition.contains('\0') || definition.trim().is_empty() {
            return Err(LookupError::Definition);
        }
        Ok(Some(definition))
    }

    fn find(&self, word: &[u8]) -> Result<Option<(u32, u32)>, LookupError> {
        if self.checkpoints.is_empty() {
            return Ok(None);
        }
        let mut cursor = IndexCursor::new(&self.index, self.index_len, 0);
        let (mut lo, mut hi) = (0, self.checkpoints.len());
        // Use the block before the first checkpoint >= word to find the
        // first exact match even when duplicates straddle a block boundary.
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            cursor.at = self.checkpoints[mid];
            let record = cursor.next()?.ok_or(LookupError::Index)?;
            if compare(record.word.as_bytes(), word) == Ordering::Less {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        cursor.at = self.checkpoints[lo.saturating_sub(1)];
        for _ in 0..=STRIDE {
            let Some(record) = cursor.next()? else { break };
            match compare(record.word.as_bytes(), word) {
                Ordering::Equal => return Ok(Some((record.offset, record.size))),
                Ordering::Greater => break,
                Ordering::Less => {}
            }
        }
        Ok(None)
    }
}

fn buffer(len: usize) -> Result<Vec<u8>, LookupError> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| LookupError::Limit)?;
    bytes.resize(len, 0);
    Ok(bytes)
}

fn parse_ifo(bytes: &[u8], index_len: u64) -> Result<usize, LookupError> {
    let mut lines = str::from_utf8(bytes)
        .map_err(|_| LookupError::Metadata)?
        .lines();
    if lines.next() != Some("StarDict's dict ifo file") {
        return Err(LookupError::Metadata);
    }
    let (mut version, mut words, mut size, mut sequence, mut bits, mut name) =
        (None, None, None, None, None, None);
    for line in lines.filter(|line| !line.is_empty()) {
        let (key, value) = line.split_once('=').ok_or(LookupError::Metadata)?;
        let field = match key {
            "version" => &mut version,
            "wordcount" => &mut words,
            "idxfilesize" => &mut size,
            "sametypesequence" => &mut sequence,
            "idxoffsetbits" => &mut bits,
            "bookname" => &mut name,
            _ => continue,
        };
        if field.replace(value).is_some() {
            return Err(LookupError::Metadata);
        }
    }
    if !matches!(version, Some("2.4.2" | "3.0.0"))
        || sequence != Some("m")
        || bits.is_some_and(|bits| bits != "32")
    {
        return Err(LookupError::Unsupported);
    }
    if name.is_none_or(str::is_empty) {
        return Err(LookupError::Metadata);
    }
    let words: u64 = words
        .and_then(|n| n.parse().ok())
        .ok_or(LookupError::Metadata)?;
    let size: u64 = size
        .and_then(|n| n.parse().ok())
        .ok_or(LookupError::Metadata)?;
    if words > MAX_WORDS as u64 || size > MAX_INDEX_BYTES {
        return Err(LookupError::Limit);
    }
    if size != index_len || words * 10 > size {
        return Err(LookupError::Index);
    }
    Ok(words as usize)
}

fn compare(a: &[u8], b: &[u8]) -> Ordering {
    a.iter()
        .map(u8::to_ascii_lowercase)
        .cmp(b.iter().map(u8::to_ascii_lowercase))
        .then_with(|| a.cmp(b))
}

struct Record<'a> {
    word: &'a str,
    offset: u32,
    size: u32,
}

struct IndexCursor<'a, R> {
    source: &'a R,
    length: u32,
    at: u32,
    start: u32,
    end: u32,
    bytes: [u8; READ_BUFFER],
}

impl<'a, R: ReadAt> IndexCursor<'a, R> {
    fn new(source: &'a R, length: u32, at: u32) -> Self {
        Self {
            source,
            length,
            at,
            start: 0,
            end: 0,
            bytes: [0; READ_BUFFER],
        }
    }

    fn next(&mut self) -> Result<Option<Record<'_>>, LookupError> {
        if self.at == self.length {
            return Ok(None);
        }
        let needed = (self.length - self.at).min(MAX_RECORD_BYTES as u32);
        if self.at < self.start || self.at + needed > self.end {
            let len = (self.length - self.at).min(READ_BUFFER as u32);
            self.source
                .read_exact_at(u64::from(self.at), &mut self.bytes[..len as usize])
                .map_err(|_| LookupError::Io)?;
            self.start = self.at;
            self.end = self.at + len;
        }
        let begin = (self.at - self.start) as usize;
        let bytes = &self.bytes[begin..begin + needed as usize];
        let nul = bytes
            .iter()
            .take(MAX_WORD_BYTES + 1)
            .position(|&b| b == 0)
            .ok_or(LookupError::Index)?;
        if nul == 0 {
            return Err(LookupError::Index);
        }
        let word = str::from_utf8(&bytes[..nul]).map_err(|_| LookupError::Index)?;
        let &numbers = bytes[nul + 1..]
            .first_chunk::<8>()
            .ok_or(LookupError::Index)?;
        let [a, b, c, d, e, f, g, h] = numbers;
        self.at += (nul + 9) as u32;
        Ok(Some(Record {
            word,
            offset: u32::from_be_bytes([a, b, c, d]),
            size: u32::from_be_bytes([e, f, g, h]),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{format, vec};
    use core::cell::Cell;

    fn ifo(words: usize, bytes: usize) -> String {
        format!(
            "StarDict's dict ifo file\nversion=2.4.2\nbookname=Test\nwordcount={words}\nidxfilesize={bytes}\nsametypesequence=m\n"
        )
    }

    fn record(index: &mut Vec<u8>, word: &[u8], offset: u32, size: u32) {
        index.extend_from_slice(word);
        index.push(0);
        index.extend_from_slice(&offset.to_be_bytes());
        index.extend_from_slice(&size.to_be_bytes());
    }

    struct Counted<'a> {
        bytes: &'a [u8],
        reads: Cell<usize>,
    }

    impl ReadAt for Counted<'_> {
        type Error = crate::dictionary::LookupError;

        fn size(&self) -> Result<u64, Self::Error> {
            Ok(self.bytes.len() as u64)
        }

        fn read_exact_at(&self, pos: u64, buf: &mut [u8]) -> Result<(), Self::Error> {
            self.reads.set(self.reads.get() + 1);
            assert!(buf.len() <= READ_BUFFER);
            self.bytes
                .read_exact_at(pos, buf)
                .map_err(|_| LookupError::Io)
        }
    }

    #[test]
    fn sparse_search_covers_block_edges_duplicates_and_end_of_index() {
        let mut index = Vec::new();
        let max_word = "z".repeat(MAX_WORD_BYTES);
        for i in 0..192 {
            // The duplicate starts just before a checkpoint and straddles it.
            let word = format!("word{:03}", if i == 64 { 63 } else { i });
            record(&mut index, word.as_bytes(), u32::from(i == 64), 1);
        }
        record(&mut index, max_word.as_bytes(), 0, 1);
        let meta = ifo(193, index.len());
        let source = Counted {
            bytes: &index,
            reads: Cell::new(0),
        };
        let dict = StarDict::open(meta.as_bytes(), source, &b"AB"[..]).unwrap();
        for i in 0..192 {
            let word = format!("word{i:03}");
            let expected = (i != 64).then(|| String::from("A"));
            dict.index.reads.set(0);
            assert_eq!(dict.lookup(&word), Ok(expected), "{word}");
            assert!(dict.index.reads.get() <= 6);
        }
        assert_eq!(dict.lookup(&max_word).unwrap().as_deref(), Some("A"));
        assert_eq!(dict.lookup(&format!("{max_word}z")), Ok(None));
        assert_eq!(dict.lookup("a"), Ok(None));
        assert_eq!(dict.lookup("zzzz~"), Ok(None));
    }

    #[test]
    fn rejects_bad_metadata_and_index_structure() {
        let mut index = Vec::new();
        record(&mut index, b"word", 0, 1);
        let meta = ifo(1, index.len());
        for (meta, actual, error) in [
            (
                meta.replace("=m", "=h"),
                index.as_slice(),
                LookupError::Unsupported,
            ),
            (
                format!("{meta}idxoffsetbits=64\n"),
                &index,
                LookupError::Unsupported,
            ),
            (
                format!("{meta}wordcount=1\n"),
                &index,
                LookupError::Metadata,
            ),
            (
                ifo(1, MAX_INDEX_BYTES as usize + 1),
                &index,
                LookupError::Limit,
            ),
            (ifo(MAX_WORDS + 1, index.len()), &index, LookupError::Limit),
            (ifo(1, index.len() + 1), &index, LookupError::Index),
            (
                ifo(1, index.len() - 1),
                &index[..index.len() - 1],
                LookupError::Index,
            ),
            (ifo(0, index.len()), &index, LookupError::Index),
        ] {
            assert_eq!(
                StarDict::open(meta.as_bytes(), actual, &b"x"[..]).err(),
                Some(error)
            );
        }
        for (first, second) in [
            (&[0xff][..], &b"word"[..]),
            (b"z", b"A"),
            (b"a", b"A"),
            (b"", b"A"),
            (&[b'x'; MAX_WORD_BYTES + 1], b"z"),
        ] {
            let mut bad = Vec::new();
            record(&mut bad, first, 0, 1);
            record(&mut bad, second, 0, 1);
            assert_eq!(
                StarDict::open(ifo(2, bad.len()).as_bytes(), bad.as_slice(), &b"x"[..]).err(),
                Some(LookupError::Index),
            );
        }
    }

    #[test]
    fn bad_payloads_are_isolated_and_checked_before_reading() {
        let mut data = vec![b'x'; MAX_DEFINITION_BYTES + 6];
        data[..5].copy_from_slice(b"AB\xff\0 ");
        let mut index = Vec::new();
        for (word, offset, size) in [
            (&b"Apple"[..], 0, 1),
            (b"apple", 1, 1),
            (b"bad", 2, 1),
            (b"blank", 4, 1),
            (b"empty", 0, 0),
            (b"limit", 5, MAX_DEFINITION_BYTES as u32 + 1),
            (b"nul", 3, 1),
            (b"overflow", u32::MAX, 2),
        ] {
            record(&mut index, word, offset, size);
        }
        let data = Counted {
            bytes: &data,
            reads: Cell::new(0),
        };
        let dict = StarDict::open(ifo(8, index.len()).as_bytes(), index.as_slice(), data).unwrap();
        assert_eq!(dict.lookup("Apple").unwrap().as_deref(), Some("A"));
        assert_eq!(dict.lookup("APPLE").unwrap().as_deref(), Some("B"));
        for word in ["bad", "blank", "empty", "nul", "overflow"] {
            assert_eq!(dict.lookup(word), Err(LookupError::Definition));
        }
        let previous = dict.data.reads.get();
        assert_eq!(dict.lookup("limit"), Err(LookupError::Limit));
        assert_eq!(dict.lookup("unlisted"), Ok(None));
        assert_eq!(dict.data.reads.get(), previous);
        assert_eq!(dict.lookup("apple").unwrap().as_deref(), Some("B"));
    }
}
