use core::{num::NonZeroUsize, ops::Range};
use sinopia_core::Input;

/// Focus in a host-ordered list of known length, including a virtual list.
/// All operations take constant space and time. Only the host fetches rows,
/// and it can limit that work to [`Self::visible`].
///
/// Indices are zero-based. Page labels are one-based, with one empty page
/// and no selected row when there are no results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PagedSelection {
    len: usize,
    index: usize,
    page_size: NonZeroUsize,
}

impl PagedSelection {
    /// Start at the first row, if any. A host can start with zero results
    /// and extend the list after each batch of a scan.
    pub const fn new(len: usize, page_size: NonZeroUsize) -> Self {
        Self {
            len,
            index: 0,
            page_size,
        }
    }

    /// Keep the current index as rows arrive or disappear. Shrinking past
    /// the selection clamps to the last remaining row.
    pub fn resize(&mut self, len: usize) {
        self.restore(len, self.index);
    }

    /// After a reorder or filter, supply the new length and the index that
    /// the host resolved by identity, or its preferred fallback index.
    pub fn restore(&mut self, len: usize, index: usize) {
        self.len = len;
        self.index = index.min(len.saturating_sub(1));
    }

    pub fn selected(&self) -> Option<usize> {
        (self.len != 0).then_some(self.index)
    }

    /// Row relative to the start of the visible page.
    pub fn focus_in_page(&self) -> Option<usize> {
        self.selected().map(|index| index % self.page_size)
    }

    pub fn visible(&self) -> Range<usize> {
        let size = self.page_size.get();
        let start = self.index - self.index % size;
        start..start.saturating_add(size).min(self.len)
    }

    pub fn page_number(&self) -> usize {
        self.index / self.page_size + 1
    }

    pub fn page_count(&self) -> usize {
        self.len.div_ceil(self.page_size.get()).max(1)
    }

    /// Move one row without wrapping. Returns whether the selection changed.
    pub fn step(&mut self, input: Input) -> bool {
        self.move_by(input, 1)
    }

    /// Move by a page of rows, clamping at either end of the list.
    /// Returns whether the selection changed.
    pub fn turn_page(&mut self, input: Input) -> bool {
        self.move_by(input, self.page_size.get())
    }

    fn move_by(&mut self, input: Input, count: usize) -> bool {
        let previous = self.index;
        let target = match input {
            Input::Previous => previous.saturating_sub(count),
            Input::Next => previous.saturating_add(count),
        };
        self.restore(self.len, target);
        self.index != previous
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Input::{Next, Previous};

    const FIVE: NonZeroUsize = NonZeroUsize::new(5).unwrap();

    #[test]
    fn empty_growth_shrink_and_restored_focus() {
        let mut list = PagedSelection::new(0, FIVE);
        assert_eq!(list.visible(), 0..0);
        assert_eq!(list.selected(), None);
        assert_eq!(list.focus_in_page(), None);
        assert_eq!((list.page_number(), list.page_count()), (1, 1));
        assert!(!list.step(Next));
        assert!(!list.turn_page(Previous));

        list.resize(18);
        assert_eq!(list.selected(), Some(0));
        list.restore(18, 12);
        list.resize(30);
        assert_eq!(list.visible(), 10..15);
        assert_eq!(list.focus_in_page(), Some(2));
        list.resize(7);
        assert_eq!(list.selected(), Some(6));
        assert_eq!(list.visible(), 5..7);
        list.resize(0);
        assert_eq!(list.selected(), None);
        list.restore(18, 12);
        assert_eq!(list.selected(), Some(12));
        list.restore(3, usize::MAX);
        assert_eq!(list.selected(), Some(2));
    }

    #[test]
    fn page_steps_preserve_row_offset_until_clamped() {
        let mut list = PagedSelection::new(12, FIVE);
        assert!(!list.step(Previous));
        for _ in 0..3 {
            assert!(list.step(Next));
        }
        assert!(list.turn_page(Next));
        assert_eq!(list.selected(), Some(8));
        assert_eq!(list.focus_in_page(), Some(3));
        assert!(list.turn_page(Next));
        assert_eq!(list.selected(), Some(11));
        assert_eq!(list.visible(), 10..12);
        assert_eq!((list.page_number(), list.page_count()), (3, 3));
        assert!(!list.step(Next));
        assert!(!list.turn_page(Next));
        assert!(list.turn_page(Previous));
        assert_eq!(list.selected(), Some(6));
        assert!(list.step(Previous));
        assert!(list.step(Previous));
        assert_eq!(list.visible(), 0..5);
        assert!(list.turn_page(Previous));
        assert_eq!(list.selected(), Some(0));
    }

    #[test]
    fn virtual_lengths_bound_every_range_even_at_usize_max() {
        let max = usize::MAX;
        for size in [1, 2, 5, 7, max / 2 + 1, max] {
            let mut list = PagedSelection::new(0, NonZeroUsize::new(size).unwrap());
            for len in [1, 5, 6, 1_000_000_000, max - 1, max] {
                for target in [0, len / 2, len - 1, max] {
                    list.restore(len, target);
                    for input in [Next, Next, Previous, Previous, Next] {
                        let range = list.visible();
                        assert!(range.end <= len);
                        assert!(range.len() <= size);
                        assert_eq!(range.start % size, 0);
                        assert!(range.contains(&list.selected().unwrap()));
                        assert_eq!(
                            range.start + list.focus_in_page().unwrap(),
                            list.selected().unwrap()
                        );
                        assert!(list.page_number() <= list.page_count());
                        list.turn_page(input);
                    }
                }
            }
        }
        let mut list = PagedSelection::new(max, NonZeroUsize::MIN);
        list.restore(max, max - 1);
        assert_eq!((list.page_number(), list.page_count()), (max, max));
        assert!(!list.turn_page(Next));
        assert_eq!(list.visible(), max - 1..max);
    }
}
