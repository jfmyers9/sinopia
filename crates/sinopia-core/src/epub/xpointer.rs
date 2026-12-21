use crate::ReadingPosition;
use alloc::string::String;

pub fn resolve(_epub: &[u8], _pointer: &str) -> Option<ReadingPosition> {
    None
}
pub fn encode(_epub: &[u8], _position: ReadingPosition) -> Option<String> {
    None
}
