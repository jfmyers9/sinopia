use sinopia::networking::Cancellation;
use std::path::Path;

pub struct Account<'a> {
    pub origin: &'a str,
    pub user: &'a str,
    pub password: &'a str,
    pub device: &'a str,
}
pub struct Session;
pub fn open(
    _account: &Account<'_>,
    _epub: &Path,
    _state: &Path,
    _fat: bool,
    _cancel: Cancellation,
) -> Result<(Session, String), String> {
    Err("Sync unavailable".into())
}
pub fn close(
    _session: Session,
    _account: &Account<'_>,
    _cancel: Cancellation,
) -> Result<String, String> {
    Err("Sync unavailable".into())
}
