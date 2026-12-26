//! One page of up to five 4,032-byte jackets, including cached misses.
use super::{Browser, Shelf};
use alloc::vec::Vec;
use sinopia_core::{Frame, PixelFormat};
use std::path::Path;

#[derive(Default)]
pub(super) struct Grid(Vec<Option<Frame>>);

impl Browser {
    pub(super) fn refresh_grid(&mut self) {
        if let (Some(grid), Some(shelf)) = (&mut self.grid, &self.shelf) {
            grid.load(shelf, crate::x4::daily::cover::thumbnail);
        }
    }
}

impl Grid {
    // Decode synchronously, never nested or at paint time. Release every
    // old image before calling the first decoder for the next page.
    #[inline(never)]
    pub(super) fn load(
        &mut self,
        shelf: &Shelf,
        mut thumbnail: impl FnMut(&Path) -> Option<Frame>,
    ) {
        self.0.clear();
        if self.0.try_reserve_exact(shelf.books().len()).is_err() {
            return;
        }
        for book in shelf.books() {
            let cover = book
                .id
                .and_then(|_| thumbnail(&book.locations[0]))
                .filter(|f| (f.width(), f.height(), f.format()) == (144, 224, PixelFormat::Mono1));
            self.0.push(cover);
        }
    }

    pub(super) fn get(&self, i: usize) -> Option<&Frame> {
        self.0.get(i).and_then(Option::as_ref)
    }
}
