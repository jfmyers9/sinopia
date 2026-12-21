use super::*;

pub fn prepare(_root: &Path, _book: Option<&Path>) -> io::Result<()> {
    Err(io::Error::other("Virtual card pending integration"))
}
