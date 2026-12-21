//! Adapter between the catalog's open callback and the desktop reader.
//! Keep reading policy, saved anchors and menu handling in ReadingView.
use super::Opened;
use crate::{
    Result,
    progress::{self, ReadingView},
};
use sinopia_core::{
    EpubLimits, Frame, ProgressStore, Publication, TextReader, TextStyle, controls::ReaderScreen,
};
use sinopia_storage::{FileCache, FileReader};
use std::{fmt::Display, fs, path::Path};

pub struct Options<'a> {
    pub font: &'a [u8],
    pub style: TextStyle,
    pub limits: EpubLimits,
}

impl<'a> Options<'a> {
    pub fn open<S: ProgressStore<Error: Display> + 'a>(
        &self,
        path: &Path,
        frame: &Frame,
        mut store: Option<S>,
        cache: impl FnOnce() -> Option<FileCache>,
    ) -> Result<Opened<'a>> {
        if !fs::symlink_metadata(path)?.is_file() {
            return Err("expected a regular file".into());
        }
        let mut resume = None;
        let reader = if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
        {
            let publication =
                Publication::with_limits(FileReader::from(fs::File::open(path)?), self.limits)?;
            let publication = match cache() {
                Some(cache) => publication.with_cache(cache),
                None => publication,
            };
            if let Some(store) = &mut store {
                resume = progress::resume_epub(&publication, store);
            }
            let chapter = resume.and_then(|p| p.chapter).unwrap_or(0) as usize;
            TextReader::from_publication(publication.into(), chapter, self.font, frame, self.style)?
        } else {
            TextReader::new(fs::read_to_string(path)?, self.font, frame, self.style)?
        };
        let id = reader.book_id();
        let screen = ReaderScreen::new(reader, self.font, self.style.font_size);
        let view = ReadingView::new(screen, store, false, resume, |_| {})?;
        Ok((id, Box::new(view)))
    }
}
