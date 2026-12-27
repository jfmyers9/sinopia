//! Only the main-thread application token may update the settings sheet.
use super::{Application, c_char, string};
unsafe extern "C" {
    fn sinopia_resource_list(
        dictionary: bool,
        names: *const *const c_char,
        count: usize,
        enabled: usize,
    );
    fn sinopia_settings_ready(reopen: bool, message: *const c_char);
}

impl Application {
    pub fn resource_list(&self, dictionary: bool, enabled: &[String], disabled: &[String]) {
        let names: Vec<_> = enabled.iter().chain(disabled).map(|s| string(s)).collect();
        let raw: Vec<_> = names.iter().map(|s| s.as_ptr()).collect();
        // SAFETY: The main-thread call copies names while both vectors live.
        unsafe { sinopia_resource_list(dictionary, raw.as_ptr(), raw.len(), enabled.len()) }
    }

    pub fn settings_ready(&self, reopen: bool, message: &str) {
        // SAFETY: The sheet copies the message before returning.
        unsafe { sinopia_settings_ready(reopen, string(message).as_ptr()) }
    }
}
