#![cfg(feature = "sdcard")]

#[path = "../firmware/src/diagnostic.rs"]
mod diagnostic;

#[test]
fn virtual_panel_replay() {
    let frame = sinopia_reader::Limits::embedded().frame(480, 800).unwrap();
    assert_eq!(frame.pixels().len(), 48_000);
    diagnostic::replay(frame, |_| {}, |_| Ok(())).unwrap();
}
