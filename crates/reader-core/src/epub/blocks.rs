//! Normalized byte blocks, independent of the font and page geometry.
//! Round each boundary up to a UTF-8 character boundary. A bit per byte
//! preserves heading style even when a heading crosses several blocks.
use super::{Publication, Section, xhtml::Output};
use crate::CacheKey;
use alloc::{rc::Rc, vec::Vec};

const BLOCK: usize = 4096;
const MASK: usize = (BLOCK + 3).div_ceil(8);
const HEADER: usize = 4 + MASK;

pub(super) struct Block {
    pub base: usize,
    pub section: Section,
    pub last: bool,
}

impl Block {
    pub fn load(book: &Publication<'_>, index: usize, at: usize) -> Option<Self> {
        let n = at / BLOCK;
        let bytes = CacheKey::text(book.book_id(), index, n).read(book.cache.as_deref()?)?;
        let header = bytes.get(..HEADER)?;
        let delta = header[0] as usize;
        let last = header[1] == 1;
        let title_len = u16::from_le_bytes([header[2], header[3]]) as usize;
        if delta > 3 || header[1] > 1 || title_len > 640 {
            return None;
        }
        let base = (n * BLOCK).checked_add(delta)?;
        let title = core::str::from_utf8(bytes.get(HEADER..HEADER + title_len)?).ok()?;
        let text = core::str::from_utf8(bytes.get(HEADER + title_len..)?).ok()?;
        let end = base.checked_add(text.len())?;
        if !(base..end).contains(&at)
            || text.len() + delta > BLOCK + 3
            || (last && !text.ends_with('\n'))
        {
            return None;
        }
        let mut output = Output {
            text: text.into(),
            headings: Vec::new(),
        };
        let mut start = None;
        for (i, _) in text.char_indices() {
            if header[4 + i / 8] & (1 << (i % 8)) != 0 {
                start.get_or_insert(i);
            } else if let Some(a) = start.take() {
                output.headings.push(a..i);
            }
        }
        if let Some(a) = start {
            output.headings.push(a..text.len());
        }
        Some(Self {
            base,
            section: Section {
                index,
                title: title.into(),
                output,
            },
            last,
        })
    }

    pub fn append(self, section: &mut Rc<Section>) {
        let section = Rc::get_mut(section).expect("live windows are private");
        section.title = self.section.title;
        let out = &mut section.output;
        let shift = out.text.len();
        out.text.push_str(&self.section.output.text);
        out.headings.extend(
            self.section
                .output
                .headings
                .into_iter()
                .map(|r| shift + r.start..shift + r.end),
        );
    }
}

// Save only newly produced blocks. The last one may be a prefix, sufficient
// to redisplay pages before the reader has finished the current chapter.
// Only a successful end-of-entry check can write an end-of-chapter marker.
pub(super) fn store(
    book: &Publication<'_>,
    section: &Section,
    base: usize,
    before: usize,
    last: bool,
) {
    let Some(cache) = book.cache.as_deref() else {
        return;
    };
    let text = section.text();
    if text.len() == before {
        return;
    }
    let end = base + text.len();
    for n in (base + before) / BLOCK..=(end - 1) / BLOCK {
        let Some(local) = (n * BLOCK).checked_sub(base) else {
            continue;
        };
        let start = text.ceil_char_boundary(local);
        let stop = text.ceil_char_boundary(local + BLOCK);
        if start == stop {
            continue;
        }
        let mut bytes = Vec::with_capacity(HEADER + section.title.len() + stop - start + 16);
        bytes.push((start - local) as u8);
        bytes.push(u8::from(last && stop == text.len()));
        bytes.extend_from_slice(&(section.title.len() as u16).to_le_bytes());
        bytes.resize(HEADER, 0);
        for span in &section.output.headings {
            if span.start >= stop {
                break;
            }
            for i in span.start.max(start)..span.end.min(stop) {
                let at = i - start;
                bytes[4 + at / 8] |= 1 << (at % 8);
            }
        }
        bytes.extend_from_slice(section.title.as_bytes());
        bytes.extend_from_slice(&text.as_bytes()[start..stop]);
        CacheKey::text(book.book_id(), section.index, n).write(cache, bytes);
    }
}
