//! Resolve one shelf row before the first display acknowledgement.
use super::{Host, Library, SHELF};
use alloc::rc::Rc;
use sinopia_core::{
    EpubError, Frame, ProgressStore, Publication, ReadingPosition,
    controls::{ReaderScreen, type_draft::TypeDraft},
};
use sinopia_device::typography::{self, Fonts};
use sinopia_reader::{
    Limits,
    app::{Intent, Route, Selection, navigate},
};
use sinopia_storage::FileReader;
use std::{fs::File, io, path::Path};

pub(super) struct Startup<'a> {
    pub fonts: Fonts<'a>,
    pub default_size: u16,
    pub limits: &'a Limits,
}

impl Startup<'_> {
    pub fn selected(
        &self,
        library: &Library,
        frame: &Frame,
        exact: Option<&Path>,
    ) -> io::Result<Option<(ReaderScreen<'_>, std::path::PathBuf)>> {
        let row = library.shelf.selected();
        let id = row.and_then(|book| book.id);
        let selection = if id.is_some() {
            Selection::Book
        } else {
            Selection::Unavailable
        };
        let (Route::Open, Some(row), Some(id)) =
            (navigate(SHELF, Intent::Open(selection)), row, id)
        else {
            return Ok(None);
        };
        // ZIP metadata can still match when the chapter payload is damaged.
        // Try one copy at a time, and never substitute a different direct path.
        let mut copies = row.locations.iter().filter_map(|path| {
            if exact.is_some_and(|target| path != target) {
                return None;
            }
            let meta = path.symlink_metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            #[cfg(unix)]
            if exact.is_some() && std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
                return None;
            }
            let file = FileReader::from(File::open(path).ok()?);
            let book = Publication::with_limits(file, self.limits.epub).ok()?;
            (book.book_id() == id).then_some((book, path))
        });
        // Revalidate identity before reading any state for the selected row.
        let Some(first) = copies.next() else {
            return Ok(None);
        };
        let saved = library.host.load(id)?;
        let size = library.host.load_size(id)?.unwrap_or(self.default_size);
        let settings = typography::load_draft(
            library.tools.root(),
            id,
            size,
            library.ui.as_ref().is_some_and(|ui| ui.prefs.justified),
        );
        Ok(core::iter::once(first)
            .chain(copies)
            .find_map(|(book, path)| {
                self.restore(
                    Rc::new(book),
                    frame,
                    settings,
                    saved,
                    library.ui.as_ref().map_or(0, |ui| ui.prefs.inset()),
                )
                .ok()
                .map(|screen| (screen, path.clone()))
            }))
    }

    fn restore<'a>(
        &'a self,
        book: Rc<Publication<'a>>,
        frame: &Frame,
        settings: TypeDraft,
        saved: Option<ReadingPosition>,
        inset: u16,
    ) -> Result<ReaderScreen<'a>, EpubError> {
        let open = |index| {
            let mut screen = self.fonts.open_with_inset(
                &book,
                index,
                frame,
                settings.settings,
                self.default_size,
                inset,
            )?;
            if screen.settings() == settings.settings {
                // A layout from a larger panel may no longer fit. Preserve
                // the basic reader in that case, but propagate I/O failures.
                match screen.apply_layout(settings.settings, settings.layout, settings.justified) {
                    Ok(_) | Err(EpubError::Layout(_)) => (),
                    Err(error) => return Err(error),
                }
            }
            Ok(screen)
        };
        // Do not decode unrelated chapters on resume. A stale byte falls
        // back to the beginning, but a decode error rejects this copy.
        if let Some(position) = saved
            && let Some(index) = position.chapter.map(|n| n as usize)
            && index < book.spine().len()
        {
            let mut screen = match open(index) {
                // An empty trailing spine item has no later readable item.
                Err(EpubError::Empty) if index != 0 => return open(0),
                result => result?,
            };
            if screen.reader().chapter_index() == Some(index) && screen.restore(position)? {
                return Ok(screen);
            }
            if index == 0 {
                return Ok(screen);
            }
        }
        open(0)
    }
}
