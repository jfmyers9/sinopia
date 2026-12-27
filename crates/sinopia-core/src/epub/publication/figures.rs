//! Optional page-local illustration metadata, separate from normalized text.
use super::{
    Publication, Reference,
    references::{Index, Svg},
};
use crate::epub::xml::{Event, Tag};
use alloc::{rc::Rc, string::String, vec::Vec};

const MAX_FIGURES: usize = 64;
const MAX_SVG: usize = 128 * 1024;

enum Source {
    Asset(Reference),
    Vector(String),
}

/// A standalone or embedded diagram. The reader owns placement, hosts decode
/// only the visible images. No image path or URI is resolved by the host.
#[derive(Clone)]
pub struct Figure {
    pub(crate) at: usize,
    chapter: usize,
    source: Rc<Source>,
    /// Left, top, width and height in frame pixels. Fit with aspect preserved.
    pub bounds: (usize, usize, usize, usize),
}

impl Figure {
    pub fn label(&self) -> &str {
        match &*self.source {
            Source::Asset(item) => &item.label,
            Source::Vector(_) => "Diagram",
        }
    }
    pub fn same_image(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.source, &other.source)
    }
    pub fn data(&self, book: &Publication<'_>, limit: usize) -> Option<Vec<u8>> {
        match &*self.source {
            Source::Asset(item) => book.reference_image(self.chapter, item, limit).ok(),
            Source::Vector(data) if data.len() <= limit => {
                let mut bytes = Vec::new();
                bytes.try_reserve_exact(data.len()).ok()?;
                bytes.extend_from_slice(data.as_bytes());
                Some(bytes)
            }
            _ => None,
        }
    }
}

#[derive(Default)]
pub(crate) struct Figures {
    pub items: Vec<Figure>,
    index: Option<Index>,
    svg: Svg,
    inline: Option<Vector>,
    disabled: bool,
    bytes: usize,
}

impl Figures {
    pub fn discard(&mut self, keep: usize) {
        self.items.retain(|f| f.at >= keep);
        self.bytes = self
            .items
            .iter()
            .map(|f| match &*f.source {
                Source::Asset(_) => 0,
                Source::Vector(data) => data.len(),
            })
            .sum();
    }

    fn add(&mut self, at: usize, chapter: usize, source: Source) {
        if self.items.len() >= MAX_FIGURES || self.items.try_reserve(1).is_err() {
            return;
        }
        if let Source::Vector(data) = &source {
            if data.len() > MAX_SVG - self.bytes {
                return;
            }
            self.bytes += data.len();
        }
        self.items.push(Figure {
            at,
            chapter,
            source: Rc::new(source),
            bounds: (0, 0, 0, 0),
        });
    }

    pub(in crate::epub) fn event(
        &mut self,
        book: &Publication<'_>,
        chapter: usize,
        at: usize,
        event: &Event<'_, '_>,
        visible: bool,
    ) {
        if self.disabled {
            return;
        }
        let layer = self.svg.raster(event, visible);
        if let Event::Open(tag) = event {
            if tag.name == "base" || tag.attr("xml:base").is_some() {
                self.disabled = true;
                self.inline = None;
                return;
            }
            if visible && tag.name == "svg" && !hidden(tag) {
                self.inline = Some(Vector::default());
            }
            if layer || (visible && tag.name == "img" && !hidden(tag)) {
                if self.items.len() == MAX_FIGURES {
                    return;
                }
                if self.index.is_none() {
                    self.index = Index::open(book, chapter).ok();
                    if self.index.is_none() {
                        self.disabled = true;
                        return;
                    }
                }
                if let Some(index) = &self.index
                    && let Ok(Some(item)) = index.image(*tag, (book.book_id(), chapter), at)
                {
                    self.add(at, chapter, Source::Asset(item));
                    // Handle raster-only SVG wrappers as their own asset.
                    self.inline = None;
                }
                return;
            }
        }
        if let Some(vector) = &mut self.inline {
            if vector.event(event).is_none() {
                self.inline = None;
            } else if vector.depth == 0
                && let Some(vector) = self.inline.take()
                && vector.ink
            {
                self.add(at, chapter, Source::Vector(vector.data));
            }
        }
    }
}

fn hidden(tag: &Tag<'_, '_>) -> bool {
    tag.attr("hidden").is_some()
        || tag.attr("aria-hidden") == Some("true")
        || tag.attr("display") == Some("none")
}

// Capture only a passive SVG subset. Never reconstruct resource references,
// scripts, event handlers, foreign markup or document-defined entities.
#[derive(Default)]
struct Vector {
    data: String,
    depth: usize,
    ink: bool,
}

impl Vector {
    fn push(&mut self, text: &str) -> Option<()> {
        if text.len() > MAX_SVG - self.data.len() {
            return None;
        }
        self.data.try_reserve(text.len()).ok()?;
        self.data.push_str(text);
        Some(())
    }
    fn escaped(&mut self, text: &str) -> Option<()> {
        let mut start = 0;
        for (i, c) in text.match_indices(['&', '<', '"']) {
            self.push(&text[start..i])?;
            self.push(match c {
                "&" => "&amp;",
                "<" => "&lt;",
                _ => "&quot;",
            })?;
            start = i + 1;
        }
        self.push(&text[start..])
    }
    fn event(&mut self, event: &Event<'_, '_>) -> Option<()> {
        match event {
            Event::Open(t) => {
                match t.name {
                    "svg" | "g" | "title" | "desc" | "defs" | "linearGradient"
                    | "radialGradient" | "stop" => (),
                    "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon"
                    | "text" | "tspan" => self.ink = true,
                    _ => return None,
                }
                self.depth += 1;
                self.push("<")?;
                self.push(t.name)?;
                if self.depth == 1 {
                    self.push(" xmlns=\"http://www.w3.org/2000/svg\"")?;
                }
                for (key, value) in t.attrs {
                    if !matches!(
                        *key,
                        "id" | "style"
                            | "viewBox"
                            | "width"
                            | "height"
                            | "x"
                            | "y"
                            | "cx"
                            | "cy"
                            | "r"
                            | "rx"
                            | "ry"
                            | "x1"
                            | "y1"
                            | "x2"
                            | "y2"
                            | "d"
                            | "points"
                            | "transform"
                            | "fill"
                            | "stroke"
                            | "stroke-width"
                            | "stroke-linejoin"
                            | "stroke-linecap"
                            | "stroke-dasharray"
                            | "opacity"
                            | "fill-opacity"
                            | "stroke-opacity"
                            | "font-size"
                            | "font-weight"
                            | "text-anchor"
                            | "display"
                            | "offset"
                            | "stop-color"
                            | "fill-rule"
                    ) {
                        continue;
                    }
                    self.push(" ")?;
                    self.push(key)?;
                    self.push("=\"")?;
                    self.escaped(value)?;
                    self.push("\"")?;
                }
                self.push(">")?;
            }
            Event::Text(text) => self.escaped(text)?,
            Event::Close(name) => {
                self.depth = self.depth.checked_sub(1)?;
                self.push("</")?;
                self.push(name)?;
                self.push(">")?;
            }
        }
        Some(())
    }
}
