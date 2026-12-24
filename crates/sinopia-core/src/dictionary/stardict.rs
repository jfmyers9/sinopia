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

/// Pending index validation. Drop the job between batches to release both
/// sources and the partial index. Only a successful finish exposes a dictionary.
#[must_use = "dropping the job cancels dictionary opening"]
pub struct StarDictOpen<I, D> {
    index: I,
    data: D,
    cursor: IndexCursor,
    checkpoints: Vec<u32>,
    words: usize,
    validated: usize,
    previous: [u8; MAX_WORD_BYTES],
    previous_len: usize,
    error: Option<LookupError>,
}

impl<I: ReadAt, D: ReadAt> StarDict<I, D> {
    /// Validate the entire index synchronously.
    pub fn open(ifo: impl ReadAt, index: I, data: D) -> Result<Self, LookupError> {
        Self::begin_open(ifo, index, data, usize::MAX)?.finish()
    }

    /// Read metadata and reserve the sparse index without reading index records.
    /// `max_heap_bytes` caps each of the two non-overlapping payloads (metadata
    /// and checkpoint offsets). The format limits still apply. Source storage,
    /// allocator overhead and the job's inline buffers are separate.
    pub fn begin_open(
        ifo: impl ReadAt,
        index: I,
        data: D,
        max_heap_bytes: usize,
    ) -> Result<StarDictOpen<I, D>, LookupError> {
        let ifo_len = ifo.size().map_err(|_| LookupError::Io)?;
        Self::prepare(
            ifo_len,
            || {
                let mut bytes = buffer(ifo_len as usize)?;
                ifo.read_exact_at(0, &mut bytes)
                    .map_err(|_| LookupError::Io)?;
                Ok(bytes)
            },
            index,
            data,
            max_heap_bytes,
        )
    }

    /// Start validation with an already loaded .ifo. A host with a small
    /// descriptor budget can close the metadata file before opening the
    /// index and definitions. Consume its buffer without copying it, and
    /// release it before reserving checkpoints. The same input limits apply.
    pub fn begin_open_with_metadata(
        ifo: Vec<u8>,
        index: I,
        data: D,
        max_heap_bytes: usize,
    ) -> Result<StarDictOpen<I, D>, LookupError> {
        Self::prepare(ifo.len() as u64, || Ok(ifo), index, data, max_heap_bytes)
    }

    fn prepare(
        ifo_len: u64,
        read: impl FnOnce() -> Result<Vec<u8>, LookupError>,
        index: I,
        data: D,
        max_heap_bytes: usize,
    ) -> Result<StarDictOpen<I, D>, LookupError> {
        let index_len = index.size().map_err(|_| LookupError::Io)?;
        if ifo_len > MAX_IFO_BYTES.min(max_heap_bytes) as u64 || index_len > MAX_INDEX_BYTES {
            return Err(LookupError::Limit);
        }
        let bytes = read()?;
        let words = parse_ifo(&bytes, index_len)?;
        drop(bytes);

        let count = words.div_ceil(STRIDE);
        if count > max_heap_bytes / size_of::<u32>() {
            return Err(LookupError::Limit);
        }
        let mut checkpoints = Vec::new();
        checkpoints
            .try_reserve_exact(count)
            .map_err(|_| LookupError::Limit)?;
        Ok(StarDictOpen {
            index,
            data,
            cursor: IndexCursor::new(index_len as u32),
            checkpoints,
            words,
            validated: 0,
            previous: [0; MAX_WORD_BYTES],
            previous_len: 0,
            error: None,
        })
    }

