//! The single-window AppKit boundary. Only owned strings leave a native callback.
//! Reader state stays on the other side of the event loop.
#![cfg(target_os = "macos")]

pub mod accessibility;
pub mod review;
pub mod settings;
pub mod shaping;

use std::{
    ffi::{CStr, CString, c_char},
    marker::PhantomData,
    path::{Path, PathBuf},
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
    fn sinopia_reader_folder() -> bool;
    fn sinopia_pending_epub() -> bool;
    fn sinopia_export_notebook();
    fn sinopia_watch_folder() -> bool;
    fn sinopia_note_recent(path: *const c_char);
    fn sinopia_library_sources(recursive: bool, paths: *const *const c_char, count: usize);
    fn sinopia_alert(message: *const c_char, informational: bool);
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

/// Fluid windows use the native Go To sheet. Fixed profiles draw their own controls.
pub fn installed() -> bool {
    HANDLER.get().is_some()
}

/// Request a sheet only when AppKit has a main window. The result is
/// delivered through the normal event loop, separately from book opens.
pub fn choose_reader_folder() -> bool {
    // SAFETY: The native side checks the main thread before touching the window.
    unsafe { sinopia_reader_folder() }
}

/// Locate an existing pending upload without starting a reading session.
pub fn choose_pending_epub() -> bool {
    // SAFETY: AppKit verifies the main thread and owns the panel lifetime.
    unsafe { sinopia_pending_epub() }
}

/// Request the same picker from the shelf panel as from the Library menu.
pub fn choose_watch_folder() -> bool {
    // SAFETY: The native side checks the main thread before touching the window.
    unsafe { sinopia_watch_folder() }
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

    pub fn export_notebook(&self) {
        // SAFETY: the application token confines sheet presentation to the main thread.
        unsafe { sinopia_export_notebook() }
    }

    pub fn has_sample(&self) -> bool {
        // SAFETY: The token confines bundle access to the main thread.
        unsafe { sinopia_has_sample() }
    }

    pub fn choose(&self, index: u32) {
        // SAFETY: Main thread only, AppKit validates the index.
        unsafe { sinopia_choose(index) }
    }

    /// Called once after opening a book succeeds, never on picker selection.
    pub fn note_recent(&self, path: &Path) {
        if let Some(path) = path.to_str() {
            // SAFETY: The main-thread call copies the path before it returns.
            unsafe { sinopia_note_recent(string(path).as_ptr()) }
        }
    }

    /// The primary library cannot be removed from the watch list. Supply only
    /// the extra folders attached to the current library.
    pub fn library_sources(&self, recursive: bool, folders: &[PathBuf]) {
        let names: Vec<_> = folders
            .iter()
            .filter_map(|p| p.to_str().map(string))
            .collect();
        let paths: Vec<_> = names.iter().map(|s| s.as_ptr()).collect();
        // SAFETY: Both arrays live until the native menu has copied the strings.
        unsafe { sinopia_library_sources(recursive, paths.as_ptr(), paths.len()) }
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
        unsafe { sinopia_alert(string(message).as_ptr(), false) };
    }

    pub fn notice(&self, message: &str) {
        // SAFETY: As above, the message is copied synchronously.
        unsafe { sinopia_alert(string(message).as_ptr(), true) };
    }
}

/// Local, non-synchronizing Keychain items for the desktop KOReader login.
/// Each new login has a unique slot. A stale edit cannot recreate a deletion.
pub mod keychain {
    use std::ffi::{CString, c_char};

    unsafe extern "C" {
        fn sinopia_keychain_id(output: *mut u8) -> bool;
        fn sinopia_keychain_read(slot: *const c_char, output: *mut u8, length: *mut usize) -> bool;
        fn sinopia_keychain_save(
            slot: *const c_char,
            input: *const u8,
            length: usize,
            update: bool,
        ) -> bool;
        fn sinopia_keychain_delete(slot: *const c_char) -> bool;
    }

    pub fn new_id() -> Option<[u8; 16]> {
        let mut bytes = [0; 16];
        // SAFETY: the function writes exactly 16 bytes into our output buffer.
        unsafe { sinopia_keychain_id(bytes.as_mut_ptr()) }.then_some(bytes)
    }

    fn slot(value: &str) -> Option<CString> {
        value.is_ascii().then(|| CString::new(value).ok()).flatten()
    }

    pub fn read(id: &str, output: &mut [u8]) -> Option<usize> {
        let slot = slot(id)?;
        let mut length = output.len();
        // SAFETY: the synchronous call checks the supplied capacity before
        // copying data. No input or output pointer escapes the call.
        unsafe { sinopia_keychain_read(slot.as_ptr(), output.as_mut_ptr(), &mut length) }
            .then_some(length)
    }

    pub fn save(id: &str, input: &[u8], update: bool) -> bool {
        slot(id).is_some_and(|slot| {
            // SAFETY: both inputs are borrowed for one synchronous copy.
            unsafe { sinopia_keychain_save(slot.as_ptr(), input.as_ptr(), input.len(), update) }
        })
    }

    pub fn delete(id: &str) -> bool {
        slot(id).is_some_and(|slot| {
            // SAFETY: the C string remains valid through the call.
            unsafe { sinopia_keychain_delete(slot.as_ptr()) }
        })
    }
}
