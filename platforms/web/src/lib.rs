//! Browser bridge. The font lives in the module, the text belongs to the
//! reader, and each returned pixel buffer is a snapshot safe across WASM calls.
use reader_core::{Epub, Frame, Input, ProgressStore, TextReader, TextStyle, View};
use reader_storage::WebStorage;
use std::rc::Rc;
use wasm_bindgen::prelude::*;

const FONT: &[u8] = include_bytes!("../../../assets/fonts/LiberationSerif-Regular.ttf");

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

    pub fn turn(&mut self, forward: bool) -> bool {
        self.book.handle(if forward {
            Input::Next
        } else {
            Input::Previous
        })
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

    pub fn index_more(&mut self, limit: usize) -> Option<usize> {
        self.book.index_more(limit)
    }

    pub fn go_to_page(&mut self, number: usize) -> bool {
        self.book.go_to_page(number)
    }

    pub fn page_at(&self, byte: usize) -> Option<usize> {
        self.book.page_at(byte)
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

/// The archive is decoded only on open. Reflows share immutable chapter data.
#[wasm_bindgen]
pub struct EpubBook(Rc<Epub>);

#[wasm_bindgen]
impl EpubBook {
    #[wasm_bindgen(constructor)]
    pub fn new(bytes: &[u8]) -> Result<EpubBook, JsError> {
        Ok(Self(Rc::new(Epub::load(bytes)?)))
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
        self.0.chapters().iter().map(|c| c.title.clone()).collect()
    }

    pub fn chapter_start(&self, index: usize) -> Option<usize> {
        self.0.chapters().get(index).map(|c| c.start)
    }

    pub fn layout(
        &self,
        width: u16,
        height: u16,
        size: u16,
        margin: u16,
        gap: u16,
    ) -> Result<Reader, JsError> {
        let frame = Frame::new(width, height, 8 * 1024 * 1024)?;
        let style = TextStyle {
            font_size: size,
            margin,
            line_gap: gap,
        };
        let book = TextReader::from_epub(self.0.clone(), FONT, &frame, style)?;
        Ok(Reader { book, frame })
    }
}
