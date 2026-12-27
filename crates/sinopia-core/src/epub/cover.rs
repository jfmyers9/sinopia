//! Optional artwork. All failures are fixed diagnostic codes. Never put
//! paths, book details or errors supplied by the archive in those codes.
use super::{
    Budget, EpubError, Files, ReadAt,
    archive::{PayloadRead, Resource},
    inflate::{BLOCK, EntryReader},
    resolve,
    xml::{Event, walk},
};
use alloc::{string::String, vec::Vec};
use core::fmt;

const MAX_WRAPPER: usize = 8192;

pub(super) type Art<T> = Result<T, &'static str>;

#[derive(Default)]
pub(super) enum Selection {
    #[default]
    Missing,
    Named(String),
    Invalid(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Media {
    Jpeg,
    Png,
    Wrapper,
    Other,
}

impl Media {
    pub(super) fn parse(media: Option<&str>, xhtml: bool) -> Self {
        let name = media.unwrap_or_default().trim();
        if ["image/jpeg", "image/jpg", "image/pjpeg"]
            .iter()
            .any(|m| name.eq_ignore_ascii_case(m))
        {
            Self::Jpeg
        } else if name.eq_ignore_ascii_case("image/png") {
            Self::Png
        } else if xhtml || name.eq_ignore_ascii_case("image/svg+xml") {
            Self::Wrapper
        } else {
            Self::Other
        }
    }
}

type Item = (String, String, bool, Media);

impl Selection {
    pub(super) fn mark(&mut self, id: Option<&str>) {
        let Some(id) = id.map(str::trim).filter(|s| !s.is_empty()) else {
            *self = Self::Invalid("metadata");
            return;
        };
        *self = match self {
            Self::Missing if id.len() > 256 => Self::Invalid("limit"),
            Self::Missing => match Budget(256).copy(id) {
                Ok(name) => Self::Named(name),
                Err(_) => Self::Invalid("memory"),
            },
            Self::Named(name) if name == id => return,
            Self::Named(_) => Self::Invalid("conflict"),
            Self::Invalid(_) => return,
        };
    }

    // Prefer explicit EPUB 2/3 image IDs. A guide is often a separate
    // XHTML page, so use it only in the absence of an explicit declaration.
    pub(super) fn select(
        self,
        guide: Self,
        package: &str,
        items: &[Item],
        budget: &mut Budget,
        spine: &[String],
        nav: Option<&str>,
    ) -> Art<Paths> {
        let item = match self {
            Self::Named(id) => {
                &items[items
                    .binary_search_by(|i| i.0.cmp(&id))
                    .map_err(|_| "metadata")?]
            }
            Self::Invalid(code) => return Err(code),
            Self::Missing => match guide {
                Self::Missing => return Err("absent"),
                Self::Invalid(code) => return Err(code),
                Self::Named(href) => {
                    let href = href.split('#').next().unwrap_or_default();
                    let mut matches = items.iter().filter(|item| item.1 == href);
                    let item = matches.next().ok_or("metadata")?;
                    if matches.next().is_some() {
                        return Err("conflict");
                    }
                    item
                }
            },
        };
        let mut path = |href: &str| {
            let name = resolve(package, href).map_err(|_| "metadata")?;
            budget.charge(name.len()).map_err(|_| "limit")?;
            if nav == Some(&name) {
                return Err("metadata");
            }
            Ok(name)
        };
        let mut wrapper = None;
        let image = match item.3 {
            Media::Jpeg | Media::Png => item,
            Media::Other => return Err("encoding"),
            Media::Wrapper => {
                // Keep at most one extra descriptor. The wrapper must
                // explicitly reference this exact manifest entry on read.
                // Preserve existing JPEG wrappers even if the EPUB has
                // unrelated PNGs. Never guess between multiple candidates.
                let kind = if items.iter().any(|i| i.3 == Media::Jpeg) {
                    Media::Jpeg
                } else {
                    Media::Png
                };
                let mut images = items.iter().filter(|i| i.3 == kind);
                let image = images.next().ok_or("wrapper")?;
                if images.next().is_some() {
                    return Err("wrapper");
                }
                wrapper = Some(path(&item.1)?);
                image
            }
        };
        let media = image.3;
        let image = path(&image.1)?;
        if spine.contains(&image) || wrapper.as_ref() == Some(&image) {
            return Err("metadata");
        }
        Ok(Paths {
            image,
            wrapper,
            media,
        })
    }
}

#[derive(Debug)]
pub(super) struct Paths {
    image: String,
    media: Media,
    wrapper: Option<String>,
}

impl Paths {
    pub(super) fn contains(&self, path: &str) -> bool {
        self.image == path || self.wrapper.as_deref() == Some(path)
    }

    pub(super) fn locate<R: ReadAt<Error: fmt::Display>>(self, files: &Files<'_, R>) -> Art<Cover> {
        let image = files.resource(&self.image).map_err(reason)?;
        if let Some(doc) = self.wrapper {
            let body = files.resource(&doc).map_err(reason)?;
            let limits = files.limits;
            body.sizes(
                MAX_WRAPPER
                    .min(limits.chapter_bytes)
                    .min(limits.collected_chapter_bytes),
            )
            .map_err(reason)?;
            let mut pair = Vec::new();
            pair.try_reserve_exact(2).map_err(|_| "memory")?;
            pair.push((doc, body));
            pair.push((self.image, image));
            Ok(Cover::Wrapped(pair, self.media))
        } else {
            Ok(Cover::Direct(image, self.media))
        }
    }
}

fn reason(error: EpubError) -> &'static str {
    match error {
        EpubError::Limit => "limit",
        EpubError::Compression | EpubError::Encrypted => "encoding",
        _ => "read",
    }
}

// Direct images retain only the original resource descriptor. A wrapped
// cover keeps the two paths for checking the local reference on demand.
pub(super) enum Cover {
    Direct(Resource, Media),
    Wrapped(Vec<(String, Resource)>, Media),
}

impl Cover {
    pub(super) fn image_key(&self) -> Option<(u64, u32)> {
        let entry = match self {
            Self::Direct(image, _) => image,
            Self::Wrapped(pair, _) => &pair.get(1)?.1,
        };
        Some((entry.expanded, entry.crc))
    }

