use super::{BookId, ProgressStore, ReadingPosition, record};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    /// A host-provided Web Storage object, normally window.localStorage.
    #[wasm_bindgen(typescript_type = "Storage")]
    pub type WebStorage;

    #[wasm_bindgen(method, catch, js_name = getItem)]
    fn get_item(this: &WebStorage, key: &str) -> Result<Option<String>, JsValue>;

    #[wasm_bindgen(method, catch, js_name = setItem)]
    fn set_item(this: &WebStorage, key: &str, value: &str) -> Result<(), JsValue>;
}

impl ProgressStore for WebStorage {
    type Error = JsValue;

    fn load(&self, book: BookId) -> Result<Option<ReadingPosition>, JsValue> {
        let value = self.get_item(&format!("rustle:progress:{book}"))?;
        Ok(value.as_deref().and_then(record::decode))
    }

    fn save(&mut self, book: BookId, position: ReadingPosition) -> Result<(), JsValue> {
        self.set_item(
            &format!("rustle:progress:{book}"),
            &record::encode(position),
        )
    }
}
