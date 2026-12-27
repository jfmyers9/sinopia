//! A transient stack of offline previews. Only an explicit Jump requests
//! navigation. The host acknowledges a successful jump before saving it.
extern crate alloc;
use alloc::{rc::Rc, vec::Vec};
use sinopia_core::{
    Frame, Input, ReadingPosition, Reference, ReferenceKind, ReferencePreview, TextReader,
    controls::Command,
};
mod paint;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Stay,
    Close,
    Jump(ReadingPosition),
}

const UNAVAILABLE: &str = "This link is unavailable.";
const EMPTY: &str = "No links on this page.";
const TITLE: &str = "Notes & links";
const DEPTH: usize = 5;
const PAGE_ITEMS: usize = 32;
const NOTE_BYTES: usize = 8192;

#[derive(Clone, Debug)]
enum Content {
    Message(&'static str),
    List(Vec<Reference>),
    Preview(ReferencePreview),
}

// Only display an actual numeric marker. A label like ‘tide table’ or
// the position of a link in the chapter is not a footnote number.
fn marker(reference: &Reference) -> Option<u16> {
    reference
        .label
        .trim()
        .trim_matches(['[', ']', '(', ')'])
        .parse()
        .ok()
}

#[derive(Clone, Debug)]
struct Layer {
    content: Rc<Content>,
    listing: bool,
    choice: usize,
    offset: usize,
    number: Option<u16>,
}

impl Layer {
    fn new(content: Content) -> Self {
        Self {
            listing: matches!(content, Content::List(_)),
            content: Rc::new(content),
            choice: 0,
            offset: 0,
            number: None,
        }
    }
    fn links(&self) -> &[Reference] {
        match &*self.content {
            Content::List(items) => items,
            Content::Preview(p) => &p.links,
            _ => &[],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Panel {
    active: Layer,
    trail: Vec<Layer>,
    view: paint::Geometry,
    extra: u16,
}
impl Panel {
    fn new(content: Content) -> Self {
        Self {
            active: Layer::new(content),
            trail: Vec::new(),
            view: Default::default(),
            extra: 0,
        }
    }

    /// Coordinates precede any remapping of page-turn zones.
    pub fn at(reader: &TextReader<'_>, x: u16, y: u16) -> Option<Self> {
        if !reader.page_may_have_links() {
            return None;
        }
        let at = reader.page_range().start + reader.page_byte_at(x, y)?;
        if !reader.may_link_at(at) {
            return None;
        }
        let item = reader
            .publication()?
            .references(reader.chapter_index()?)
            .ok()?
            .into_iter()
            .find(|r| r.kind != ReferenceKind::Image && (r.start..r.end).contains(&at))?;
        Some(Self::open(reader, &item))
    }

    pub fn open(reader: &TextReader<'_>, reference: &Reference) -> Self {
        let mut panel = Self::new(Self::resolve(reader, reference));
        panel.active.number = marker(reference);
        panel
    }

    fn resolve(reader: &TextReader<'_>, reference: &Reference) -> Content {
        reader
            .publication()
            .and_then(|book| book.preview_reference(reference, NOTE_BYTES).ok())
            .map(Content::Preview)
            .unwrap_or(Content::Message(UNAVAILABLE))
    }

    pub fn list(reader: &TextReader<'_>) -> Self {
        if !reader.page_may_have_links() {
            return Self::new(Content::Message(EMPTY));
        }
        let Some(mut refs) = reader
            .publication()
            .zip(reader.chapter_index())
            .and_then(|(book, n)| book.references(n).ok())
        else {
            return Self::new(Content::Message("Links unavailable."));
        };
        let page = reader.page_range();
        refs.retain(|r| r.kind != ReferenceKind::Image && r.start < page.end && r.end > page.start);
        refs.truncate(PAGE_ITEMS);
        if refs.is_empty() {
            Self::new(Content::Message(EMPTY))
        } else {
            Self::new(Content::List(refs))
        }
    }
    pub fn title(&self) -> &str {
        if self.active.listing {
            return TITLE;
        }
        match &*self.active.content {
            Content::Preview(p) if p.footnote => "Footnote",
            Content::Preview(_) => "Link",
            _ => TITLE,
        }
    }
    pub fn text(&self) -> &str {
        if self.active.listing {
            return "";
        }
        match &*self.active.content {
            Content::Message(text) => text,
            Content::Preview(p) => &p.text,
            _ => "",
        }
    }
    pub fn truncated(&self) -> bool {
        matches!(&*self.active.content,Content::Preview(p) if p.truncated)
    }
    pub fn items(&self) -> impl Iterator<Item = &str> {
        self.active.links().iter().map(|r| r.label.as_str())
    }
    pub fn selected(&self) -> usize {
        self.active.choice
    }
    pub fn target(&self) -> Option<ReadingPosition> {
        match &*self.active.content {
            Content::Preview(p) if !self.active.listing => p.target,
            _ => None,
        }
    }
    pub fn choose(&mut self, reader: &TextReader<'_>, index: usize) -> Action {
        let Some(reference) = self.active.links().get(index) else {
            return Action::Stay;
        };
        let number = marker(reference);
        let content = if self.trail.len() >= DEPTH - 1 {
            Content::Message("Link depth limit reached.")
        } else {
            Self::resolve(reader, reference)
        };
        if self.trail.try_reserve(1).is_err() {
            return Action::Stay;
        }
        self.active.choice = index;
        self.trail
            .push(core::mem::replace(&mut self.active, Layer::new(content)));
        self.active.number = number;
        self.view = Default::default();
        Action::Stay
    }
    fn back(&mut self) -> Action {
        if self.active.listing && matches!(*self.active.content, Content::Preview(_)) {
            self.active.listing = false;
        } else if let Some(layer) = self.trail.pop() {
            self.active = layer;
        } else {
            return Action::Close;
        }
        self.view = Default::default();
        Action::Stay
    }
    fn links(&mut self) -> Action {
        if !self.active.links().is_empty() {
            self.active.listing = true;
        }
        Action::Stay
    }
    pub fn command(&mut self, reader: &TextReader<'_>, command: Command) -> Action {
        use Command::*;
        match command {
            Back => return self.back(),
            Select if self.active.listing => return self.choose(reader, self.selected()),
            Select => {
                return self
                    .target()
                    .map(Action::Jump)
                    .unwrap_or_else(|| self.back());
            }
            Menu => return self.links(),
            Up | Left | Turn(Input::Previous) => {
                if self.active.listing {
                    self.active.choice = self.selected().saturating_sub(1);
                } else if let Some(start) = self.view.adjacent(self.active.offset, false) {
                    self.active.offset = start;
                }
            }
            Down | Right | Turn(Input::Next) => {
                if self.active.listing {
                    self.active.choice =
                        (self.selected() + 1).min(self.active.links().len().saturating_sub(1));
                } else if let Some(next) = self.view.adjacent(self.active.offset, true) {
                    self.active.offset = next;
                } else if command == Right {
                    return self.links();
                }
            }
        }
        Action::Stay
    }
}

#[cfg(test)]
mod tests;
