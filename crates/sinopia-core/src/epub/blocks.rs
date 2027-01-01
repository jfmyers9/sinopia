//! Normalized byte blocks, independent of the font and page geometry.
//! Round each boundary up to a UTF-8 character boundary. Compact sorted
//! style spans preserve heading, blockquote, emphasis, strong, and scene-break
//! styles even when a span crosses several blocks.
use super::{
    Publication, Section,
    xhtml::{Output, StyleFlags, StyleSpan},
};
use crate::{CacheKey, MAX_CACHE_RECORD};
use alloc::{rc::Rc, vec::Vec};

const BLOCK: usize = 4096;
const HEADER: usize = 6;
const SPAN_BYTES: usize = 8;

pub(super) struct Block {
    pub base: usize,
    pub section: Section,
    pub last: bool,
}

impl Block {
    pub fn load(book: &Publication<'_>, index: usize, at: usize) -> Option<Self> {
        let n = at / BLOCK;
        let bytes = CacheKey::text(book.cache_id(), index, n).read(book.cache.as_deref()?)?;
        let header = bytes.get(..HEADER)?;
        let delta = header[0] as usize;
        let last = header[1] == 1;
        let title_len = u16::from_le_bytes([header[2], header[3]]) as usize;
        let span_count = u16::from_le_bytes([header[4], header[5]]) as usize;
        if delta > 3 || header[1] > 1 || title_len > 640 {
            return None;
        }
        let spans_end = HEADER.checked_add(span_count.checked_mul(SPAN_BYTES)?)?;
        let title_end = spans_end.checked_add(title_len)?;
        let base = (n * BLOCK).checked_add(delta)?;
        let span_bytes = bytes.get(HEADER..spans_end)?;
        let title = core::str::from_utf8(bytes.get(spans_end..title_end)?).ok()?;
        let text = core::str::from_utf8(bytes.get(title_end..)?).ok()?;
        let end = base.checked_add(text.len())?;
        if !(base..end).contains(&at)
            || text.len() + delta > BLOCK + 3
            || (last && !text.ends_with('\n'))
        {
            return None;
        }
        let mut spans = Vec::new();
        spans.try_reserve_exact(span_count).ok()?;
        let mut prev_end = 0usize;
        for chunk in span_bytes.as_chunks::<SPAN_BYTES>().0 {
            let start = u16::from_le_bytes([chunk[0], chunk[1]]) as usize;
            let stop = u16::from_le_bytes([chunk[2], chunk[3]]) as usize;
            let flags = StyleFlags::from_bits(u32::from_le_bytes(chunk[4..].try_into().ok()?))?;
            if flags.is_empty()
                || start < prev_end
                || start >= stop
                || stop > text.len()
                || !text.is_char_boundary(start)
                || !text.is_char_boundary(stop)
            {
                return None;
            }
            prev_end = stop;
            spans.push(StyleSpan {
                range: start..stop,
                flags,
            });
        }
        Some(Self {
            base,
            section: Section {
                index,
                title: title.into(),
                #[cfg(feature = "references")]
                links: None,
                output: Output {
                    text: text.into(),
                    spans,
                },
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
        for span in self.section.output.spans {
            let start = shift + span.range.start;
            let end = shift + span.range.end;
            if let Some(last) = out.spans.last_mut()
                && last.range.end == start
                && last.flags == span.flags
            {
                last.range.end = end;
            } else {
                out.spans.push(StyleSpan {
                    range: start..end,
                    flags: span.flags,
                });
            }
        }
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
    let spans = &section.output.spans;
    for n in (base + before) / BLOCK..=(end - 1) / BLOCK {
        let Some(local) = (n * BLOCK).checked_sub(base) else {
            continue;
        };
        let start = text.ceil_char_boundary(local);
        let stop = text.ceil_char_boundary(local + BLOCK);
        if start == stop {
            continue;
        }
        let first_span = spans.partition_point(|s| s.range.end <= start);
        let mut span_count = 0usize;
        for span in &spans[first_span..] {
            if span.range.start >= stop {
                break;
            }
            if span.range.start.max(start) < span.range.end.min(stop) {
                span_count += 1;
            }
        }
        let payload = HEADER + span_count * SPAN_BYTES + section.title.len() + (stop - start);
        if span_count > u16::MAX as usize || payload > MAX_CACHE_RECORD - 16 {
            continue;
        }
        let mut bytes = Vec::with_capacity(payload + 16);
        bytes.push((start - local) as u8);
        bytes.push(u8::from(last && stop == text.len()));
        bytes.extend_from_slice(&(section.title.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&(span_count as u16).to_le_bytes());
        for span in &spans[first_span..] {
            if span.range.start >= stop {
                break;
            }
            let a = span.range.start.max(start);
            let b = span.range.end.min(stop);
            if a < b {
                bytes.extend_from_slice(&((a - start) as u16).to_le_bytes());
                bytes.extend_from_slice(&((b - start) as u16).to_le_bytes());
                bytes.extend_from_slice(&span.flags.packed().to_le_bytes());
            }
        }
        bytes.extend_from_slice(section.title.as_bytes());
        bytes.extend_from_slice(&text.as_bytes()[start..stop]);
        CacheKey::text(book.cache_id(), section.index, n).write(cache, bytes);
    }
}
