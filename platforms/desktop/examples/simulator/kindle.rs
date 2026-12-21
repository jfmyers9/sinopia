use super::*;

pub fn run(
    _device: Device,
    _root: &Path,
    _display: &mut impl Display<Error = io::Error>,
    _keys: impl Iterator<Item = Key>,
) -> io::Result<()> {
    Err(io::Error::other("Adapter pending integration"))
}
