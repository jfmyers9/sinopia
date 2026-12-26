//! The single-window AppKit boundary. Only owned strings leave a native callback.
//! Reader state stays on the other side of the event loop.
#![cfg(target_os = "macos")]

use std::{
    ffi::{CStr, CString, c_char},
    marker::PhantomData,
    rc::Rc,
    sync::OnceLock,
};

type Handler = Box<dyn Fn(String, String) + Send + Sync>;
static HANDLER: OnceLock<Handler> = OnceLock::new();

unsafe extern "C" {
    fn sinopia_install(handler: extern "C" fn(*const c_char, *const c_char), network: bool)
    -> bool;
    fn sinopia_update(
        context: *const c_char,
        options: *const c_char,
        detail: *const c_char,
        progress: i32,
        paper: u32,
        ink: u32,
    );
    fn sinopia_has_sample() -> bool;
    fn sinopia_choose(index: u32);
    fn sinopia_error(message: *const c_char);
}

extern "C" fn notify(action: *const c_char, value: *const c_char) {
    if !action.is_null()
        && !value.is_null()
        && let Some(handler) = HANDLER.get()
    {
        // SAFETY: AppKit.m sends nonnull NSString.UTF8String values synchronously.
        // Copy both before returning to the caller's autorelease pool.
        let copy = |p| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        handler(copy(action), copy(value));
    }
}

fn string(text: &str) -> CString {
    CString::new(text).unwrap_or_default()
}

/// Main-thread token. Cannot be moved to another thread or created twice.
pub struct Application(PhantomData<Rc<()>>);

impl Application {
    pub fn install(
        network: bool,
        handler: impl Fn(String, String) + Send + Sync + 'static,
    ) -> Option<Self> {
        HANDLER.set(Box::new(handler)).ok()?;
        // SAFETY: The callback and handler live for the process lifetime.
        // Installation checks the main thread before accessing NSApplication.
        unsafe { sinopia_install(notify, network) }.then_some(Self(PhantomData))
    }

    pub fn has_sample(&self) -> bool {
        // SAFETY: The token confines bundle access to the main thread.
        unsafe { sinopia_has_sample() }
    }

    pub fn choose(&self, index: u32) {
        // SAFETY: Main thread only, AppKit validates the index.
        unsafe { sinopia_choose(index) }
    }

    pub fn update(
        &self,
        context: &str,
        options: &str,
        detail: &str,
        progress: Option<u16>,
        paper: u32,
        ink: u32,
    ) {
        // SAFETY: All inputs live through this synchronous call. The Objective-C
        // implementation copies each string and retains no borrowed pointers.
        unsafe {
            sinopia_update(
                string(context).as_ptr(),
                string(options).as_ptr(),
                string(detail).as_ptr(),
                progress.map_or(-1, i32::from),
                paper,
                ink,
            );
        }
    }

    pub fn error(&self, message: &str) {
        // SAFETY: As above, the message is copied synchronously.
        unsafe { sinopia_error(string(message).as_ptr()) };
    }
}
