//! Owned AppKit accessibility snapshots of the last presented page.
//! Book actions carry only visible row numbers back through the event loop.
use std::ffi::c_char;

#[repr(C)]
struct Item {
    text: *const u8,
    len: usize,
    rect: [f64; 4],
}

unsafe extern "C" {
    fn sinopia_accessibility(
        mode: u32,
        heading: *const c_char,
        items: *const Item,
        count: usize,
        selected: usize,
    );
}

// Keep only one presented page, even if a caller accidentally supplies a
// chapter or the full library. Clearing the old page is safer than truncating.
fn page_items(heading: &str, items: &[String], frames: &[[f64; 4]]) -> Option<Vec<Item>> {
    if items.len() > 1024 {
        return None;
    }
    let mut budget = (1usize << 20).checked_sub(heading.len())?;
    let mut rows = Vec::new();
    rows.try_reserve_exact(items.len()).ok()?;
    for (i, text) in items.iter().enumerate() {
        budget = budget.checked_sub(text.len())?;
        rows.push(Item {
            text: text.as_ptr(),
            len: text.len(),
            rect: frames.get(i).copied().unwrap_or_default(),
        });
    }
    Some(rows)
}

/// Use "shelf" for book buttons and "reader" for paragraphs. All other
/// contexts clear the canvas, leaving the native controls accessible.
/// Rectangles are top-left x, y, width, height fractions of the page.
/// `selected` is page-relative. Use usize::MAX for no selection.
pub fn update_with_frames(
    context: &str,
    heading: &str,
    items: &[String],
    selected: usize,
    frames: &[[f64; 4]],
) {
    let mode = match context {
        "shelf" => 1,
        "reader" => 2,
        _ => 0,
    };
    let (mode, title, rows) = if mode != 0
        && let Some(rows) = page_items(heading, items, frames)
    {
        (mode, super::string(heading), rows)
    } else {
        (0, super::string(""), Vec::new())
    };
    // SAFETY: AppKit checks the thread and copies UTF-8 and coordinates
    // synchronously. All borrowed inputs remain alive through this call.
    unsafe {
        sinopia_accessibility(mode, title.as_ptr(), rows.as_ptr(), rows.len(), selected);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_budget_counts_bytes_and_rejects_partial_pages() {
        let labels = vec!["月".to_owned(), "Book".to_owned()];
        let rows = page_items("Heading", &labels, &[[0.0, 0.0, 0.5, 0.1]]).unwrap();
        assert_eq!(rows[0].len, 3);
        assert_eq!(rows[1].rect, [0.0; 4]);
        assert!(page_items("a", &["x".repeat(1 << 20)], &[]).is_none());
        assert!(page_items("", &vec![String::new(); 1025], &[]).is_none());
    }
}
