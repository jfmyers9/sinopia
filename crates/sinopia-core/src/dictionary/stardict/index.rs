//! The primary and synonym indexes use the same ordering and sparse search.
//! Synonym payloads are zero-based record numbers in the primary index.
use super::*;

pub(super) struct Index<I> {
    pub(super) source: I,
    pub(super) words: usize,
    pub(super) len: u32,
    pub(super) offsets: Vec<u32>,
    pub(super) keys: Vec<[u8; 4]>,
}

fn prefix(key: &[u8]) -> [u8; 4] {
    let mut out = [0; 4];
    for (dest, byte) in out.iter_mut().zip(key) {
        *dest = byte.to_ascii_lowercase();
    }
    out
}

impl<I: ReadAt> Index<I> {
    pub(super) fn find_entry(
        &self,
        word: &str,
        alias: bool,
    ) -> Result<Option<(u32, u32)>, LookupError> {
        if let Some(entry) = self.find(word.as_bytes(), alias)? {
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
                if straighten && let Some(entry) = self.find(key, alias)? {
                    return Ok(Some(entry));
                }
                if ascii {
                    key.make_ascii_lowercase();
                    if let Some(entry) = self.find(key, alias)? {
                        return Ok(Some(entry));
                    }
                }
            }
            if unicode
                && let Some(key) = encode(spelling.flat_map(char::to_lowercase), &mut scratch)
                && let Some(entry) = self.find(key, alias)?
            {
                return Ok(Some(entry));
            }
        }
        Ok(None)
    }

    pub(super) fn new(
        source: I,
        len: u32,
        words: usize,
        budget: usize,
    ) -> Result<Self, LookupError> {
        let n = words.div_ceil(STRIDE);
        if n > budget / 4 {
            return Err(LookupError::Limit);
        }
        let mut offsets = Vec::new();
        offsets
            .try_reserve_exact(n)
            .map_err(|_| LookupError::Limit)?;
        Ok(Self {
            source,
            words,
            len,
            offsets,
            keys: Vec::new(),
        })
    }

    pub(super) fn bytes(&self) -> usize {
        self.words.div_ceil(STRIDE) * 4
    }

    // Four folded bytes per block avoid most small random SD reads.
    // When this optional allocation does not fit, compare on disk.
    pub(super) fn accelerate(&mut self, remaining: &mut usize) {
        if *remaining >= self.bytes()
            && self
                .keys
                .try_reserve_exact(self.words.div_ceil(STRIDE))
                .is_ok()
        {
            *remaining -= self.bytes();
        }
    }

    pub(super) fn push(&mut self, offset: u32, word: &[u8]) {
        self.offsets.push(offset);
        if self.keys.capacity() != 0 {
            self.keys.push(prefix(word));
        }
    }

    pub(super) fn entry(&self, ordinal: usize) -> Result<(u32, u32), LookupError> {
        if ordinal >= self.words {
            return Err(LookupError::Index);
        }
        let mut cursor = IndexCursor::new(self.len);
        cursor.at = self.offsets[ordinal / STRIDE];
        for _ in 0..ordinal % STRIDE {
            cursor
                .next(&self.source, false)?
                .ok_or(LookupError::Index)?;
        }
        let entry = cursor
            .next(&self.source, false)?
            .ok_or(LookupError::Index)?;
        Ok((entry.offset, entry.size))
    }

    fn find(&self, word: &[u8], alias: bool) -> Result<Option<(u32, u32)>, LookupError> {
        if self.offsets.is_empty() {
            return Ok(None);
        }
        let mut cursor = IndexCursor::new(self.len);
        let key = prefix(word);
        let (mut lo, mut hi) = (0, self.offsets.len());
        // Start one block before the first checkpoint >= word to include
        // duplicate headwords straddling a checkpoint.
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let order = match self.keys.get(mid).map(|v| v.cmp(&key)) {
                Some(Ordering::Less) => Ordering::Less,
                Some(Ordering::Greater) => Ordering::Greater,
                _ => {
                    cursor.at = self.offsets[mid];
                    let record = cursor
                        .next(&self.source, alias)?
                        .ok_or(LookupError::Index)?;
                    compare(record.word.as_bytes(), word)
                }
            };
            if order == Ordering::Less {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        cursor.at = self.offsets[lo.saturating_sub(1)];
        for _ in 0..=STRIDE {
            let Some(record) = cursor.next(&self.source, alias)? else {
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
