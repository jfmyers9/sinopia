//! The host owns every decision. This sheet only displays the current
//! snapshot and sends the selected control back through the event loop.
use super::{Application, c_char, string};

unsafe extern "C" {
    fn sinopia_review(fields: *const *const c_char, options: u32, selected: usize) -> bool;
    fn sinopia_close_review();
    fn sinopia_request_recovery();
}

#[derive(Default)]
pub struct Review {
    pub title: String,
    pub detail: String,
    /// A single summary, or three side-by-side versions.
    pub text: [String; 3],
    /// Close, alternative, previous, next and primary action.
    pub buttons: [&'static str; 5],
    /// Enabled segments in saved, interrupted, exchanged, remove order.
    pub options: u32,
    pub selected: usize,
}

impl Application {
    pub fn review(&self, page: &Review) -> bool {
        let fields = [page.title.as_str(), page.detail.as_str()]
            .into_iter()
            .chain(page.text.iter().map(String::as_str))
            .chain(page.buttons)
            .map(|s| string(&s.replace('\0', "�")))
            .collect::<Vec<_>>();
        let ptrs: [*const c_char; 10] = std::array::from_fn(|i| fields[i].as_ptr());
        // SAFETY: AppKit copies the ten strings on the main thread before returning.
        unsafe { sinopia_review(ptrs.as_ptr(), page.options, page.selected) }
    }

    pub fn close_review(&self) {
        // SAFETY: Application is restricted to the main thread.
        unsafe { sinopia_close_review() }
    }
}

pub fn request_recovery() {
    // SAFETY: The native function checks main-thread and window availability.
    unsafe { sinopia_request_recovery() }
}
