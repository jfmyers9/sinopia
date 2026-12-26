//! One tools context survives a visit to the shelf. Only an acknowledged
//! first page switches the active book.
use super::{Event, passages::Passages};
use alloc::boxed::Box;
use sinopia_core::{
    BookId, Display, EpubError, Frame, ReadingPosition,
    controls::{Cause, Change, Command, ReaderScreen},
    touch::{self, PageAction},
};
use sinopia_device::Tools;
use sinopia_reader::{
    Effects, Session,
    app::{Intent, Route, Surface, navigate},
};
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
    pub passages: Passages,
    pub observer: Option<Observer>,
}

impl ReadingTools {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.into(),
            active: None,
            passages: Passages::default(),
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
            if matches!(
                cause,
                Cause::Open | Cause::Suspend | Cause::Resume | Cause::Close
            ) && active.policy.lifecycle(cause).is_none()
            {
                return;
            }
            active.anchor = anchor;
            active.tools.event(id, anchor, cause);
            if let Some(observe) = &mut self.observer {
                observe(id, anchor, cause);
            }
        }
    }

    // Both the shelf and the reader block here. Keep the displayed surface
    // (including any modal) in the existing framebuffer throughout sleep.
    pub fn input<D: Display>(
        &mut self,
        inputs: &mut impl Iterator<Item = Event>,
        frame: &Frame,
        display: &mut D,
    ) -> Result<Option<Event>, D::Error> {
        let mut asleep = false;
        for event in inputs {
            let cause = match (asleep, event) {
                (false, Event::Sleep) => Cause::Suspend,
                (true, Event::Wake) => {
                    display.present(frame)?;
                    Cause::Resume
                }
                (true, _) | (false, Event::Wake) => continue,
                (false, input) => return Ok(Some(input)),
            };
            asleep = cause == Cause::Suspend;
            if let Some(active) = &self.active {
                self.event(active.book, active.anchor, cause);
            }
        }
        Ok(None)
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
    pub fn advance(&mut self, screen: &ReaderScreen<'_>) -> (Change, Effects) {
        let change = self.tools.advance(screen.reader());
        (change, self.policy.changed(change))
    }

    pub fn dispatch(
        &mut self,
        input: Event,
        screen: &mut ReaderScreen<'_>,
        frame: &Frame,
        font: &[u8],
        passages: &mut Passages,
    ) -> Result<(Change, Effects), EpubError> {
        let before = screen.anchor();
        if !self.tools.active()
            && !screen.menu_open()
            && let Some(change) = passages.input(input, screen, frame)
        {
            if before != screen.anchor() {
                let mut jump = self.policy.jumped();
                jump.events[1] = self.policy.changed(change).events[0];
                return Ok((change, jump));
            }
            return Ok((change, self.policy.changed(change)));
        }
        let change = match self.route(input, screen, frame) {
            Some(Event::Touch(gesture)) => self.tools.touch(gesture, screen.reader(), frame, font),
            Some(Event::Command(key)) if self.tools.active() => match key {
                Command::Up | Command::Down | Command::Select | Command::Back => {
                    self.tools.command(key, screen.reader(), frame, font)
                }
                _ => Change::None,
            },
            Some(Event::Command(Command::Up)) if !screen.menu_open() => self.tools.open(),
            Some(Event::Command(key)) => {
                return self.policy.dispatch(screen, key, frame);
            }
            _ => Change::None,
        };
        Ok((change, self.policy.changed(change)))
    }

    // Only lookup and active tool gestures require coordinates after hit testing.
    fn route(&self, input: Event, screen: &mut ReaderScreen<'_>, frame: &Frame) -> Option<Event> {
        if self.tools.active() {
            return Some(input);
        }
        let gesture = match input {
            Event::Command(Command::Back) if !screen.menu_open() => {
                return Self::leave_page(Intent::Back);
            }
            Event::Command(_) => return Some(input),
            Event::Touch(gesture) => gesture,
            Event::Sleep | Event::Wake => return None,
        };
        if screen.menu_open() {
            return screen.type_touch(frame, gesture).map(Event::Command);
        }
        Some(Event::Command(match touch::page(frame, gesture)? {
            PageAction::Turn(input) => Command::Turn(input),
            PageAction::Typography => Command::Menu,
            PageAction::Library => return Self::leave_page(Intent::Library),
            PageAction::Tools => Command::Up,
            PageAction::Lookup(..) => return Some(input),
        }))
    }

    fn leave_page(intent: Intent) -> Option<Event> {
        // Only the filesystem reader has a shelf. Dispatch Back through the
        // session so visibility still waits for a successful shelf refresh.
        (navigate(Surface::Reading { library: true }, intent) == Route::Library)
            .then_some(Event::Command(Command::Back))
    }
}

#[test]
fn lookup_and_panel_gestures_keep_the_original_coordinates() {
    use sinopia_core::{TextReader, TextStyle, touch::Gesture};
    use sinopia_fonts::SERIF;

    let frame = Frame::new(480, 800, 480 * 800).unwrap();
    let reader = TextReader::new("Tide Clock", SERIF, &frame, TextStyle::new(24)).unwrap();
    let mut active = Active {
        book: reader.book_id(),
        anchor: reader.position(),
        tools: Tools::new(None),
        policy: Session::default(),
    };
    let mut screen = ReaderScreen::new(reader, SERIF, 24);
    let hold = Event::Touch(Gesture::Hold(65, 41));
    assert_eq!(active.route(hold, &mut screen, &frame), Some(hold));
    screen.handle(Command::Menu, &frame).unwrap();
    assert_eq!(active.route(hold, &mut screen, &frame), None);
    screen.handle(Command::Back, &frame).unwrap();
    active.tools.open();
    let tap = Event::Touch(Gesture::Tap(240, 400));
    assert_eq!(active.route(tap, &mut screen, &frame), Some(tap));
}
