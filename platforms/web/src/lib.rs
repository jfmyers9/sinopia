//! Browser bridge. Both fonts live in the module, the text belongs to the
//! reader, and each returned pixel buffer is a snapshot safe across WASM calls.
mod dictionary;
mod notes;
mod statistics;
mod sync;

use sinopia_core::{
    EpubError, EpubLimits, Frame, Input, LayoutOptions, PixelFormat, ProgressStore, Publication,
    ReadingPosition, TextReader, TextStyle, View,
    controls::{Cause, Change},
    dictionary::DictionaryOverlay,
    touch::{self, Gesture, PageAction},
};
use sinopia_reader::{
    Effects, Refresh, Session, WorkBudget,
    app::{self, Intent, Return, Route, Selection, Surface},
};
use sinopia_storage::{MemoryReader, WebCache, WebStorage, record};
use std::rc::Rc;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn library_matches(query: &str, title: &str, author: &str, filename: &str) -> bool {
    sinopia_storage::library::search::matches(query, title, author, filename)
}

/// The native dialog covers the reading window. Before the first successful
/// open, exiting the dialog returns to the file picker controls.
#[wasm_bindgen]
pub fn library_route(on_shelf: bool, has_reader: bool, action: &str) -> String {
    let surface = if on_shelf {
        Surface::Library(if has_reader {
            Return::Resume
        } else {
            Return::Exit
        })
    } else {
        Surface::Reading { library: true }
    };
    let intent = match action {
        "library" => Intent::Library,
        "back" => Intent::Back,
        "book" => Intent::Open(Selection::Book),
        "retained" => Intent::Open(Selection::Retained),
        _ => Intent::Open(Selection::Unavailable),
    };
    match app::navigate(surface, intent) {
        Route::Library => "library",
        Route::Open => "open",
        Route::Resume => "resume",
        Route::Exit => "exit",
        Route::Stay => "stay",
    }
    .into()
}

fn font(face: Option<&str>) -> &'static [u8] {
    match face {
        Some("sans") => sinopia_fonts::SANS,
        _ => sinopia_fonts::SERIF,
    }
}

// Presentation fields from the validated browser preferences. Optional
// margins inherit TextStyle.margin, including when an older client opens a book.
#[wasm_bindgen]
extern "C" {
    pub type WebLayout;
    #[wasm_bindgen(method, getter)]
    fn left(this: &WebLayout) -> Option<u16>;
    #[wasm_bindgen(method, getter)]
    fn right(this: &WebLayout) -> Option<u16>;
    #[wasm_bindgen(method, getter)]
    fn top(this: &WebLayout) -> Option<u16>;
    #[wasm_bindgen(method, getter)]
    fn bottom(this: &WebLayout) -> Option<u16>;
    #[wasm_bindgen(method, getter)]
    fn indent(this: &WebLayout) -> u16;
    #[wasm_bindgen(method, getter, js_name = paragraphGap)]
    fn paragraph_gap(this: &WebLayout) -> u16;
    #[wasm_bindgen(method, getter)]
    fn bold(this: &WebLayout) -> bool;
    #[wasm_bindgen(method, getter)]
    fn hyphenate(this: &WebLayout) -> bool;
    #[wasm_bindgen(method, getter)]
    fn justify(this: &WebLayout) -> bool;
}

#[wasm_bindgen]
pub struct Reader {
    book: TextReader<'static>,
    frame: Frame,
    session: Session,
    effects: Effects,
    links: Option<(usize, Vec<sinopia_core::Reference>)>,
}

impl Reader {
    fn visible_position(&self, anchor: usize) -> Option<ReadingPosition> {
        let chapter = self.book.chapter_index()?;
        let page = self.book.page_range();
        if !page.contains(&anchor) || !self.book.page_text().is_char_boundary(anchor - page.start) {
            return None;
        }
        Some(ReadingPosition {
            chapter: Some(chapter as u32),
            byte_offset: anchor as u64,
        })
    }

