//! A title can represent different archives. Pin the actual file before
//! starting a comparison or sending a selected EPUB. The shelf is frozen
//! while the chooser is up. The worker still verifies the file on disk.
use super::*;
use crate::library::catalog::epub_copies;
use sinopia_core::BookId;

const BATCH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Task {
    Position,
    Send,
    #[cfg(feature = "networking")]
    Compare,
    #[cfg(feature = "networking")]
    Open,
    #[cfg(feature = "networking")]
    Review,
}

pub(super) struct Picker {
    id: BookId,
    task: Task,
    offset: usize,
    more: bool,
    files: Vec<(PathBuf, String)>,
}

impl Picker {
    pub(super) fn rows(&self) -> Vec<(String, Action)> {
        let mut rows: Vec<_> = self
            .files
            .iter()
            .enumerate()
            .map(|(i, (_, label))| (label.clone(), Action::CopyFile(i)))
            .collect();
        if self.offset != 0 {
            rows.push((
                "Previous copies".into(),
                Action::CopiesPage(Input::Previous),
            ));
        }
        if self.more {
            rows.push(("More copies".into(), Action::CopiesPage(Input::Next)));
        }
        rows
    }
    pub(super) fn lines(&self, focus: usize) -> [String; 4] {
        let file = self.files.get(focus).map(|(path, _)| path.as_path());
        let name = file
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy();
        let folder = file
            .and_then(Path::parent)
            .unwrap_or(Path::new(""))
            .to_string_lossy();
        [
            "Choose an EPUB copy".into(),
            name.into_owned(),
            folder.into_owned(),
            "Use the same file on each reader.".into(),
        ]
    }
}

impl<'a, F: FnMut(&Path, &Frame, u16, Option<BookId>) -> Result<Opened<'a>>> Browser<'a, F> {
    #[cfg(feature = "networking")]
    pub(in crate::library) fn choose_reading_copy(&mut self, id: BookId, frame: &Frame) {
        self.shelf.show(Some(super::Panel::Devices));
        self.shelf.exchange.from_sync = true;
        self.choose_copy(id, Task::Open, 0, frame);
    }

    pub(super) fn choose_copy(
        &mut self,
        id: BookId,
        task: Task,
        offset: usize,
        frame: &Frame,
    ) -> Change {
        let Some(book) = self.catalog.books().iter().find(|book| book.id == Some(id)) else {
            return self.exchange_error("Select an EPUB in the library.");
        };
        let mut files = Vec::new();
        if files.try_reserve_exact(BATCH).is_err() {
            return self.exchange_error("Not enough memory for copies.");
        }
        let more = {
            let mut iter = epub_copies(book).skip(offset);
            for (path, label) in iter.by_ref().take(BATCH) {
                files.push((path.clone(), label));
            }
            iter.next().is_some()
        };
        if files.is_empty() {
            return self.exchange_error("No EPUB copy. Rescan the library.");
        }
        if offset == 0 && files.len() == 1 {
            return self.use_copy(id, task, files.pop().unwrap().0, frame);
        }
        self.shelf.exchange.copies = Some(Picker {
            id,
            task,
            offset,
            more,
            files,
        });
        Change::Redraw
    }

    pub(super) fn select_copy(&mut self, action: Action, frame: &Frame) -> Change {
        let Some(picker) = self.shelf.exchange.copies.take() else {
            return Change::None;
        };
        match action {
            Action::CopiesPage(input) => {
                let offset = match input {
                    Input::Next => picker.offset + BATCH,
                    Input::Previous => picker.offset.saturating_sub(BATCH),
                };
                self.choose_copy(picker.id, picker.task, offset, frame)
            }
            Action::CopyFile(i) if i < picker.files.len() => {
                self.use_copy(picker.id, picker.task, picker.files[i].0.clone(), frame)
            }
            _ => Change::None,
        }
    }

    fn use_copy(&mut self, id: BookId, task: Task, path: PathBuf, _frame: &Frame) -> Change {
        match task {
            Task::Position | Task::Send => {
                let ex = &mut self.shelf.exchange;
                let Some(book) = ex
                    .folder
                    .as_mut()
                    .and_then(|f| f.book.as_mut())
                    .filter(|b| b.id == id)
                else {
                    return Change::None;
                };
                book.path = path;
                ex.run(if task == Task::Send {
                    Action::Send
                } else {
                    Action::Position
                });
            }
            #[cfg(feature = "networking")]
            Task::Review => {
                self.shelf.show(None);
                return self.review_copy(&path, id);
            }
            #[cfg(feature = "networking")]
            Task::Open => {
                if let Ok((opened, view)) = (self.open)(&path, _frame, self.scale_percent, Some(id))
                    && opened == id
                {
                    self.adopt_book(path, id, view);
                } else {
                    return self.exchange_error("Book changed. Rescan the library.");
                }
            }
            #[cfg(feature = "networking")]
            Task::Compare => {
                let Some(mut book) = self.exchange_book().filter(|b| b.id == id) else {
                    return Change::None;
                };
                book.path = path;
                let config = &self.services_config;
                let account = config
                    .sync_origin
                    .as_ref()
                    .zip(config.sync_auth.as_ref())
                    .map(|(origin, (user, _))| position::Account {
                        origin: origin.clone(),
                        service: config.sync_service,
                        user: user.clone(),
                        automatic: config.automatic_sync(),
                    });
                self.shelf
                    .exchange
                    .start("Checking saved positions…", move |cancel| {
                        let (a, b, msg) = position::sync(&book, account, cancel)?;
                        Ok(Update::Show(Page::Sync(a, b, msg, Box::new(book))))
                    });
            }
        }
        Change::Redraw
    }
}
