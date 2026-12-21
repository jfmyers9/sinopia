use super::*;

pub fn open(
    _device: Device,
    _root: std::path::PathBuf,
    _delay: std::time::Duration,
) -> io::Result<()> {
    Err(io::Error::other("Window pending integration"))
}
