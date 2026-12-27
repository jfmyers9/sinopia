//! Offline note previews and explicit jumps. Adapters own presentation and history.
use sinopia_core::{Frame, ReadingPosition, TextReader, controls::Command};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Stay,
    Close,
    Jump(ReadingPosition),
}
#[derive(Clone, Debug)]
pub struct Panel {
    _private: (),
}
impl Panel {
    pub fn at(_reader: &TextReader<'_>, _x: u16, _y: u16) -> Option<Self> {
        None
    }
    pub fn list(_reader: &TextReader<'_>) -> Self {
        Self { _private: () }
    }
    pub fn title(&self) -> &str {
        "Notes & links"
    }
    pub fn text(&self) -> &str {
        ""
    }
    pub fn items(&self) -> impl Iterator<Item = &str> {
        core::iter::empty()
    }
    pub fn selected(&self) -> usize {
        0
    }
    pub fn target(&self) -> Option<ReadingPosition> {
        None
    }
    pub fn choose(&mut self, _reader: &TextReader<'_>, _index: usize) -> Action {
        Action::Close
    }
    pub fn command(&mut self, _reader: &TextReader<'_>, _command: Command) -> Action {
        Action::Close
    }
    pub fn tap(&mut self, _reader: &TextReader<'_>, _x: u16, _y: u16) -> Action {
        Action::Close
    }
    pub fn draw(&mut self, _frame: &mut Frame, _font: &[u8], _size: u16) {}
}