    fn from_layout(
        mut book: TextReader<'static>,
        frame: Frame,
        layout: Option<WebLayout>,
    ) -> Result<Self, JsError> {
        if let Some(layout) = layout {
            let options = LayoutOptions {
                left: layout.left(),
                right: layout.right(),
                top: layout.top(),
                bottom: layout.bottom(),
                indent: layout.indent(),
                paragraph_gap: layout.paragraph_gap(),
                bold: layout.bold(),
                hyphenate: layout.hyphenate(),
                ..Default::default()
            };
            if options != LayoutOptions::default() {
                book = book.with_layout(options)?;
            }
            book.set_justified(layout.justify());
        }
        Ok(Self {
            book,
            frame,
            session: Session::default(),
            effects: Effects::default(),
            links: None,
        })
    }

    // Keep the boolean navigation API. Even an error must replace the
    // previous action's effects before control returns to JavaScript.
    fn navigation(
        &mut self,
        result: Result<bool, EpubError>,
        success: impl FnOnce(&mut Session) -> Effects,
    ) -> Result<bool, JsError> {
        self.effects = Effects::default();
        let moved = result?;
        if moved {
            self.effects = success(&mut self.session);
        }
        Ok(moved)
    }
}

#[wasm_bindgen]
impl Reader {
    #[wasm_bindgen(getter)]
    pub fn book_id(&self) -> String {
        self.book.book_id().to_string()
    }

