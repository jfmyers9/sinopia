//! Optional package artwork. Never guess a filename, open an XHTML wrapper
//! or select an arbitrary image when two declarations disagree.
use super::{
    Budget,
    archive::{PayloadRead, Resource},
    inflate::{BLOCK, EntryReader},
};
use alloc::{string::String, vec::Vec};

#[derive(Default)]
pub(super) enum Selection {
    #[default]
    Missing,
    Named(String),
    Unusable,
}

impl Selection {
    // One short-lived ID for EPUB 2 metadata or EPUB 3 cover-image. It has
    // a separate cap so optional data cannot exhaust the reading budget.
    pub(super) fn mark(&mut self, id: Option<&str>) {
        let Some(id) = id.filter(|s| !s.is_empty()) else {
            *self = Self::Unusable;
            return;
        };
        *self = match self {
            Self::Missing => match Budget(256).copy(id) {
                Ok(name) => Self::Named(name),
                Err(_) => Self::Unusable,
            },
            Self::Named(name) if name == id => return,
            _ => Self::Unusable,
        };
    }

    pub(super) fn id(&self) -> Option<&str> {
        match self {
            Self::Named(name) => Some(name),
            _ => None,
        }
    }
}

pub(super) fn read(entry: &Resource, source: &PayloadRead<'_>, limit: usize) -> Option<Vec<u8>> {
    let (size, _) = entry.sizes(limit).ok()?;
    if size < 5 {
        return None;
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).ok()?;
    let mut input = EntryReader::new(entry, limit).ok()?;
    let mut offset = 0usize;
    loop {
        // Inflate directly into the result, keeping positioned reads small.
        // A full final block can leave the DEFLATE end marker to consume.
        let end = offset.saturating_add(BLOCK).min(size);
        bytes.resize(end, 0);
        let mut tail = [0];
        let out = if offset == size {
            &mut tail[..]
        } else {
            &mut bytes[offset..]
        };
        let (written, done) = input.read(source, out).ok()?;
        offset += written;
        if done {
            break;
        }
        if written == 0 || offset > size {
            return None;
        }
    }
    // EntryReader has verified the sizes and CRC. Check the JPEG envelope
    // here and leave the image structure and dimensions to the host decoder.
    (offset == size && bytes.starts_with(&[0xff, 0xd8, 0xff]) && bytes.ends_with(&[0xff, 0xd9]))
        .then_some(bytes)
}

#[cfg(test)]
mod tests;
