//! Local paging is independent of the feed's network pagination links.
//! Hosts choose the row count and supply the refreshed entry count.
extern crate alloc;

use super::catalog::{Error, valid_path};
use alloc::{string::String, vec::Vec};

#[derive(Clone, Copy)]
pub struct Page<const ROWS: usize> {
    pub start: usize,
    pub focus: usize,
    pub number: usize,
    pub pages: usize,
}

impl<const ROWS: usize> Page<ROWS> {
    pub fn new(count: usize, selected: usize) -> Self {
        assert!(ROWS > 0);
        let selected = selected.min(count.saturating_sub(1));
        Self {
            start: selected / ROWS * ROWS,
            focus: selected % ROWS,
            number: selected / ROWS + usize::from(count != 0),
            pages: count.div_ceil(ROWS),
        }
    }
    pub fn previous(self) -> Option<usize> {
        self.start.checked_sub(ROWS)
    }
    pub fn next(self) -> Option<usize> {
        (self.number < self.pages).then(|| self.start + ROWS)
    }
}

// Keep the root and eleven most recent BookOrbit feeds. No feed bodies,
// accounts or origins. At most 12 * MAX_PATH_BYTES plus the vector slots.
const DEPTH: usize = 12;

#[derive(Default)]
pub struct Trail(Vec<(String, usize)>);

fn copy_path(path: &str) -> Result<String, Error> {
    let mut saved = String::new();
    saved
        .try_reserve_exact(path.len())
        .map_err(|_| Error::Limit)?;
    saved.push_str(path);
    Ok(saved)
}

impl Trail {
    /// Record the row that opened the child before discarding the parent feed.
    pub fn enter(&mut self, path: &str, row: usize) -> Result<(), Error> {
        if !valid_path(path) {
            return Err(Error::InvalidPath);
        }
        let saved = copy_path(path)?;
        if self.0.is_empty() {
            self.0.try_reserve_exact(DEPTH).map_err(|_| Error::Limit)?;
        }
        if let Some((_, focus)) = self.0.last_mut() {
            *focus = row;
        }
        if self.0.len() == DEPTH {
            self.0.remove(1);
        }
        self.0.push((saved, 0));
        Ok(())
    }
    pub fn has_parent(&self) -> bool {
        self.0.len() > 1
    }
    /// Return the pinned-origin request target to reload, or exit at root.
    pub fn back(&mut self) -> Result<Option<String>, Error> {
        if !self.has_parent() {
            return Ok(None);
        }
        let path = copy_path(&self.0[self.0.len() - 2].0)?;
        self.0.pop();
        Ok(Some(path))
    }
    pub fn page<const ROWS: usize>(&self, count: usize) -> Page<ROWS> {
        Page::new(count, self.0.last().map_or(0, |v| v.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opds::catalog::{MAX_PATH_BYTES, ROOT};

    #[test]
    fn catalog_credentials_require_a_pair_and_unambiguous_username() {
        use crate::opds::valid_basic_credentials as valid;
        assert!(valid("reader", "one:two"));
        assert!(!valid("reader:name", "secret"));
        assert!(!valid("reader", ""));
        assert!(!valid("", "secret"));
        assert!(!valid("reader", "a\r\nb"));
        assert!(!valid("reader", &"a".repeat(2048)));
    }

    #[test]
    fn bounded_back_preserves_root_and_reconciles_changed_feeds() {
        let mut trail = Trail::default();
        trail.enter(ROOT, 0).unwrap();
        let path = alloc::format!("{ROOT}/{}", "a".repeat(MAX_PATH_BYTES - ROOT.len() - 1));
        for _ in 0..32 {
            trail.enter(&path, 13).unwrap();
        }
        assert_eq!(trail.0.len(), DEPTH);
        assert_eq!(trail.enter("/outside", 7), Err(Error::InvalidPath));
        for _ in 2..DEPTH {
            assert_eq!(trail.back().unwrap().as_ref(), Some(&path));
        }
        assert_eq!(trail.back().unwrap().as_deref(), Some(ROOT));
        let page = trail.page::<5>(15);
        assert_eq!(
            (page.start, page.focus, page.previous(), page.next()),
            (10, 3, Some(5), None)
        );
        let page = trail.page::<7>(8);
        assert_eq!((page.start, page.focus, page.pages), (7, 0, 2));
        let empty = trail.page::<7>(0);
        assert_eq!(
            (empty.number, empty.next(), empty.previous()),
            (0, None, None)
        );
        assert_eq!(trail.back().unwrap(), None);
    }
}