    /// Try the exact spelling, ASCII lowercase, then per-character Unicode
    /// lowercase. Repeat in that order with all U+2019 replaced by ASCII
    /// apostrophes. No other normalization or case folding is performed.
    ///
    /// At most six distinct sparse searches (up to 65 sequential records
    /// each) share one 255-byte scratch buffer for variants. Empty queries
    /// and queries over 255 UTF-8 bytes miss. Skip oversized expansions
    /// without truncating. The first duplicate wins and errors stop lookup.
    pub fn lookup(&self, word: &str) -> Result<Option<String>, LookupError> {
        if word.is_empty() || word.len() > MAX_WORD_BYTES {
            return Ok(None);
        }
        let Some((offset, size)) = self.find_entry(word)? else {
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

    fn find_entry(&self, word: &str) -> Result<Option<(u32, u32)>, LookupError> {
        if let Some(entry) = self.find(word.as_bytes())? {
            return Ok(Some(entry));
        }
        let ascii = word.bytes().any(|b| b.is_ascii_uppercase());
        // Only a changed non-ASCII scalar can distinguish Unicode lowercase
        // from the ASCII probe, even when one scalar expands into several.
        let unicode = word
            .chars()
            .any(|c| !c.is_ascii() && c.to_lowercase().ne(core::iter::once(c)));
        let mut scratch = [0; MAX_WORD_BYTES];
        for straighten in [false, true] {
            if straighten && !word.contains('’') {
                break;
            }
            let spelling = word
                .chars()
                .map(|c| if straighten && c == '’' { '\'' } else { c });
            if (straighten || ascii)
                && let Some(key) = encode(spelling.clone(), &mut scratch)
            {
                if straighten && let Some(entry) = self.find(key)? {
                    return Ok(Some(entry));
                }
                if ascii {
                    key.make_ascii_lowercase();
                    if let Some(entry) = self.find(key)? {
                        return Ok(Some(entry));
                    }
                }
            }
            if unicode
                && let Some(key) = encode(spelling.flat_map(char::to_lowercase), &mut scratch)
                && let Some(entry) = self.find(key)?
            {
                return Ok(Some(entry));
            }
        }
        Ok(None)
    }

    fn find(&self, word: &[u8]) -> Result<Option<(u32, u32)>, LookupError> {
        if self.checkpoints.is_empty() {
            return Ok(None);
        }
        let mut cursor = IndexCursor::new(self.index_len);
        let (mut lo, mut hi) = (0, self.checkpoints.len());
        // Use the block before the first checkpoint >= word to find the
        // first exact match even when duplicates straddle a block boundary.
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            cursor.at = self.checkpoints[mid];
            let record = cursor.next(&self.index)?.ok_or(LookupError::Index)?;
            if compare(record.word.as_bytes(), word) == Ordering::Less {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        cursor.at = self.checkpoints[lo.saturating_sub(1)];
        for _ in 0..=STRIDE {
            let Some(record) = cursor.next(&self.index)? else {
                break;
            };
            match compare(record.word.as_bytes(), word) {
                Ordering::Equal => return Ok(Some((record.offset, record.size))),
                Ordering::Greater => break,
                Ordering::Less => {}
            }
        }
        Ok(None)
    }
}

impl<I: ReadAt, D: ReadAt> StarDictOpen<I, D> {
    /// Number of declared records still to validate.
    pub fn remaining(&self) -> usize {
        self.words - self.validated
    }

    /// Validate at most `max_records` entries. A zero budget polls without I/O.
    /// Returns true once the index ends exactly at the declared count. Errors
    /// are terminal, including when a read has partially filled the buffer.
    pub fn step(&mut self, max_records: usize) -> Result<bool, LookupError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        for _ in 0..max_records.min(self.remaining()) {
            if let Err(error) = self.validate_next() {
                self.error = Some(error);
                return Err(error);
            }
        }
        if self.remaining() != 0 {
            return Ok(false);
        }
        if self.cursor.at != self.cursor.length {
            return Err(LookupError::Index);
        }
        Ok(true)
    }

    fn validate_next(&mut self) -> Result<(), LookupError> {
        let at = self.cursor.at;
        let record = self.cursor.next(&self.index)?.ok_or(LookupError::Index)?;
        let word = record.word.as_bytes();
        if compare(&self.previous[..self.previous_len], word) == Ordering::Greater {
            return Err(LookupError::Index);
        }
        if self.validated.is_multiple_of(STRIDE) {
            self.checkpoints.push(at);
        }
        self.previous[..word.len()].copy_from_slice(word);
        self.previous_len = word.len();
        self.validated += 1;
        Ok(())
    }

    /// Complete any remaining validation synchronously and query the data size.
    /// Call after `step` returns true to avoid further index work.
    pub fn finish(mut self) -> Result<StarDict<I, D>, LookupError> {
        self.step(usize::MAX)?;
        let data_len = self.data.size().map_err(|_| LookupError::Io)?;
        Ok(StarDict {
            index: self.index,
            data: self.data,
            index_len: self.cursor.length,
            data_len,
            checkpoints: self.checkpoints,
        })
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

fn encode(chars: impl Iterator<Item = char>, buf: &mut [u8]) -> Option<&mut [u8]> {
    let mut len = 0;
    for c in chars {
        let end = len + c.len_utf8();
        c.encode_utf8(buf.get_mut(len..end)?);
        len = end;
    }
    Some(&mut buf[..len])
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

struct IndexCursor {
    length: u32,
    at: u32,
    start: u32,
    end: u32,
    bytes: [u8; READ_BUFFER],
}

impl IndexCursor {
    fn new(length: u32) -> Self {
        Self {
            length,
            at: 0,
            start: 0,
            end: 0,
            bytes: [0; READ_BUFFER],
        }
    }

    fn next(&mut self, source: &impl ReadAt) -> Result<Option<Record<'_>>, LookupError> {
        if self.at == self.length {
            return Ok(None);
        }
        let needed = (self.length - self.at).min(MAX_RECORD_BYTES as u32);
        if self.at < self.start || self.at + needed > self.end {
            let len = (self.length - self.at).min(READ_BUFFER as u32);
            // Keep a partial record in the existing buffer. During validation
            // this avoids seeking backwards on FAT at every refill. A sparse
            // lookup can jump outside the window and must then start fresh.
            let retained = if (self.start..self.end).contains(&self.at) {
                let begin = (self.at - self.start) as usize;
                let end = (self.end - self.start) as usize;
                self.bytes.copy_within(begin..end, 0);
                self.end - self.at
            } else {
                0
            };
            source
                .read_exact_at(
                    u64::from(self.at + retained),
                    &mut self.bytes[retained as usize..len as usize],
                )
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
        requested: Cell<usize>,
        nonsequential: Cell<bool>,
        fail_on: Option<usize>,
    }

    impl<'a> Counted<'a> {
        fn new(bytes: &'a [u8]) -> Self {
            Self {
                bytes,
                reads: Cell::new(0),
                requested: Cell::new(0),
                nonsequential: Cell::new(false),
                fail_on: None,
            }
        }
    }

    impl ReadAt for Counted<'_> {
        type Error = crate::dictionary::LookupError;

        fn size(&self) -> Result<u64, Self::Error> {
            Ok(self.bytes.len() as u64)
        }

        fn read_exact_at(&self, pos: u64, buf: &mut [u8]) -> Result<(), Self::Error> {
            self.reads.set(self.reads.get() + 1);
            if pos != self.requested.get() as u64 {
                self.nonsequential.set(true);
            }
            self.requested.set(self.requested.get() + buf.len());
            assert!(buf.len() <= READ_BUFFER);
            if self.fail_on == Some(self.reads.get()) {
                return Err(LookupError::Io);
            }
            self.bytes
                .read_exact_at(pos, buf)
                .map_err(|_| LookupError::Io)
        }
    }

    #[test]
    fn exact_then_ascii_then_unicode_before_straightening_apostrophes() {
        let variants = [
            "ÉCOLE’S",
            "École’s",
            "école’s",
            "ÉCOLE'S",
            "École's",
            "école's",
        ];
        // Remove each winning spelling in turn, retaining all lower priorities.
        for first in 0..variants.len() {
            let mut entries: Vec<_> = variants.iter().enumerate().skip(first).collect();
            entries.sort_by(|a, b| compare(a.1.as_bytes(), b.1.as_bytes()));
            let mut index = Vec::new();
            for (i, word) in entries {
                record(&mut index, word.as_bytes(), i as u32, 1);
            }
            let meta = ifo(variants.len() - first, index.len());
            let dict = StarDict::open(
                meta.as_bytes(),
                Counted::new(&index),
                Counted::new(b"ABCDEF"),
            )
            .unwrap();
            dict.index.reads.set(0);
            let result = dict.lookup(variants[0]).unwrap().unwrap();
            assert_eq!(result.as_bytes(), &[b'A' + first as u8]);
            // This whole index fits in one read per sparse search.
            assert_eq!(dict.index.reads.get(), first + 1);
            assert_eq!(dict.data.reads.get(), 1);
        }
    }

    #[test]
    fn probes_only_distinct_spellings_and_keeps_index_byte_order() {
        let mut index = Vec::new();
        let words = ["d'art'agnan", "reader's", "école", "ǆ", "κόσμος", "界’s"];
        for word in words {
            record(&mut index, word.as_bytes(), 0, 1);
        }
        let meta = ifo(words.len(), index.len());
        let dict =
            StarDict::open(meta.as_bytes(), Counted::new(&index), Counted::new(b"A")).unwrap();
        for (query, probes, found) in [
            ("", 0, false),
            ("Reader’s", 4, true),
            ("d’art’agnan", 2, true),
            ("ÉCOLE", 3, true),
            ("ǅ", 2, true),
            ("ΚΌΣΜΟς", 2, true),
            ("界’s", 1, true),
            ("界's", 1, false),
            ("e\u{301}cole", 1, false),
            ("ÉCOLE’S", 6, false),
            ("missing", 1, false),
        ] {
            dict.index.reads.set(0);
            dict.data.reads.set(0);
            let result = dict.lookup(query).unwrap();
            assert_eq!(result.as_deref(), found.then_some("A"), "{query}");
            assert_eq!(dict.index.reads.get(), probes, "{query}");
            assert_eq!(dict.data.reads.get(), usize::from(found), "{query}");
        }
    }

    #[test]
    fn expanding_lowercase_never_matches_a_truncated_prefix() {
        // U+0130 becomes i plus U+0307, growing by one UTF-8 byte.
        let prefix = "a".repeat(MAX_WORD_BYTES - 3);
        let shorter = "a".repeat(MAX_WORD_BYTES - 6);
        let mut index = Vec::new();
        record(&mut index, format!("{prefix}ai").as_bytes(), 0, 1);
        record(&mut index, format!("{prefix}i\u{307}").as_bytes(), 1, 1);
        record(&mut index, format!("{shorter}i\u{307}'s").as_bytes(), 2, 1);
        let meta = ifo(3, index.len());
        let dict = StarDict::open(meta.as_bytes(), Counted::new(&index), &b"ABC"[..]).unwrap();
        assert_eq!(
            dict.lookup(&format!("{prefix}İ")).unwrap().as_deref(),
            Some("B")
        );
        for suffix in ["aİ", "İa"] {
            dict.index.reads.set(0);
            assert_eq!(dict.lookup(&format!("{prefix}{suffix}")), Ok(None));
            assert_eq!(dict.index.reads.get(), 1);
        }
        // The curly lowercase probe overflows, but the straight one fits.
        assert_eq!(
            dict.lookup(&format!("{shorter}İ’s")).unwrap().as_deref(),
            Some("C")
        );
        dict.index.reads.set(0);
        assert_eq!(dict.lookup(&format!("{shorter}İ’s!")), Ok(None));
        assert_eq!(dict.index.reads.get(), 0);
    }

    #[test]
    fn storage_and_definition_errors_stop_fallback() {
        let mut index = Vec::new();
        record(&mut index, b"reader's", 0, 1);
        record(&mut index, "reader’s".as_bytes(), 1, 1);
        let meta = ifo(2, index.len());
        let mut dict = StarDict::open(
            meta.as_bytes(),
            Counted::new(&index),
            Counted::new(b"A\xff"),
        )
        .unwrap();
        dict.index.reads.set(0);
        dict.index.fail_on = Some(2);
        assert_eq!(dict.lookup("Reader’s"), Err(LookupError::Io));
        assert_eq!(dict.index.reads.get(), 2);
        assert_eq!(dict.data.reads.get(), 0);
        dict.data.fail_on = Some(1);
        assert_eq!(dict.lookup("Reader’s"), Err(LookupError::Io));
        assert_eq!(dict.lookup("Reader’s"), Err(LookupError::Definition));
        assert_eq!(dict.lookup("reader’s"), Err(LookupError::Definition));
        assert_eq!(dict.lookup("Reader's").unwrap().as_deref(), Some("A"));
    }

    #[test]
    fn device_batches_validate_in_one_forward_pass() {
        // Match the mounted X4 fixture's key width, then force maximum
        // length records across the buffer and checkpoint boundaries.
        for (width, count) in [(10, 65_537), (MAX_WORD_BYTES, 8193)] {
            let word = "w".repeat(width);
            let mut entry = Vec::new();
            record(&mut entry, word.as_bytes(), 0, 1);
            let index = entry.repeat(count);
            let meta = ifo(count, index.len());
            let mut job =
                StarDict::begin_open(meta.as_bytes(), Counted::new(&index), &b"A"[..], 16 * 1024)
                    .unwrap();
            let mut peak = 0;
            while job.remaining() > 0 {
                let before = job.index.requested.get();
                let remaining = job.remaining();
                assert_eq!(job.step(64), Ok(remaining <= 64));
                assert_eq!(job.remaining(), remaining.saturating_sub(64));
                peak = peak.max(job.index.requested.get() - before);
            }
            // Each poll can consume at most 64 records plus one read ahead.
            assert!(peak <= 64 * entry.len() + READ_BUFFER);
            assert_eq!(job.index.requested.get(), index.len());
            assert!(!job.index.nonsequential.get());
            let dict = job.finish().unwrap();
            assert_eq!(dict.lookup(&word).unwrap().as_deref(), Some("A"));
        }
    }

    #[test]
    fn record_quotas_preserve_buffered_reads_and_lookup_results() {
        let mut index = Vec::new();
        for i in 0..200 {
            let key = format!("café{:03}", if i == 64 { 63 } else { i });
            record(&mut index, key.as_bytes(), i, 1);
        }
        let data = (0..200).map(|i| b'A' + i % 26).collect::<Vec<_>>();
        let meta = ifo(200, index.len());
        let counted = || Counted::new(&index);
        let direct = StarDict::open(meta.as_bytes(), counted(), data.as_slice()).unwrap();
        let mut job =
            StarDict::begin_open_with_metadata(meta.into_bytes(), counted(), data.as_slice(), 1024)
                .unwrap();
        assert_eq!(job.remaining(), 200);
        assert_eq!(job.step(0), Ok(false));
        assert_eq!(job.index.reads.get(), 0);

        for quota in [1, 63, 0, 1, 5, 93, usize::MAX] {
            let before = job.remaining();
            let reads = job.index.reads.get();
            let expected = before.saturating_sub(quota);
            assert_eq!(job.step(quota), Ok(expected == 0));
            assert_eq!(job.remaining(), expected);
            assert!(job.index.reads.get() - reads <= before - expected);
        }
        assert_eq!(job.step(0), Ok(true));
        assert_eq!(job.step(1), Ok(true));
        let resumed = job.finish().unwrap();
        assert_eq!(direct.index.reads.get(), resumed.index.reads.get());
        assert_eq!(direct.checkpoints, resumed.checkpoints);
        for word in [
            "café000", "Café063", "café064", "café128", "café199", "café200",
        ] {
            assert_eq!(direct.lookup(word), resumed.lookup(word), "{word}");
        }
        assert_eq!(resumed.lookup("Café063").unwrap().as_deref(), Some("L"));
        assert_eq!(resumed.lookup("CAFÉ063").unwrap().as_deref(), Some("L"));
    }

    #[test]
    fn transferred_metadata_respects_both_allocation_limits_before_index_reads() {
        let index = b"w\0\0\0\0\0\0\0\0\x01".repeat(4096);
        let meta = ifo(4096, index.len()).into_bytes();
        let open = |bytes, limit| {
            StarDict::begin_open_with_metadata(bytes, Counted::new(&index), &b"x"[..], limit)
        };
        let offsets = 4096 / STRIDE * size_of::<u32>();
        assert!(meta.len() < offsets);
        assert_eq!(
            open(meta.clone(), offsets - 1).err(),
            Some(LookupError::Limit)
        );
        let mut padded = meta;
        padded.resize(MAX_IFO_BYTES, b'\n');
        assert_eq!(
            open(padded.clone(), MAX_IFO_BYTES - 1).err(),
            Some(LookupError::Limit)
        );
        let job = open(padded.clone(), MAX_IFO_BYTES).unwrap();
        assert_eq!(job.index.reads.get(), 0);
        assert_eq!(job.remaining(), 4096);
        padded.push(b'\n');
        assert_eq!(open(padded, usize::MAX).err(), Some(LookupError::Limit));
    }

    #[test]
    fn errors_at_batch_boundaries_never_expose_a_partial_index() {
        let mut prefix = Vec::new();
        for _ in 0..STRIDE {
            record(&mut prefix, b"middle", 0, 1);
        }
        for bad_word in [&b"earlier"[..], b"\xff", b"", &[b'z'; MAX_WORD_BYTES + 1]] {
            let mut index = prefix.clone();
            record(&mut index, bad_word, 0, 1);
            record(&mut index, b"zulu", 0, 1);
            let meta = ifo(STRIDE + 2, index.len());
            let mut job =
                StarDict::begin_open(meta.as_bytes(), index.as_slice(), &b"A"[..], 512).unwrap();
            assert_eq!(job.step(STRIDE), Ok(false));
            assert_eq!(job.step(0), Ok(false));
            assert_eq!(job.step(1), Err(LookupError::Index));
            assert_eq!(job.remaining(), 2);
            assert_eq!(job.step(2), Err(LookupError::Index));
            assert_eq!(job.finish().err(), Some(LookupError::Index));
            assert_eq!(
                StarDict::open(meta.as_bytes(), index.as_slice(), &b"A"[..]).err(),
                Some(LookupError::Index)
            );
        }

        // Both trailing bytes and a truncated final record must fail on the last step.
        for bytes in [prefix.len() - 1, prefix.len() + 1] {
            let mut index = prefix.clone();
            index.resize(bytes, 0);
            let meta = ifo(STRIDE, bytes);
            let mut job =
                StarDict::begin_open(meta.as_bytes(), index.as_slice(), &b"A"[..], 512).unwrap();
            assert_eq!(job.step(STRIDE - 1), Ok(false));
            assert_eq!(job.step(1), Err(LookupError::Index));
            assert_eq!(job.finish().err(), Some(LookupError::Index));
        }
    }

    #[test]
    fn cancelling_releases_sources_without_reading_the_rest() {
        struct Source<'a> {
            bytes: &'a [u8],
            reads: &'a Cell<usize>,
            dropped: &'a Cell<usize>,
        }

        impl Drop for Source<'_> {
            fn drop(&mut self) {
                self.dropped.set(self.dropped.get() + 1);
            }
        }

        impl ReadAt for Source<'_> {
            type Error = ();

            fn size(&self) -> Result<u64, ()> {
                Ok(self.bytes.len() as u64)
            }

            fn read_exact_at(&self, pos: u64, buf: &mut [u8]) -> Result<(), ()> {
                self.reads.set(self.reads.get() + 1);
                if pos != 0 {
                    buf[0] = 0;
                    return Err(());
                }
                self.bytes.read_exact_at(pos, buf).map_err(|_| ())
            }
        }

        let mut index = Vec::new();
        for _ in 0..20 {
            record(&mut index, &[b'w'; MAX_WORD_BYTES], 0, 1);
        }
        let meta = ifo(20, index.len());
        let reads = Cell::new(0);
        let dropped = Cell::new(0);
        let source = || Source {
            bytes: &index,
            reads: &reads,
            dropped: &dropped,
        };
        let mut job = StarDict::begin_open(meta.as_bytes(), source(), source(), 512).unwrap();
        assert_eq!(job.step(1), Ok(false));
        drop(job);
        assert_eq!(dropped.get(), 2);
        assert_eq!(reads.get(), 1);

        // A fresh job can reach the failed refill. Even a partial overwrite
        // must not allow a retry to reinterpret the previous buffer.
        let mut job = StarDict::begin_open(meta.as_bytes(), source(), source(), 512).unwrap();
        assert_eq!(job.step(READ_BUFFER / MAX_RECORD_BYTES), Ok(false));
        assert_eq!(job.step(1), Err(LookupError::Io));
        assert_eq!(job.step(0), Err(LookupError::Io));
        assert_eq!(job.finish().err(), Some(LookupError::Io));
        assert_eq!(reads.get(), 3);
        assert_eq!(dropped.get(), 4);
    }

    #[test]
    fn empty_index_completes_without_a_record_or_a_checkpoint() {
        let meta = ifo(0, 0);
        let mut job = StarDict::begin_open(meta.as_bytes(), &[][..], &[][..], meta.len()).unwrap();
        assert_eq!(job.step(0), Ok(true));
        assert_eq!(job.checkpoints.capacity(), 0);
        assert_eq!(job.finish().unwrap().lookup("sea"), Ok(None));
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
        let source = Counted::new(&index);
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
        let data = Counted::new(&data);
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
