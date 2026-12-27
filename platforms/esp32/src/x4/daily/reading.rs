use super::{Display, Event, Host, Reader, Result, State, View, appearance, io};
use appearance::{Action, Editor, Preferences};

impl Reader<'_> {
    pub(super) fn show_chapter(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        index: usize,
    ) -> Result<bool> {
        if self
            .app
            .session
            .jump_chapter(&mut self.app.frame, panel, index)
            .is_err()
        {
            return self.show(panel, host, View::ChapterUnavailable);
        }
        self.app.state = State::Awake;
        self.overlay = None;
        Ok(false)
    }

    pub(super) fn appearance(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        book: bool,
    ) -> Result<bool> {
        let prefs = if book {
            Preferences::current(self.app.session())
        } else {
            appearance::defaults(self.root)
        };
        let editor = Editor::new(prefs, book).with_usb(!book && host.usb().is_some());
        self.show(panel, host, View::Appearance(editor, book))
    }

    pub(super) fn reading_input(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
        event: Event,
    ) -> Result<bool> {
        let root = self.root;
        let fonts = appearance::catalog(root);
        let plain = self.plain_page();
        let overlay = self.overlay.as_mut().ok_or("Missing editor")?;
        let View::Appearance(editor, book) = &mut overlay.view else {
            return Ok(false);
        };
        let book = *book;
        let action = editor.input(event, fonts);
        let prefs = match action {
            Action::None => return Ok(false),
            Action::Redraw => return self.redraw(panel),
            Action::Cancel if book => return self.close(panel, host),
            Action::Cancel => return self.preferences(panel, host, None),
            Action::Apply(prefs) => prefs,
            Action::Reset => appearance::defaults(root),
            Action::Install => return self.open_usb(panel, host),
        };
        let session = &mut self.app.session;
        let id = session.reader().book_id();
        let mut failed = false;
        let mut save = || -> Result<()> {
            let result = if action == Action::Reset {
                appearance::reset(root, id)
            } else {
                appearance::store(root, book.then_some(id), fonts, prefs)
            };
            failed = result.is_err();
            result?;
            Ok(())
        };
        let affected = book || (session.displayed().is_some() && !appearance::overrides(root, id));
        let result = if affected {
            session.restyle(&mut overlay.frame, prefs, |frame| {
                if book {
                    panel.present(frame)?;
                }
                save()
            })
        } else {
            save()
        };
        if result.is_err() {
            if failed {
                self.save_failed(super::Save::Typography);
            }
            return self.show(
                panel,
                host,
                View::Warning("Could not apply reading settings"),
            );
        }
        if affected && plain {
            core::mem::swap(&mut self.app.frame, &mut overlay.frame);
        }
        if book {
            self.overlay = None;
            self.app.state = State::Awake;
            self.app.session.resume_reading();
            return Ok(false);
        }
        self.preferences(panel, host, Some("Reading defaults saved."))
    }
}
