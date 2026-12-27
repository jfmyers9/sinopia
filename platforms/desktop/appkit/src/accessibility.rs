//! Owned AppKit accessibility snapshots of the last presented page.
//! Mutations return through the normal window event loop.
use std::{ffi::c_char, ops::Range};

/// A field's label comes from its item. Its selection is a UTF-8 byte range.
/// Input reports keyboard edits. Field additionally accepts selection and
/// replacement requests from assistive technology.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Role {
    #[default]
    Text,
    Button,
    Input {
        value: String,
        selection: Range<usize>,
    },
    Field {
        value: String,
        selection: Range<usize>,
    },
}

#[repr(C)]
struct Item {
    text: *const u8,
    len: usize,
    rect: [f64; 4],
    kind: usize,
    value: *const u8,
    bytes: usize,
    start: usize,
    length: usize,
}

unsafe extern "C" {
    fn sinopia_accessibility(
        context: *const c_char,
        heading: *const c_char,
        items: *const Item,
        count: usize,
        selected: usize,
    );
}

// Keep only one presented page, even if a caller accidentally supplies a
// chapter or the full library. Clearing the old page is safer than truncating.
fn page_items(
    heading: &str,
    items: &[String],
    frames: &[[f64; 4]],
    roles: &[Role],
    shelf: bool,
) -> Option<Vec<Item>> {
    if items.len() > 1024 || roles.len() > items.len() {
        return None;
    }
    let mut budget = (1usize << 20).checked_sub(heading.len())?;
    let mut rows = Vec::new();
    rows.try_reserve_exact(items.len()).ok()?;
    for (i, text) in items.iter().enumerate() {
        budget = budget.checked_sub(text.len())?;
        let role = roles
            .get(i)
            .unwrap_or(if shelf { &Role::Button } else { &Role::Text });
        let (kind, value, start, length) = match role {
            Role::Text => (0, "", 0, 0),
            Role::Button => (1, "", 0, 0),
            Role::Input { value, selection } | Role::Field { value, selection } => {
                budget = budget.checked_sub(value.len())?;
                let start = value.get(..selection.start)?.encode_utf16().count();
                let length = value.get(selection.clone())?.encode_utf16().count();
                let kind = if matches!(role, Role::Field { .. }) {
                    3
                } else {
                    2
                };
                (kind, value.as_str(), start, length)
            }
        };
        rows.push(Item {
            text: text.as_ptr(),
            len: text.len(),
            rect: frames.get(i).copied().unwrap_or_default(),
            kind,
            value: value.as_ptr(),
            bytes: value.len(),
            start,
            length,
        });
    }
    Some(rows)
}

/// Rectangles are top-left x, y, width, height fractions of the page.
/// `selected` is page-relative. Use usize::MAX for no selection. An empty
/// context clears the canvas, leaving native controls accessible.
pub fn update(
    context: &str,
    heading: &str,
    items: &[String],
    selected: usize,
    frames: &[[f64; 4]],
    roles: &[Role],
) {
    let (context, title, rows) = if !context.is_empty()
        && context.len() <= 128
        && let Some(rows) = page_items(heading, items, frames, roles, context == "shelf")
    {
        (super::string(context), super::string(heading), rows)
    } else {
        (super::string(""), super::string(""), Vec::new())
    };
    // SAFETY: AppKit checks the thread and copies strings and coordinates
    // synchronously. All borrowed inputs remain alive through this call.
    unsafe {
        sinopia_accessibility(
            context.as_ptr(),
            title.as_ptr(),
            rows.as_ptr(),
            rows.len(),
            selected,
        );
    }
}

/// The original shelf and reader snapshots use implicit book and text roles.
pub fn update_with_frames(
    context: &str,
    heading: &str,
    items: &[String],
    selected: usize,
    frames: &[[f64; 4]],
) {
    update(context, heading, items, selected, frames, &[]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_budget_counts_bytes_and_rejects_partial_pages() {
        let labels = vec!["月".to_owned(), "Book".to_owned()];
        let rows = page_items("Heading", &labels, &[[0.0, 0.0, 0.5, 0.1]], &[], true).unwrap();
        assert_eq!(rows[0].len, 3);
        assert_eq!(rows[0].kind, 1);
        assert_eq!(rows[1].rect, [0.0; 4]);
        assert!(page_items("a", &["x".repeat(1 << 20)], &[], &[], false).is_none());
        assert!(page_items("", &vec![String::new(); 1025], &[], &[], false).is_none());
        let role = Role::Input {
            value: "x".repeat(1 << 20),
            selection: 0..0,
        };
        assert!(page_items("", &labels, &[], &[role], false).is_none());
    }

    #[test]
    fn field_offsets_are_utf16_and_invalid_byte_ranges_clear_the_page() {
        let labels = ["Note".to_owned(), "Save".to_owned()];
        let field = |selection| Role::Field {
            value: "月🌒 day".into(),
            selection,
        };
        let roles = [field(3..7), Role::Button];
        let rows = page_items("Editor", &labels, &[], &roles, false).unwrap();
        assert_eq!((rows[0].kind, rows[0].start, rows[0].length), (3, 1, 2));
        assert_eq!(rows[1].kind, 1);
        assert!(page_items("", &labels, &[], &[field(3..6)], false).is_none());
        assert!(page_items("", &labels, &[], &[field(0..usize::MAX)], false).is_none());
    }
}
