use super::{BookId, ProgressStore, ReadingPosition, record};
use wasm_bindgen::prelude::*;

const PROGRESS_PREFIX: &str = "sinopia:progress:";
const PREVIOUS_PROGRESS_PREFIX: &str = "rustle:progress:";

#[wasm_bindgen]
extern "C" {
    /// A host-provided Web Storage object, normally window.localStorage.
    #[wasm_bindgen(typescript_type = "Storage")]
    pub type WebStorage;

    #[wasm_bindgen(method, getter, catch)]
    fn length(this: &WebStorage) -> Result<u32, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn key(this: &WebStorage, i: u32) -> Result<Option<String>, JsValue>;

    #[wasm_bindgen(method, catch, js_name = getItem)]
    fn get_item(this: &WebStorage, key: &str) -> Result<Option<String>, JsValue>;

    #[wasm_bindgen(method, catch, js_name = setItem)]
    fn set_item(this: &WebStorage, key: &str, value: &str) -> Result<(), JsValue>;
}

impl ProgressStore for WebStorage {
    type Error = JsValue;

    fn has_legacy_epub(&self) -> Result<bool, JsValue> {
        for i in 0..self.length()? {
            if let Some(key) = self.key(i)?
                && (key.starts_with(PROGRESS_PREFIX) || key.starts_with(PREVIOUS_PROGRESS_PREFIX))
                && self.get_item(&key)?.as_deref().is_some_and(record::legacy)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn load(&self, book: BookId) -> Result<Option<ReadingPosition>, JsValue> {
        for prefix in [PROGRESS_PREFIX, PREVIOUS_PROGRESS_PREFIX] {
            let value = self.get_item(&format!("{prefix}{book}"))?;
            if let Some(position) = value.as_deref().and_then(record::decode) {
                return Ok(Some(position));
            }
        }
        Ok(None)
    }

    fn save(&mut self, book: BookId, position: ReadingPosition) -> Result<(), JsValue> {
        self.set_item(
            &format!("{PROGRESS_PREFIX}{book}"),
            &record::encode(position),
        )
    }
}

// The host supplies a synchronous byte store. It chooses whether to
// persist the records or keep them only in the current tab.
#[wasm_bindgen]
extern "C" {
    pub type WebCache;

    #[wasm_bindgen(method, catch)]
    fn read(this: &WebCache, slot: u32) -> Result<Option<Vec<u8>>, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn write(this: &WebCache, slot: u32, bytes: &[u8]) -> Result<(), JsValue>;
}

impl sinopia_core::ReaderCache for WebCache {
    fn load(&self, key: sinopia_core::CacheKey) -> Option<Vec<u8>> {
        self.read(key.slot(256, 16)).ok().flatten()
    }

    fn store(&self, key: sinopia_core::CacheKey, bytes: &[u8]) {
        let _ = self.write(key.slot(256, 16), bytes);
    }
}
