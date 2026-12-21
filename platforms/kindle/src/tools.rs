//! One tools context survives a visit to the shelf. Only an acknowledged
//! first page switches the active book.
use alloc::boxed::Box;
use sinopia_core::{
    BookId, EpubError, Frame, ReadingPosition,
    controls::{Cause, Change, Command, ReaderScreen},
};
use sinopia_device::Tools;
use sinopia_reader::{Effects, Session};
use std::path::{Path, PathBuf};

type Observer = Box<dyn FnMut(BookId, ReadingPosition, Cause)>;

pub(crate) struct Active {
    book: BookId,
    anchor: ReadingPosition,
    pub tools: Tools,
    policy: Session,
}

pub(crate) struct ReadingTools {
    root: PathBuf,
    pub active: Option<Active>,
    pub observer: Option<Observer>,
}

impl ReadingTools {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.into(),
            active: None,
            observer: None,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn event(&mut self, id: BookId, anchor: ReadingPosition, cause: Cause) {
        if cause == Cause::Open {
            if let Some(active) = &mut self.active
                && active.book == id
            {
                // A reviewed restore could have changed progress on the shelf.
                active.anchor = anchor;
                self.visibility(false);
                return;
            }
            self.close();
            self.active = Some(Active {
                book: id,
                anchor,
                tools: Tools::new(Some(&self.root)),
                policy: Session::default(),
            });
        }
        if let Some(active) = self.active.as_mut() {
            active.anchor = anchor;
            active.tools.event(id, anchor, cause);
            if let Some(observe) = &mut self.observer {
                observe(id, anchor, cause);
            }
        }
    }

    pub fn visibility(&mut self, shelf: bool) {
        if let Some(active) = self.active.as_mut()
            && let Some(cause) = active.policy.set_occluded(shelf)
        {
            let (id, anchor) = (active.book, active.anchor);
            self.event(id, anchor, cause);
        }
    }

    pub fn close(&mut self) {
        if let Some(active) = &self.active {
            self.event(active.book, active.anchor, Cause::Close);
            self.active = None;
        }
    }
}

impl Active {
    pub fn next(
        &mut self,
        commands: &mut impl Iterator<Item = Command>,
        screen: &mut ReaderScreen<'_>,
        frame: &Frame,
        font: &[u8],
    ) -> Result<Option<(Change, Effects)>, EpubError> {
        let change = if self.tools.loading() {
            // Drain validation before pulling another blocking stdin command.
            self.tools.advance(screen.reader())
        } else {
            let Some(key) = commands.next() else {
                return Ok(None);
            };
            if self.tools.active() {
                match key {
                    Command::Up | Command::Down | Command::Select | Command::Back => {
                        self.tools.command(key, screen.reader(), frame, font)
                    }
                    _ => Change::None,
                }
            } else if key == Command::Up && !screen.menu_open() {
                self.tools.open()
            } else {
                return self.policy.dispatch(screen, key, frame).map(Some);
            }
        };
        Ok(Some((change, self.policy.changed(change))))
    }
}
