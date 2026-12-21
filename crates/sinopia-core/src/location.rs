use crate::{Publication, ReadingPosition};
use alloc::string::String;

pub fn fraction(_book: &Publication<'_>, _position: ReadingPosition) -> Option<f64> {
    None
}
pub fn approximate(_book: &Publication<'_>, _fraction: f64) -> Option<ReadingPosition> {
    None
}
pub fn excerpt(
    _book: &Publication<'_>,
    _position: ReadingPosition,
    _max_chars: usize,
) -> Option<String> {
    None
}
