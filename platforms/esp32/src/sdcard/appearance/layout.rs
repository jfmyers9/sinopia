//! Prepare the new layout in the editor's existing buffer. Keep the acknowledged
//! page and its anchor available until both presentation and preference save succeed.
use super::{Preferences, TextStyle, TypeCatalog, TypeSettings};
use crate::{
    DEFAULT_SIZE, FONT,
    sdcard::{Result, Session, decode_size, render_screen_with_footer},
};
use alloc::rc::Rc;
use sinopia_core::{EpubError, Frame, Publication, TextError, TextReader, controls::ReaderScreen};
use std::path::Path;

impl Preferences {
    /// The active screen owns the layout for reflow and reviewed navigation.
    /// A changed file on the card only takes effect on a fresh open.
    pub(crate) fn current(session: &Session<'_>) -> Self {
        Self {
            settings: session.screen().settings(),
            justified: session.reader().justified(),
            layout: session.reader().layout_options(),
            quiet: !session.reading_footer,
        }
    }
}

pub(crate) fn catalog(root: &Path) -> &'static dyn TypeCatalog {
    sinopia_device::typography::installed(&root.join("Sinopia"), FONT)
}

pub(crate) fn defaults(root: &Path) -> Preferences {
    let size = sinopia_storage::fat::load(&root.join("Sinopia/size.txt"), decode_size)
        .ok()
        .flatten()
        .unwrap_or(DEFAULT_SIZE);
    super::load(
        root,
        None,
        catalog(root),
        TypeSettings {
            font: 0,
            style: TextStyle::new(size),
        },
    )
}

pub(in crate::sdcard) fn open(
    book: &Rc<Publication<'static>>,
    frame: &Frame,
    chapter: usize,
    prefs: Preferences,
    fonts: &'static dyn TypeCatalog,
    inset: u16,
) -> core::result::Result<ReaderScreen<'static>, EpubError> {
    let settings = prefs.settings;
    let bytes = fonts
        .font_bytes(settings.font)
        .ok_or(EpubError::Layout(TextError::InvalidFont))?;
    let reader = TextReader::from_publication_with_inset(
        book.clone(),
        chapter,
        bytes,
        frame,
        settings.style,
        inset,
    )?
    .with_layout(prefs.layout)?;
    let mut screen = ReaderScreen::with_typography(reader, fonts, settings);
    screen.set_justified(prefs.justified);
    Ok(screen)
}

impl Session<'_> {
    pub(crate) fn restyle(
        &mut self,
        frame: &mut Frame,
        prefs: Preferences,
        commit: impl FnOnce(&Frame) -> Result<()>,
    ) -> Result<()> {
        let anchor = self.displayed.ok_or("No active book")?;
        if self.policy.accepts_input() || self.screen.anchor() != anchor {
            return Err("Reading position changed".into());
        }
        let chapter = anchor.chapter.ok_or("Missing chapter")? as usize;
        let book = Rc::new(self.checked_book()?);
        let root = self.card.as_ref().ok_or("No mounted card")?.root;
        let mut next = open(
            &book,
            frame,
            chapter,
            prefs,
            catalog(root),
            self.bottom_inset,
        )?;
        crate::sdcard::load_marks(root, &mut next);
        if !next.restore(anchor)?
            || next.reader().chapter_index() != Some(chapter)
            || !next
                .reader()
                .page_range()
                .contains(&usize::try_from(anchor.byte_offset)?)
        {
            return Err("Cannot keep the current passage".into());
        }
        render_screen_with_footer(&mut next, frame, !prefs.quiet, self.battery)?;
        let body = frame
            .height()
            .saturating_sub(usize::from(self.bottom_inset));
        if frame.pixels()[..body * frame.stride()]
            .iter()
            .all(|&b| b == 255)
        {
            return Err("Empty page".into());
        }
        commit(frame)?;
        self.screen = next;
        self.reading_footer = !prefs.quiet;
        Ok(())
    }
}