    #[wasm_bindgen(constructor)]
    #[expect(
        clippy::too_many_arguments,
        reason = "preserve the positional JS API with optional typography"
    )]
    pub fn new(
        text: String,
        width: u16,
        height: u16,
        size: u16,
        margin: u16,
        gap: u16,
        inset: u16,
        face: Option<String>,
        layout: Option<WebLayout>,
    ) -> Result<Reader, JsError> {
        let frame = Frame::new(width, height, 8 * 1024 * 1024)?;
        let style = TextStyle {
            font_size: size,
            margin,
            line_gap: gap,
        };

        let book =
            TextReader::with_first_page_inset(text, font(face.as_deref()), &frame, style, inset)?;
        Self::from_layout(book, frame, layout)
    }

    #[wasm_bindgen(getter)]
    pub fn chapter(&self) -> Option<usize> {
        self.book.chapter_index()
    }

    pub fn render(&mut self) -> Vec<u8> {
        self.book.render(&mut self.frame);
        self.frame.pixels().to_vec()
    }

    /// Packed, MSB-first panel snapshot for conformance checks. Mono1 applies
    /// its cutoff per glyph, which a threshold on blended Gray8 cannot reproduce.
    pub fn render_mono1(&self) -> Result<Vec<u8>, JsError> {
        let mut frame = Frame::with_format(
            self.frame.width() as u16,
            self.frame.height() as u16,
            PixelFormat::Mono1,
            self.frame.pixels().len(),
        )?;
        self.book.render(&mut frame);
        let mut snapshot = Vec::new();
        snapshot.try_reserve_exact(frame.pixels().len())?;
        snapshot.extend_from_slice(frame.pixels());
        Ok(snapshot)
    }

    /// Resolve the release without moving or recording a turn. The host
    /// retains the furthest sample to reject a drag back to the start.
    fn gesture(&self, points: &[u16], elapsed_ms: u32) -> Option<Gesture> {
        let &[x, y, far_x, far_y, end_x, end_y] = points else {
            return None;
        };
        let classify = |end| {
            touch::classify(
                self.frame.width(),
                self.frame.height(),
                (x, y),
                end,
                elapsed_ms.into(),
            )
        };
        let gesture = classify((end_x, end_y))?;
        if !matches!(gesture, Gesture::Swipe(_)) && classify((far_x, far_y))? != gesture {
            return None;
        }
        Some(gesture)
    }

    pub fn page_action(&self, points: &[u16], elapsed_ms: u32) -> Option<String> {
        let gesture = self.gesture(points, elapsed_ms)?;
        Some(
            match touch::page(&self.frame, gesture)? {
                PageAction::Turn(Input::Previous) => "previous",
                PageAction::Turn(Input::Next) => "next",
                PageAction::Typography => "typography",
                PageAction::Tools => "tools",
                PageAction::Library => "library",
                PageAction::Lookup(_, _) => "lookup",
            }
            .into(),
        )
    }

    /// Hit-test the actual layout, including headings and first-page insets.
    /// The browser's existing dictionary owns the subsequent StarDict lookup.
    pub fn word_at(&self, x: u16, y: u16) -> Option<String> {
        let mut selection = DictionaryOverlay::default();
        if selection.open_at(&self.book, x, y) != Change::Opened {
            return None;
        }
        selection.selected_word(&self.book).map(String::from)
    }

    pub fn turn(&mut self, forward: bool) -> Result<bool, JsError> {
        let result = self.book.try_turn(if forward {
            Input::Next
        } else {
            Input::Previous
        });
        self.navigation(result, |session| session.changed(Change::Turned))
    }

    /// Last navigation or layout effect. Native browser controls have no
    /// modal visibility transition paired with these events.
    #[wasm_bindgen(getter)]
    pub fn event(&self) -> Option<String> {
        match self.effects.events[0]? {
            Cause::Turn => Some("Turn".into()),
            Cause::Jump => Some("Jump".into()),
            Cause::Reflow => Some("Reflow".into()),
            _ => None,
        }
    }

    #[wasm_bindgen(getter)]
    pub fn needs_refresh(&self) -> bool {
        self.effects.refresh != Refresh::None
    }

    #[wasm_bindgen(getter)]
    pub fn should_save_position(&self) -> bool {
        self.effects.save_position
    }

    /// Called after a replacement layout has located the original passage.
    pub fn reflowed(&mut self) {
        self.effects = self.session.changed(Change::Reflow);
    }

    #[wasm_bindgen(getter)]
    pub fn first(&self) -> bool {
        self.book.is_first()
    }

    #[wasm_bindgen(getter)]
    pub fn chapter_title(&self) -> Option<String> {
        self.book.chapter_title().map(String::from)
    }

    pub fn go_to_chapter(&mut self, index: usize) -> Result<bool, JsError> {
        let result = self.book.go_to_chapter(index);
        self.navigation(result, |session| session.jumped())
    }

    pub fn valid_start(&self, byte: usize) -> bool {
        self.book
            .position_offset(ReadingPosition {
                chapter: self.book.chapter_index().map(|i| i as u32),
                byte_offset: byte as u64,
            })
            .is_some()
    }

    /// Return a validated anchor for the host's incremental indexer.
    pub fn saved_start(&self, storage: &WebStorage) -> Result<Option<usize>, JsValue> {
        Ok(storage
            .load(self.book.book_id())?
            .and_then(|position| self.book.position_offset(position)))
    }

    /// An explicit save always writes the visible page, including on retry.
    pub fn save_progress(&self, mut storage: WebStorage) -> Result<(), JsValue> {
        storage.save(self.book.book_id(), self.book.position())
    }

    /// Reflow can put the host's retained anchor in the middle of a page.
    /// Validate against the visible text only, without replaying the chapter.
    pub fn export_position(&self, anchor: usize) -> Option<Vec<u8>> {
        Some(record::encode(self.visible_position(anchor)?).into_bytes())
    }

    /// Show the exact passage selected by restore_anchor, even mid-page.
    pub fn position_excerpt(&self, anchor: usize) -> Option<String> {
        self.visible_position(anchor)?;
        Some(
            self.book.page_text()[anchor - self.start()..]
                .chars()
                .take(120)
                .collect(),
        )
    }

    /// Explicit confirmation only. Never replace an interior byte with the
    /// page start, or report a successful import when storage refused it.
    pub fn save_anchor(&self, anchor: usize, mut storage: WebStorage) -> Result<(), JsValue> {
        let position = self
            .visible_position(anchor)
            .ok_or_else(|| JsError::new("Invalid position"))?;
        storage.save(self.book.book_id(), position)
    }

    pub fn index_more(&mut self, limit: usize) -> Result<Option<usize>, JsError> {
        Ok(WorkBudget::new(limit).index_pages(&mut self.book)?)
    }

    pub fn go_to_page(&mut self, number: usize) -> Result<bool, JsError> {
        let result = self.book.try_go_to_page(number);
        self.navigation(result, |session| session.jumped())
    }

    /// Return undefined while indexing, false for an invalid byte and true
    /// for a silent restore. Defer validation until the index covers the byte
    /// to avoid synchronously replaying a distant chapter offset.
    pub fn restore_anchor(&mut self, byte: usize) -> Result<Option<bool>, JsError> {
        self.effects = Effects::default();
        let Some(page) = self.book.try_page_at(byte)? else {
            return Ok(self.index_more(0)?.map(|_| false));
        };
        if !self.valid_start(byte) {
            return Ok(Some(false));
        }
        self.book.try_go_to_page(page)?;
        Ok(Some(true))
    }

    pub fn page_at(&self, byte: usize) -> Result<Option<usize>, JsError> {
        Ok(self.book.try_page_at(byte)?)
    }

    #[wasm_bindgen(getter)]
    pub fn page(&self) -> usize {
        self.book.page_number().unwrap()
    }

    #[wasm_bindgen(getter)]
    pub fn start(&self) -> usize {
        self.book.page_range().start
    }

    #[wasm_bindgen(getter)]
    pub fn last(&self) -> bool {
        self.book.is_last()
    }

    #[wasm_bindgen(getter)]
    pub fn content(&self) -> String {
        self.book.page_text().to_owned()
    }
}

