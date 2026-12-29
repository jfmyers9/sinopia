//! In-memory, local StarDict import. The browser controls file reads and
//! scheduling. Freeing the import drops all buffers and pending validation.
use sinopia_core::dictionary::{LookupError, StarDict, StarDictOpen};
use sinopia_storage::MemoryReader;
use wasm_bindgen::prelude::*;

const BATCH: usize = 1024;
const MAX_INDEX: usize = 8 * 1024 * 1024;
const OPEN_HEAP: usize = 64 * 1024;

#[wasm_bindgen]
pub struct DictionaryImport {
    metadata: Vec<u8>,
    index: Vec<u8>,
    data: Vec<u8>,
    synonyms: Vec<u8>,
    index_len: usize,
    data_len: usize,
    synonym_len: usize,
    validation: Option<StarDictOpen<MemoryReader, MemoryReader>>,
}

#[wasm_bindgen]
impl DictionaryImport {
    #[wasm_bindgen(constructor)]
    pub fn new(
        metadata: Vec<u8>,
        index_len: usize,
        data_len: usize,
        synonym_len: Option<usize>,
    ) -> Result<Self, JsError> {
        let synonym_len = synonym_len.unwrap_or(0);
        if metadata.is_empty() || index_len == 0 || data_len == 0 {
            return Err(LookupError::Metadata.into());
        }
        if metadata.len() > 8192
            || index_len > MAX_INDEX
            || synonym_len > MAX_INDEX
            || data_len > 32 * 1024 * 1024
        {
            return Err(LookupError::Limit.into());
        }
        let reserve = |len| -> Result<Vec<u8>, LookupError> {
            let mut buffer = Vec::new();
            buffer
                .try_reserve_exact(len)
                .map_err(|_| LookupError::Limit)?;
            Ok(buffer)
        };
        Ok(Self {
            metadata,
            index: reserve(index_len)?,
            data: reserve(data_len)?,
            synonyms: reserve(synonym_len)?,
            index_len,
            data_len,
            synonym_len,
            validation: None,
        })
    }

    /// Append .idx, .dict or .dict.dz, then optional .syn. Each chunk belongs
    /// to one file. Keep compressed data intact for random access on lookup.
    pub fn append(&mut self, chunk: &[u8]) -> Result<(), JsError> {
        let (target, limit) = if self.index.len() < self.index_len {
            (&mut self.index, self.index_len)
        } else if self.data.len() < self.data_len {
            (&mut self.data, self.data_len)
        } else {
            (&mut self.synonyms, self.synonym_len)
        };
        if self.metadata.is_empty() || chunk.len() > limit - target.len() {
            return Err(LookupError::Io.into());
        }
        target.extend_from_slice(chunk);
        Ok(())
    }

    /// Yield undefined while there are unvalidated records. Never call the
    /// core's synchronous finish until the last batch has succeeded.
    pub fn step(&mut self) -> Result<Option<WebDictionary>, JsError> {
        if self.validation.is_none() {
            if self.index.len() != self.index_len
                || self.data.len() != self.data_len
                || self.synonyms.len() != self.synonym_len
            {
                return Err(LookupError::Io.into());
            }
            let mut job = StarDict::begin_open_with_metadata(
                std::mem::take(&mut self.metadata),
                MemoryReader(std::mem::take(&mut self.index)),
                MemoryReader(std::mem::take(&mut self.data)),
                OPEN_HEAP,
            )?;
            if self.synonym_len > 0 {
                job = job.with_synonyms(MemoryReader(std::mem::take(&mut self.synonyms)))?;
            }
            self.validation = Some(job);
        }
        let job = self.validation.as_mut().unwrap();
        if !job.step(BATCH)? {
            return Ok(None);
        }
        Ok(Some(WebDictionary(
            self.validation.take().unwrap().finish()?,
        )))
    }
}

#[wasm_bindgen]
pub struct WebDictionary(StarDict<MemoryReader, MemoryReader>);

#[wasm_bindgen]
impl WebDictionary {
    pub fn lookup(&self, word: &str) -> Result<Option<String>, JsError> {
        Ok(self.0.lookup(word)?)
    }
}
