//! Adapter between the catalog's open callback and the desktop reader.
//! Keep reading policy, saved anchors and menu handling in ReadingView.
use super::Opened;
use crate::{
    Result,
    progress::{self, ReadingView},
};
use sinopia_core::{EpubLimits, Frame, Publication, TextReader};
use sinopia_storage::{FileCache, FileReader};
use std::{fmt::Display, fs, path::Path};

pub struct Options<'a> {
    pub typography: &'a crate::typography::Typography,
    pub limits: EpubLimits,
}

impl<'a> Options<'a> {
    #[cfg(test)]
    pub fn open<S: progress::DesktopStore<Error: Display> + 'a>(
        &self,
        path: &Path,
        frame: &Frame,
        store: Option<S>,
        cache: impl FnOnce() -> Option<FileCache>,
        statistics: progress::statistics::Statistics,
    ) -> Result<Opened<'a>> {
        self.open_scaled(path, frame, 100, store, cache, statistics)
    }

    pub fn open_scaled<S: progress::DesktopStore<Error: Display> + 'a>(
        &self,
        path: &Path,
        frame: &Frame,
        scale_percent: u16,
        mut store: Option<S>,
        cache: impl FnOnce() -> Option<FileCache>,
        statistics: progress::statistics::Statistics,
    ) -> Result<Opened<'a>> {
        if !fs::symlink_metadata(path)?.is_file() {
            return Err("expected a regular file".into());
        }
        let (font, style) = self.typography.layout_scaled(scale_percent);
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
            TextReader::from_publication(publication.into(), chapter, font, frame, style)?
        } else {
            TextReader::new(fs::read_to_string(path)?, font, frame, style)?
        };
        let reader = self.typography.configure(reader)?;
        let id = reader.book_id();
        let screen = self.typography.screen_scaled(reader, scale_percent);
        let view = ReadingView::new(screen, store, false, resume, statistics)?
            .with_typography(self.typography)
            .with_progress_path(path);
        Ok((id, Box::new(view)))
    }
}
