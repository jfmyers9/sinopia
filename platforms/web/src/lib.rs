//! Browser bridge. The font lives in the module, the text belongs to the
//! reader, and each returned pixel buffer is a snapshot safe across WASM calls.
use reader_core::{Frame, Input, TextReader, TextStyle, View};
use wasm_bindgen::prelude::*;

const FONT: &[u8] = include_bytes!("../../../assets/fonts/LiberationSerif-Regular.ttf");

#[wasm_bindgen]
pub struct Reader {
    book: TextReader<'static>,
    frame: Frame,
    len: usize,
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
        let len = text.len();
        let book = TextReader::with_first_page_inset(text, FONT, &frame, style, inset)?;
        Ok(Self { book, frame, len })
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
        self.book.page_range().end == self.len
    }

    #[wasm_bindgen(getter)]
    pub fn content(&self) -> String {
        self.book.page_text().to_owned()
    }
}
