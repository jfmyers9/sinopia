//! Borrow the existing, ordered records. Keep filtered row numbers distinct
//! from store indices, including when the two kinds have the same anchor.
use super::{Mark, mark, page_excerpt};
use sinopia_core::{ReadingPosition, TextReader, selection::Selection};

impl AsRef<Mark> for Mark {
    fn as_ref(&self) -> &Mark {
        self
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Bookmarks,
    Highlights,
}

impl Filter {
    pub const TABS: [Self; 3] = [Self::All, Self::Bookmarks, Self::Highlights];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Bookmarks => "Bookmarks",
            Self::Highlights => "Highlights",
        }
    }

    pub fn empty(self) -> &'static str {
        match self {
            Self::All => "No saved passages",
            Self::Bookmarks => "No bookmarks",
            Self::Highlights => "No highlights",
        }
    }

    pub fn rows<T: AsRef<Mark>>(self, items: &[T]) -> impl Iterator<Item = (usize, &T)> {
        items
            .iter()
            .enumerate()
            .filter(move |(_, item)| match self {
                Self::All => true,
                Self::Bookmarks => item.as_ref().end.is_none(),
                Self::Highlights => item.as_ref().end.is_some(),
            })
    }

    pub fn page<T: AsRef<Mark>>(
        self,
        items: &[T],
        page: usize,
        size: usize,
    ) -> impl Iterator<Item = (usize, &T)> {
        self.rows(items).skip(page.saturating_mul(size)).take(size)
    }

    pub fn counts<T: AsRef<Mark>>(items: &[T]) -> [usize; 3] {
        let bookmarks = Self::Bookmarks.rows(items).count();
        [items.len(), bookmarks, items.len() - bookmarks]
    }
}

pub fn bookmark<T: AsRef<Mark>>(items: &[T], anchor: ReadingPosition) -> Option<usize> {
    Filter::Bookmarks
        .rows(items)
        .find(|(_, item)| item.as_ref().start == anchor)
        .map(|(index, _)| index)
}

/// Convert both endpoints together. An invalid end must never turn a draft
/// highlight into a bookmark.
pub fn highlight(reader: &TextReader<'_>, selection: &Selection) -> Option<Mark> {
    if !selection.anchored() {
        return None;
    }
    let mut start = reader.position();
    let range = selection.range();
    let end = start.byte_offset.checked_add(range.end as u64)?;
    start.byte_offset = start.byte_offset.checked_add(range.start as u64)?;
    mark(reader, start, Some(end))
}

impl Mark {
    pub fn kind(&self) -> &'static str {
        if self.end.is_some() {
            "Highlight"
        } else {
            "Bookmark"
        }
    }

    pub fn chapter_label(&self, reader: &TextReader<'_>) -> String {
        let Some(index) = self.start.chapter else {
            return "Text".into();
        };
        match reader
            .chapter_label(index as usize)
            .filter(|s| !s.trim().is_empty())
        {
            Some(label) => page_excerpt(label),
            None => format!("Chapter {}", u64::from(index) + 1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_preserve_store_indices_across_pages_and_equal_anchors() {
        let marks: Vec<_> = (0..super::super::MAX_MARKS)
            .map(|i| Mark {
                start: ReadingPosition {
                    chapter: Some(1),
                    byte_offset: (i / 2) as u64,
                },
                end: (i % 2 == 1).then_some(i as u64 + 1),
                excerpt: String::new(),
            })
            .collect();
        assert_eq!(Filter::counts(&marks), [32, 16, 16]);
        assert_eq!(bookmark(&marks, marks[15].start), Some(14));
        for size in [4, 6, 10] {
            let mut rows = Filter::Highlights.page(&marks, 1, size);
            let (i, row) = rows.next().unwrap();
            assert_eq!(i, 2 * size + 1);
            assert!(std::ptr::eq(row, &marks[i]));
            assert_eq!(rows.count() + 1, size.min(16 - size));
        }
        assert_eq!(Filter::Bookmarks.page(&marks, 4, 4).count(), 0);
    }
}
