use sinopia_core::dictionary::LookupError;
use std::path::Path;

pub(super) struct Lexicon;
impl Lexicon {
    pub(super) fn new(_root: Option<&Path>) -> Self {
        Self
    }
    pub(super) fn step(&mut self) -> Result<bool, &'static str> {
        Err("No dictionary installed.")
    }
    pub(super) fn cancel(&mut self) {}
    pub(super) fn lookup(&self, _word: &str) -> Result<Option<String>, LookupError> {
        Ok(None)
    }
}
