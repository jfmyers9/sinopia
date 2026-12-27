//! Synchronous font cascade and shaping, including headless page exports.
//! No AppKit application or window is required.
unsafe extern "C" {
    fn sinopia_shape(
        bytes: *const u8,
        len: usize,
        width: usize,
        height: usize,
        bold: bool,
        italic: bool,
        mask: *mut u8,
        carets: *mut f32,
        count: usize,
    ) -> bool;
}

/// Return one caret per UTF-16 boundary and, on demand, a row-major
/// grayscale ink mask. Native code borrows both slices only for this call.
pub fn shape(
    text: &str,
    (width, height): (usize, usize),
    (bold, italic): (bool, bool),
    mask: &mut [u8],
    carets: &mut [f32],
) -> bool {
    if text.is_empty()
        || text.len() > 512
        || width == 0
        || height == 0
        || width
            .checked_mul(height)
            .is_none_or(|size| size > 1024 * 1024 || (!mask.is_empty() && size != mask.len()))
        || text.encode_utf16().count() + 1 != carets.len()
    {
        return false;
    }
    let pixels = if mask.is_empty() {
        std::ptr::null_mut()
    } else {
        mask.as_mut_ptr()
    };
    // SAFETY: Dimensions and UTF-16 count are checked above. All pointers
    // refer to distinct, live slices. A null mask requests caret data only.
    unsafe {
        sinopia_shape(
            text.as_ptr(),
            text.len(),
            width,
            height,
            bold,
            italic,
            pixels,
            carets.as_mut_ptr(),
            carets.len(),
        )
    }
}
