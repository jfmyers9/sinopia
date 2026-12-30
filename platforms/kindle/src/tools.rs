//! One tools context survives a visit to the shelf. Only an acknowledged
//! first page switches the active book.
use super::{
    Event,
    filesystem::touch_ui::{Button, Preferences},
    notes::Navigation,
    passages::Passages,
};
use alloc::boxed::Box;
use sinopia_core::{
    BookId, Display, EpubError, Frame, ReadingPosition,
    controls::{Cause, Change, Command, ReaderScreen},
    touch::{self, Direction, Gesture, PageAction},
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
    pub notes: Navigation,
    pub typography: Option<crate::typography::Editor>,
    policy: Session,
}

pub(crate) struct ReadingTools {
    root: PathBuf,
    #[cfg(feature = "bookorbit")]
    pub orbit: Option<crate::bookorbit::Orbit>,
    pub cover: Option<alloc::rc::Rc<Frame>>,
    pub active: Option<Active>,
    pub passages: Passages,
    pub observer: Option<Observer>,
    pub prefs: Option<Preferences>,
    pub progress: Option<(BookId, ReadingPosition, u16)>,
}

impl ReadingTools {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.into(),
            active: None,
            #[cfg(feature = "bookorbit")]
            orbit: None,
            cover: None,
            passages: Passages::default(),
            observer: None,
            prefs: None,
            progress: None,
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
                active.notes = Navigation::default();
                active.typography = None;
                self.visibility(false);
                return;
            }
            self.close();
            let mut tools = Tools::new(Some(&self.root));
            if self.prefs.is_some() {
                tools.enable_calendar();
            }
            self.active = Some(Active {
                book: id,
                anchor,
                tools,
                notes: Navigation::default(),
                typography: None,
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
            if asleep {
                #[cfg(feature = "bookorbit")]
                if let Some(orbit) = &self.orbit {
                    orbit.cancel();
                }
                display.suspend(self.cover.as_deref())?;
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

pub(crate) struct Panels<'a> {
    pub passages: &'a mut Passages,
    pub prefs: Option<Preferences>,
    #[cfg(feature = "bookorbit")]
    pub orbit: Option<&'a mut crate::bookorbit::Orbit>,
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
        panels: Panels<'_>,
    ) -> Result<(Change, Effects), EpubError> {
        let Panels {
            passages,
            prefs,
            #[cfg(feature = "bookorbit")]
            mut orbit,
        } = panels;
        let before = screen.anchor();
        if let Some(editor) = &mut self.typography {
            let change = editor.input(input, screen, frame);
            if matches!(change, Change::Closed | Change::Reflow) {
                self.typography = None
            }
            return Ok(self.transition(change, false));
        }
        #[cfg(feature = "bookorbit")]
        let anchor = sinopia_kosync::manual::Anchor {
            book: self.book,
            position: before,
            modified: 0,
        };
        #[cfg(feature = "bookorbit")]
        if let Some(o) = orbit.as_deref_mut()
            && o.active()
        {
            let mut change = o.input(input, frame, Some(anchor));
            if let Some(target) = o.restore.take()
                && !self.notes.restore(screen, target)
            {
                o.failed("Cannot open that passage.");
                change = Change::Redraw;
            }
            return Ok(self.transition(change, before != screen.anchor()));
        }
        if !self.tools.active()
            && !screen.menu_open()
            && let Some(change) = self
                .notes
                .input(input, screen, frame)
                .or_else(|| passages.input(input, screen, frame))
                .or_else(|| self.notes.page(input, screen))
        {
            return Ok(self.transition(change, before != screen.anchor()));
        }
        #[cfg(feature = "bookorbit")]
        if !self.tools.active()
            && !screen.menu_open()
            && let Some(o) = orbit.as_deref_mut()
        {
            let change = o.input(input, frame, Some(anchor));
            if change != Change::None {
                return Ok(self.transition(change, false));
            }
        }
        if prefs.is_some()
            && let Some(change) =
                crate::dictionary::input(&mut self.tools, passages, screen, frame, font, input)
        {
            return Ok(self.transition(change, false));
        }
        // Panels and inline links have first refusal at the original coordinates.
        let mut input = input;
        if !self.tools.active()
            && !screen.menu_open()
            && let Some(prefs) = prefs
            && let Event::Touch(g) = input
        {
            let button = match g {
                Gesture::Tap(x, y) => prefs.button(frame, x, y),
                Gesture::Swipe(Direction::Down) => Some(Button::Contents),
                _ => None,
            };
            input = match button {
                Some(Button::Contents) => {
                    let change = self.notes.toc.open(screen.reader());
                    return Ok(self.transition(change, false));
                }
                Some(Button::Saved) => {
                    let change = passages
                        .input(Event::Command(Command::Down), screen, frame)
                        .unwrap_or(Change::None);
                    return Ok(self.transition(change, false));
                }
                Some(Button::Highlight) => {
                    return Ok(self.transition(passages.highlight(screen), false));
                }
                Some(Button::Type) => Event::Command(Command::Menu),
                Some(Button::Tools) => Event::Command(Command::Up),
                None => Event::Touch(prefs.zones.map(frame, g)),
            };
        }
        let change = match self.route(input, screen, frame) {
            Some(Event::Touch(gesture)) => self.tools.touch(gesture, screen.reader(), frame, font),
            Some(Event::Command(key)) if self.tools.active() => match key {
                Command::Up | Command::Down | Command::Select | Command::Back => {
                    self.tools.command(key, screen.reader(), frame, font)
                }
                _ => Change::None,
            },
            Some(Event::Command(Command::Menu | Command::Select))
                if prefs.is_some() && !screen.menu_open() =>
            {
                self.typography = Some(crate::typography::Editor::new(screen.type_draft()));
                Change::Opened
            }
            Some(Event::Command(Command::Up)) if !screen.menu_open() => {
                #[cfg(feature = "bookorbit")]
                if orbit.is_some() {
                    let change = self.tools.open_connected(self.notes.can_return());
                    return Ok(self.transition(change, false));
                }
                self.tools.open_with_links(self.notes.can_return())
            }
            Some(Event::Command(key)) => {
                return self.policy.dispatch(screen, key, frame);
            }
            _ => Change::None,
        };
        #[cfg(feature = "bookorbit")]
        if let Some(o) = orbit
            && self.tools.take_orbit_request()
        {
            o.open();
            return Ok(self.transition(Change::Redraw, false));
        }
        let change = if self.tools.take_links_request() {
            self.notes.list(screen)
        } else if self.tools.take_return_request() {
            self.notes.go_back(screen);
            Change::Closed
        } else {
            change
        };
        Ok(self.transition(change, before != screen.anchor()))
    }

    // Profile::read presents first. A rejected frame cannot save the new
    // anchor, resume the clock or deliver a jump to the observer.
    fn transition(&mut self, change: Change, moved: bool) -> (Change, Effects) {
        let effects = self.policy.changed(change);
        if moved {
            let mut jump = self.policy.jumped();
            jump.events[1] = effects.events[0];
            (change, jump)
        } else {
            (change, effects)
        }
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
            _ => return None,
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
        notes: Navigation::default(),
        typography: None,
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
