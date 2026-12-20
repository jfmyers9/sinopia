//! Browser bridge. The font lives in the module, the text belongs to the
//! reader, and each returned pixel buffer is a snapshot safe across WASM calls.
use sinopia_core::{
    EpubLimits, Frame, Input, ProgressStore, Publication, ReadingPosition, TextReader, TextStyle,
    View,
};
use sinopia_storage::{MemoryReader, WebCache, WebStorage};
use std::rc::Rc;
use wasm_bindgen::prelude::*;

const FONT: &[u8] = include_bytes!("../../desktop/assets/fonts/LiberationSerif-Regular.ttf");

#[wasm_bindgen]
pub struct Reader {
    book: TextReader<'static>,
    frame: Frame,
}

#[wasm_bindgen]
impl Reader {
    #[wasm_bindgen(constructor)]
    pub fn new(
        text: String,
        width: u16,
        height: u16,
        size: u16,
        margin: u16,
        gap: u16,
        inset: u16,
    ) -> Result<Reader, JsError> {
        let frame = Frame::new(width, height, 8 * 1024 * 1024)?;
        let style = TextStyle {
            font_size: size,
            margin,
            line_gap: gap,
        };

        let book = TextReader::with_first_page_inset(text, FONT, &frame, style, inset)?;
        Ok(Self { book, frame })
    }

    #[wasm_bindgen(getter)]
    pub fn chapter(&self) -> Option<usize> {
        self.book.chapter_index()
    }

    pub fn render(&mut self) -> Vec<u8> {
        self.book.render(&mut self.frame);
        self.frame.pixels().to_vec()
    }

    pub fn turn(&mut self, forward: bool) -> Result<bool, JsError> {
        Ok(self.book.try_turn(if forward {
            Input::Next
        } else {
            Input::Previous
        })?)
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
        Ok(self.book.go_to_chapter(index)?)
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

    pub fn save_progress(&self, mut storage: WebStorage) -> Result<(), JsValue> {
        storage.save(self.book.book_id(), self.book.position())
    }

    pub fn index_more(&mut self, limit: usize) -> Result<Option<usize>, JsError> {
        Ok(self.book.try_index_more(limit)?)
    }

    pub fn go_to_page(&mut self, number: usize) -> Result<bool, JsError> {
        Ok(self.book.try_go_to_page(number)?)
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
pub struct EpubBook(Rc<Publication<'static>>);

#[wasm_bindgen]
impl EpubBook {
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
        let publication = Publication::with_limits(MemoryReader(bytes), limits)?;
        Ok(Self(Rc::new(match cache {
            Some(cache) => publication.with_cache(cache),
            None => publication,
        })))
    }

    #[wasm_bindgen(getter)]
    pub fn title(&self) -> String {
        self.0.title().into()
    }

    #[wasm_bindgen(getter)]
    pub fn author(&self) -> String {
        self.0.author().into()
    }

    #[wasm_bindgen(getter)]
    pub fn chapters(&self) -> Vec<String> {
        self.0.spine().iter().map(|c| c.title.clone()).collect()
    }

    /// Resolve the starting spine item before decoding any chapter.
    pub fn saved_position(&self, mut storage: WebStorage) -> Result<Option<Vec<u32>>, JsValue> {
        Ok(self.0.saved_position(&mut storage)?.and_then(|p| {
            let index = p.chapter?;
            if index as usize >= self.0.spine().len() {
                return None;
            }
            Some(vec![index, u32::try_from(p.byte_offset).ok()?])
        }))
    }

    pub fn layout(
        &self,
        width: u16,
        height: u16,
        size: u16,
        margin: u16,
        gap: u16,
        chapter: Option<usize>,
    ) -> Result<Reader, JsError> {
        let frame = Frame::new(width, height, 8 * 1024 * 1024)?;
        let style = TextStyle {
            font_size: size,
            margin,
            line_gap: gap,
        };
        let book = TextReader::from_publication(
            self.0.clone(),
            chapter.unwrap_or(0),
            FONT,
            &frame,
            style,
        )?;
        Ok(Reader { book, frame })
    }
}
