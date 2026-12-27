//! Only the main-thread application token may update the settings sheet.
use super::{Application, c_char, string};
use std::{ffi::CString, io, os::unix::ffi::OsStrExt, path::Path};

unsafe extern "C" {
    fn sinopia_resource_list(
        dictionary: bool,
        names: *const *const c_char,
        tokens: *const *const c_char,
        count: usize,
        enabled: usize,
    );
    fn sinopia_settings_ready(reopen: bool, message: *const c_char);
    fn sinopia_exchange_directories(a: *const c_char, b: *const c_char) -> i32;
}

/// Called on the settings worker. Only the Darwin filesystem primitive
/// runs here, and a failed exchange leaves the existing set in place.
pub fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    let a = CString::new(a.as_os_str().as_bytes())?;
    let b = CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: Both arguments are NUL terminated and live for the call.
    if unsafe { sinopia_exchange_directories(a.as_ptr(), b.as_ptr()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

impl Application {
    pub fn resource_list(
        &self,
        dictionary: bool,
        enabled: &[String],
        disabled: &[String],
        tokens: &[String],
    ) {
        let names: Vec<_> = enabled.iter().chain(disabled).map(|s| string(s)).collect();
        let tokens: Vec<_> = tokens.iter().map(|s| string(s)).collect();
        let raw: Vec<_> = names.iter().map(|s| s.as_ptr()).collect();
        let ids: Vec<_> = tokens.iter().map(|s| s.as_ptr()).collect();
        assert_eq!(ids.len(), raw.len());
        // SAFETY: The main-thread call copies both arrays before returning.
        unsafe {
            sinopia_resource_list(
                dictionary,
                raw.as_ptr(),
                ids.as_ptr(),
                raw.len(),
                enabled.len(),
            )
        }
    }

    pub fn settings_ready(&self, reopen: bool, message: &str) {
        // SAFETY: The sheet copies the message before returning.
        unsafe { sinopia_settings_ready(reopen, string(message).as_ptr()) }
    }
}