    pub(super) fn read(
        &self,
        source: &PayloadRead<'_>,
        limit: usize,
        allow_png: bool,
    ) -> Art<Vec<u8>> {
        let media = match self {
            Self::Direct(_, kind) | Self::Wrapped(_, kind) => *kind,
        };
        if media == Media::Png && !allow_png {
            return Err("png");
        }
        let entry = match self {
            Self::Direct(image, _) => image,
            Self::Wrapped(pair, _) => {
                let [(doc, body), (expected, image)] = pair.as_slice() else {
                    return Err("wrapper");
                };
                image.sizes(limit).map_err(reason)?;
                let bytes = read(body, source, limit.min(MAX_WRAPPER))?;
                let mut found = false;
                walk(
                    core::str::from_utf8(&bytes).map_err(|_| "wrapper")?,
                    |event| {
                        if let Event::Open(tag) = event {
                            let href = match tag.name {
                                "img" => tag.attr("src"),
                                "image" => tag.attr("href"),
                                "base" => return Err(EpubError::Path),
                                _ => return Ok(()),
                            };
                            if found || resolve(doc, href.ok_or(EpubError::Path)?)? != *expected {
                                return Err(EpubError::Path);
                            }
                            found = true;
                        }
                        Ok(())
                    },
                )
                .map_err(|_| "wrapper")?;
                if !found {
                    return Err("wrapper");
                }
                image
            }
        };
        let bytes = read(entry, source, limit)?;
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return if media == Media::Png {
                Ok(bytes)
            } else {
                Err("png")
            };
        }
        if media != Media::Jpeg
            || !bytes.starts_with(&[0xff, 0xd8, 0xff])
            || !bytes.ends_with(&[0xff, 0xd9])
        {
            return Err("encoding");
        }
        Ok(bytes)
    }
}

fn read(entry: &Resource, source: &PayloadRead<'_>, limit: usize) -> Art<Vec<u8>> {
    let (size, _) = entry.sizes(limit).map_err(reason)?;
    if size < 5 {
        return Err("encoding");
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).map_err(|_| "memory")?;
    let mut input = EntryReader::new(entry, limit).map_err(reason)?;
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
        let (written, done) = input.read(source, out).map_err(reason)?;
        offset += written;
        if done {
            break;
        }
        if written == 0 || offset > size {
            return Err("read");
        }
    }
    if offset != size {
        return Err("read");
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests;
