// Fail closed until the card backend is linked.
use super::*;
pub(super) fn append(_: &Path, _: &[Record]) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
pub(super) fn load(_: &Path) -> io::Result<Vec<Record>> {
    Err(io::ErrorKind::Unsupported.into())
}
pub(super) fn clear(_: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
