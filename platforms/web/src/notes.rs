//! The browser owns scrolling and focus. Keep EPUB resolution, panel navigation
//! and the location trail in Rust. Only a validated, explicit jump moves it.
use crate::{EpubBook, Reader};
use sinopia_core::{
    BookId, Input, ReadingPosition, ReferenceKind, controls::Command, touch::Gesture,
};
use sinopia_reader::notes::{Action, Panel};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct Notes {
    id: BookId,
    panel: Panel,
}

fn pair(at: ReadingPosition) -> Option<Vec<u32>> {
    Some(vec![at.chapter?, u32::try_from(at.byte_offset).ok()?])
}

#[wasm_bindgen]
impl Reader {
    // Parse one bounded chapter per layout, never one archive scan per tap.
    // A bad optional index must not make the book itself unreadable.
    fn index_links(&mut self) {
        let Some(chapter) = self.book.chapter_index() else {
            return;
        };
        if self
            .links
            .as_ref()
            .is_some_and(|(index, _)| *index == chapter)
        {
            return;
        }
        self.links = None;
        let Some(publication) = self.book.publication() else {
            return;
        };
        let mut links = publication.references(chapter).unwrap_or_default();
        links.retain(|link| link.kind != ReferenceKind::Image);
        self.links = Some((chapter, links));
    }

    /// Reading-surface underlines use the same page-relative coordinates as taps.
    /// Leave raw frame exports and cross-device typography checks undecorated.
    pub fn render_links(&mut self) -> Vec<u8> {
        if !self.book.page_may_have_links() {
            return self.render();
        }
        self.index_links();
        let Some((_, links)) = &self.links else {
            return self.render();
        };
        let page = self.book.page_range();
        let mut ranges = Vec::new();
        if ranges.try_reserve_exact(links.len()).is_ok() {
            for link in links {
                let start = link.start.max(page.start);
                let end = link.end.min(page.end);
                if start < end {
                    ranges.push(start - page.start..end - page.start)
                }
            }
        }
        self.book.render_highlights(&mut self.frame, &ranges);
        self.frame.pixels().to_vec()
    }

    pub fn notes(&self) -> Option<Notes> {
        self.book.publication()?;
        Some(Notes {
            id: self.book.book_id(),
            panel: Panel::list(&self.book),
        })
    }

    // Filter holds, cancelled touches and swipes before resolving a marker.
    pub fn note_at(&mut self, points: &[u16], elapsed_ms: u32) -> Option<Notes> {
        let Gesture::Tap(x, y) = self.gesture(points, elapsed_ms)? else {
            return None;
        };
        let byte = self.book.page_range().start + self.book.page_byte_at(x, y)?;
        if !self.book.may_link_at(byte) {
            return None;
        }
        self.index_links();
        let link = self
            .links
            .as_ref()?
            .1
            .iter()
            .find(|link| (link.start..link.end).contains(&byte))?;
        Some(Notes {
            id: self.book.book_id(),
            panel: Panel::open(&self.book, link),
        })
    }
}

#[wasm_bindgen]
impl Notes {
    #[wasm_bindgen(getter)]
    pub fn title(&self) -> String {
        self.panel.title().into()
    }

    #[wasm_bindgen(getter)]
    pub fn text(&self) -> String {
        self.panel.text().into()
    }

    #[wasm_bindgen(getter)]
    pub fn truncated(&self) -> bool {
        self.panel.truncated()
    }

    #[wasm_bindgen(getter)]
    pub fn items(&self) -> Vec<String> {
        self.panel.items().map(String::from).collect()
    }

    #[wasm_bindgen(getter)]
    pub fn target(&self) -> Option<Vec<u32>> {
        pair(self.panel.target()?)
    }

    pub fn choose(&mut self, reader: &Reader, index: usize) -> bool {
        self.id == reader.book.book_id() && self.panel.choose(&reader.book, index) == Action::Stay
    }

    pub fn back(&mut self, reader: &Reader) -> bool {
        self.id == reader.book.book_id()
            && self.panel.command(&reader.book, Command::Back) == Action::Stay
    }
}

fn direction(forward: bool) -> Input {
    if forward {
        Input::Next
    } else {
        Input::Previous
    }
}

#[wasm_bindgen]
impl EpubBook {
    pub fn history_target(&self, forward: bool) -> Option<Vec<u32>> {
        pair(self.history.target(direction(forward))?)
    }

    /// Keep the trail with the publication across resizes. A failed seek
    /// or abandoned dialog never consumes a history entry. Both anchors can
    /// be in the middle of their page, so validate them independently.
    pub fn commit_jump(
        &mut self,
        current: &Reader,
        anchor: usize,
        next: &mut Reader,
        byte: usize,
        forward: Option<bool>,
    ) -> bool {
        if current.book.book_id() != self.book.book_id()
            || next.book.book_id() != self.book.book_id()
        {
            return false;
        }
        let (Some(from), Some(to)) = (
            current.visible_position(anchor),
            next.visible_position(byte),
        ) else {
            return false;
        };
        if let Some(forward) = forward {
            if !self
                .history
                .navigate::<()>(direction(forward), from, |at| Ok(at == to))
                .unwrap_or(false)
            {
                return false;
            }
        } else {
            if from == to {
                return false;
            }
            self.history.record(from, to);
        }
        next.effects = next.session.jumped();
        true
    }
}
