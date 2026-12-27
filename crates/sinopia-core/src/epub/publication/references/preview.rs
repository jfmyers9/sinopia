//! Capture the target block during normalization. Finish the scan to validate
//! the CRC and reject duplicate destinations, even after the preview fills.
use super::*;
use crate::epub::{archive::Resource, xml::MAX_DEPTH};

#[derive(Clone, Debug)]
pub struct ReferencePreview {
    pub text: String,
    pub links: Vec<Reference>,
    pub target: Option<ReadingPosition>,
    pub footnote: bool,
    pub truncated: bool,
}

impl Publication<'_> {
    fn supplement(&self, path: &str) -> Result<Resource> {
        let archive = tinyzip::Archive::open(Borrowed(self))?;
        let mut files = Files::new(self, &archive, self.limits)?;
        if files.contains("META-INF/encryption.xml") {
            files.walk("META-INF/encryption.xml", |event| {
                if let Event::Open(tag) = event
                    && tag.name == "CipherReference"
                    && resolve("", tag.attr("URI").ok_or(EpubError::Path)?)? == path
                {
                    return Err(EpubError::Encrypted);
                }
                Ok(())
            })?;
        }
        files.resource(path)
    }

    /// Resolve one local link without collecting a chapter or touching the
    /// active layout. Extra XHTML may be read but never becomes a save anchor.
    pub fn preview_reference(
        &self,
        reference: &Reference,
        max_bytes: usize,
    ) -> Result<ReferencePreview> {
        if reference.origin.0 != self.book_id() {
            return Err(EpubError::Chapter);
        }
        let auxiliary;
        let (resource, fragment, chapter, mut index) = match &reference.target {
            Target::Image(..) => return Err(EpubError::Path),
            Target::Passage(n, id) => {
                let item = self.spine.get(*n).ok_or(EpubError::Chapter)?;
                (&item.resource, id, Some(*n), Index::open(self, *n)?)
            }
            Target::Supplement(path, id) => {
                let mut index = Index::open(self, 0)?;
                if index.documents.binary_search(path).is_err() {
                    return Err(EpubError::Path);
                }
                index.origin = usize::MAX;
                index.base = Budget(MAX_URI).copy(path)?;
                auxiliary = self.supplement(path)?;
                (&auxiliary, id, None, index)
            }
        };
        // Image data is never part of a text preview.
        index.images = Vec::new();
        let id = percent_decode_str(fragment)
            .decode_utf8()
            .map_err(|_| EpubError::Path)?;
        let mut preview = ReferencePreview {
            text: String::new(),
            links: Vec::new(),
            target: None,
            footnote: reference.kind == ReferenceKind::Footnote,
            truncated: false,
        };
        let mut remaining = max_bytes.min(16 * 1024);
        let mut link_budget = Budget(4096);
        let mut depth = 0usize;
        let mut blocks = [false; MAX_DEPTH];
        let mut notes = [false; MAX_DEPTH];
        let mut seen = id.is_empty();
        let mut finished = false;
        let mut stop = None;
        let mut start = None;
        let mut active: Option<usize> = None;
        self.walk_document(resource, |open, close, at, emitted| {
            if let Some(tag) = open {
                if tag.name == "base" || tag.attr("xml:base").is_some() {
                    return Err(EpubError::Path);
                }
                // SVG raster tags may be reported without a visible end tag.
                if tag.name == "image" {
                    return Ok(());
                }
                if depth >= MAX_DEPTH {
                    return Err(EpubError::Limit);
                }
                let semantic = |attr: &str| {
                    tag.attr(attr).is_some_and(|s| {
                        s.split_ascii_whitespace().any(|t| {
                            matches!(t, "footnote" | "endnote" | "doc-footnote" | "doc-endnote")
                        })
                    })
                };
                notes[depth] = semantic("epub:type") || semantic("role");
                blocks[depth] = notes[depth]
                    || matches!(
                        tag.name,
                        "p" | "li"
                            | "aside"
                            | "dd"
                            | "dt"
                            | "blockquote"
                            | "h1"
                            | "h2"
                            | "h3"
                            | "h4"
                            | "h5"
                            | "h6"
                            | "pre"
                            | "td"
                    );
                depth += 1;
                if !id.is_empty()
                    && (tag.attr("id") == Some(&id)
                        || tag.attr("xml:id") == Some(&id)
                        || (tag.name == "a" && tag.attr("name") == Some(&id)))
                {
                    if seen {
                        return Err(EpubError::Path);
                    }
                    seen = true;
                    if matches!(tag.name, "div" | "section") && preview.footnote {
                        blocks[depth - 1] = true
                    }
                }
                if seen && !finished {
                    if stop.is_none() {
                        let semantic = notes[..depth].iter().rposition(|n| *n);
                        preview.footnote |= semantic.is_some();
                        stop = semantic
                            .or_else(|| blocks[..depth].iter().rposition(|b| *b))
                            .map(|i| i + 1);
                    }
                    if tag.name == "a"
                        && !preview.truncated
                        && preview.links.len() < 12
                        && let Ok(Some((kind, target))) = index.target(tag, &mut link_budget)
                    {
                        preview.links.try_reserve(1).map_err(|_| EpubError::Limit)?;
                        active = Some(preview.links.len());
                        preview.links.push(Reference {
                            start: at,
                            end: at,
                            label: String::new(),
                            kind,
                            origin: (self.book_id(), index.origin),
                            target,
                        });
                    }
                }
            }
            if seen && !finished && !preview.truncated {
                let text = if start.is_none() {
                    emitted.trim_start()
                } else {
                    emitted
                };
                if !text.is_empty() {
                    let byte = at + emitted.len() - text.len();
                    start.get_or_insert(byte);
                    if stop.is_none() {
                        stop = Some(depth)
                    }
                    let len = text.floor_char_boundary(remaining.min(text.len()));
                    preview
                        .text
                        .try_reserve(len)
                        .map_err(|_| EpubError::Limit)?;
                    preview.text.push_str(&text[..len]);
                    remaining -= len;
                    preview.truncated = len < text.len();
                    if let Some(i) = active
                        && preview.links[i]
                            .extend(byte, &text[..len], &mut link_budget)
                            .is_err()
                    {
                        // An oversized nested link must not hide the note itself.
                        preview.links.pop();
                        active = None;
                    }
                }
            }
            if let Some(tag) = close {
                if tag == "a" {
                    active = None;
                }
                if stop == Some(depth) {
                    finished = start.is_some() || !id.is_empty();
                    stop = None;
                }
                depth = depth.saturating_sub(1);
            }
            Ok(())
        })?;
        let byte = start.ok_or(EpubError::Path)?;
        preview.text.truncate(preview.text.trim_end().len());
        if preview.text.is_empty() {
            return Err(EpubError::Limit);
        }
        preview.links.retain(|r| !r.label.is_empty());
        preview.target = chapter.map(|c| ReadingPosition {
            chapter: Some(c as u32),
            byte_offset: if id.is_empty() { 0 } else { byte as u64 },
        });
        Ok(preview)
    }
}