/// Keep the compressed archive once in WASM. Reflows share the active section.
#[wasm_bindgen]
pub struct EpubBook {
    book: Rc<Publication<'static>>,
    archive: Rc<MemoryReader>,
    history: sinopia_reader::history::History,
}

#[wasm_bindgen]
impl EpubBook {
    #[wasm_bindgen(getter)]
    pub fn book_id(&self) -> String {
        self.book.book_id().to_string()
    }

    #[wasm_bindgen(constructor)]
    pub fn new(
        bytes: Vec<u8>,
        chapter_limit: Option<usize>,
        cache: Option<WebCache>,
    ) -> Result<EpubBook, JsError> {
        let mut limits = EpubLimits::default();
        if let Some(limit) = chapter_limit {
            limits.chapter_bytes = limit;
        }
        let archive = Rc::new(MemoryReader(bytes));
        let publication = Publication::with_limits(sync::Archive(archive.clone()), limits)?;
        let book = Rc::new(match cache {
            Some(cache) => publication.with_cache(cache),
            None => publication,
        });
        Ok(Self {
            book,
            archive,
            history: Default::default(),
        })
    }

    #[wasm_bindgen(getter)]
    pub fn title(&self) -> String {
        self.book.title().into()
    }

    #[wasm_bindgen(getter)]
    pub fn author(&self) -> String {
        self.book.author().into()
    }

    #[wasm_bindgen(getter)]
    pub fn chapters(&self) -> Vec<String> {
        self.book.spine().iter().map(|c| c.title.clone()).collect()
    }

    /// Parse only canonical device saves for this EPUB. The preview layout
    /// must still match this exact spine item and restore its UTF-8 byte.
    pub fn position_file(&self, name: &str, bytes: &[u8]) -> Option<Vec<u32>> {
        if name != format!("{}.position", self.book.book_id()) {
            return None;
        }
        let data = std::str::from_utf8(bytes).ok()?;
        let position = record::decode(data)?;
        let chapter = position.chapter?;
        if chapter as usize >= self.book.spine().len() || record::encode(position) != data {
            return None;
        }
        Some(vec![chapter, u32::try_from(position.byte_offset).ok()?])
    }

    /// Resolve the starting spine item before decoding any chapter.
    pub fn saved_position(&self, mut storage: WebStorage) -> Result<Option<Vec<u32>>, JsValue> {
        Ok(self.book.saved_position(&mut storage)?.and_then(|p| {
            let index = p.chapter?;
            if index as usize >= self.book.spine().len() {
                return None;
            }
            Some(vec![index, u32::try_from(p.byte_offset).ok()?])
        }))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "preserve the positional JS API with optional typography"
    )]
    pub fn layout(
        &self,
        width: u16,
        height: u16,
        size: u16,
        margin: u16,
        gap: u16,
        chapter: Option<usize>,
        face: Option<String>,
        layout: Option<WebLayout>,
    ) -> Result<Reader, JsError> {
        let frame = Frame::new(width, height, 8 * 1024 * 1024)?;
        let style = TextStyle {
            font_size: size,
            margin,
            line_gap: gap,
        };
        let book = TextReader::from_publication(
            self.book.clone(),
            chapter.unwrap_or(0),
            font(face.as_deref()),
            &frame,
            style,
        )?;
        Reader::from_layout(book, frame, layout)
    }
}
