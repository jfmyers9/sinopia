use super::{
    super::{Session, card_tools, open_epub, render_screen_with_footer},
    index,
};
use sinopia_core::{BookId, Display, Frame};
use std::io;

impl Session<'_> {
    /// The catalog owns a scratch frame. Commit the new selection only
    /// after checking the file itself and presenting its restored page.
    pub(crate) fn open_download(
        &mut self,
        id: BookId,
        frame: &mut Frame,
        panel: &mut impl Display<Error = io::Error>,
        battery: Option<(u8, bool)>,
    ) -> io::Result<bool> {
        let Some(card) = &self.card else {
            return Ok(false);
        };
        let root = card.root;
        #[cfg(not(target_os = "espidf"))]
        super::super::check_state_paths(root)?;
        let Some((path, _)) = index::local(root, id) else {
            return Ok(false);
        };
        let Ok(Some(super::super::OpenedBook { mut screen, footer })) =
            open_epub(&path, frame, card, self.bottom_inset, |actual| actual == id)
        else {
            return Ok(false);
        };
        let same = self.displayed.is_some() && self.reader().book_id() == id;
        if same {
            // A failed save must not move the currently displayed passage.
            if let Some(anchor) = self.displayed
                && screen.anchor() != anchor
                && !screen.restore(anchor).unwrap_or(false)
            {
                return Ok(false);
            }
        } else if self.pending.position.is_some() || self.pending.settings.is_some() {
            self.checkpoint()?;
        }
        if render_screen_with_footer(&mut screen, frame, footer, battery).is_err() {
            return Ok(false);
        }
        panel.present(frame)?;
        self.close_book();
        self.battery = battery;
        self.browser = None;
        self.path = Some(path);
        if !same {
            self.pending = Default::default();
        }
        self.screen = screen;
        self.reading_footer = footer;
        self.tools = card_tools(root);
        self.policy = Default::default();
        self.presented();
        Ok(true)
    }
}
