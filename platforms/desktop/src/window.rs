use crate::Result;
use sinopia_core::{
    Card, Display, Frame, Input, View,
    controls::{Cause, Change, Command},
};
use softbuffer::{Context, Surface};
use std::{num::NonZeroU32, rc::Rc};
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::{ElementState, Ime, MouseButton, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key, ModifiersState, NamedKey},
    window::{Window, WindowId},
};

struct Screen {
    window: Rc<Window>,
    surface: Surface<Rc<Window>, Rc<Window>>,
}

impl Screen {
    fn open(events: &ActiveEventLoop, title: &str, frame: &Frame) -> Result<Self> {
        let attrs = Window::default_attributes()
            .with_title(title)
            .with_inner_size(PhysicalSize::new(
                frame.width() as u32,
                frame.height() as u32,
            ));
        let window = Rc::new(events.create_window(attrs)?);
        let context = Context::new(window.clone())?;
        let surface = Surface::new(&context, window.clone())?;
        window.request_redraw();
        Ok(Self { window, surface })
    }
}

impl Display for Screen {
    type Error = softbuffer::SoftBufferError;

    fn present(&mut self, frame: &Frame) -> std::result::Result<(), Self::Error> {
        let size = self.window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return Ok(());
        };
        self.surface.resize(w, h)?;
        let mut buffer = self.surface.buffer_mut()?;
        blit(
            frame,
            &mut buffer,
            size.width as usize,
            size.height as usize,
        );
        buffer.present()
    }
}

// Keep the panel fixed when resizing the host window. Nearest-neighbor
// sampling preserves the panel's gray values, including on Retina displays.
fn blit(frame: &Frame, output: &mut [u32], width: usize, height: usize) {
    let (fw, fh) = (frame.width(), frame.height());
    let w = width.min(height * fw / fh).max(1);
    let h = height.min(width * fh / fw).max(1);
    let (left, top) = ((width - w) / 2, (height - h) / 2);
    output.fill(0x242424);
    for y in 0..h {
        let offset = (y + top) * width + left;
        let source_y = y * fh / h;
        for (x, pixel) in output[offset..offset + w].iter_mut().enumerate() {
            *pixel = u32::from(frame.gray_at(x * fw / w, source_y)) * 0x010101;
        }
    }
}

pub trait WindowView {
    fn content(&self) -> &dyn View;
    fn command(&mut self, command: Command, frame: &Frame) -> Change;
    fn touch(&mut self, _gesture: sinopia_core::touch::Gesture, _frame: &Frame) -> Change {
        Change::None
    }
    fn draw(&self, frame: &mut Frame) {
        self.content().render(frame);
    }
    fn lifecycle(&mut self, _cause: Cause) {}
    fn toggle_statistics(&mut self) -> Change {
        Change::None
    }
    fn statistics_title(&self) -> Option<String> {
        None
    }
    fn dictionary_title(&self) -> Option<String> {
        None
    }
    fn shortcut(&mut self, _key: Shortcut, _frame: &Frame) -> Change {
        Change::None
    }
    /// Process one pending batch between input events. Stop polling when idle.
    fn advance(&mut self) -> bool {
        false
    }
    fn search_focused(&self) -> bool {
        false
    }
    fn search_key(&mut self, _key: &Key, _frame: &Frame) -> Change {
        Change::None
    }
    fn library_title(&self) -> Option<String> {
        None
    }
    fn menu_open(&self) -> bool {
        false
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Shortcut {
    Order,
    Rescan,
    Search,
    Favourite,
    Filter,
    Finished,
    FinishedFilter,
    Statistics,
    Dictionary,
}

fn shortcut(key: &Key) -> Option<Shortcut> {
    match key {
        Key::Named(NamedKey::Tab) => Some(Shortcut::Order),
        Key::Character(k) if k.eq_ignore_ascii_case("r") => Some(Shortcut::Rescan),
        Key::Character(k) if k == "/" => Some(Shortcut::Search),
        Key::Character(k) if k.eq_ignore_ascii_case("x") => Some(Shortcut::Finished),
        Key::Character(k) if k.eq_ignore_ascii_case("c") => Some(Shortcut::FinishedFilter),
        Key::Character(k) if k.eq_ignore_ascii_case("f") => Some(Shortcut::Favourite),
        Key::Character(k) if k.eq_ignore_ascii_case("v") => Some(Shortcut::Filter),
        Key::Character(k) if k.eq_ignore_ascii_case("s") => Some(Shortcut::Statistics),
        Key::Character(k) if k.eq_ignore_ascii_case("d") => Some(Shortcut::Dictionary),
        _ => None,
    }
}

impl WindowView for Card {
    fn content(&self) -> &dyn View {
        self
    }

    fn command(&mut self, command: Command, _: &Frame) -> Change {
        let input = match command {
            Command::Left => Input::Previous,
            Command::Right => Input::Next,
            Command::Turn(input) => input,
            Command::Back => return Change::Exit,
            _ => return Change::None,
        };
        if self.handle(input) {
            Change::Redraw
        } else {
            Change::None
        }
    }
}

fn key_command(key: &Key) -> Option<Command> {
    Some(match key {
        Key::Named(NamedKey::Escape) => Command::Back,
        Key::Named(NamedKey::Enter) => Command::Select,
        Key::Named(NamedKey::ArrowRight) => Command::Right,
        Key::Named(NamedKey::ArrowLeft) => Command::Left,
        Key::Named(NamedKey::ArrowUp) => Command::Up,
        Key::Named(NamedKey::ArrowDown) => Command::Down,
        Key::Character(key) if key.eq_ignore_ascii_case("a") => Command::Menu,
        _ => return None,
    })
}

pub(crate) fn handle_key(view: &mut dyn WindowView, key: &Key, frame: &Frame) -> Change {
    if view.search_focused() {
        return view.search_key(key, frame);
    }
    if let Some(action) = shortcut(key) {
        return view.shortcut(action, frame);
    }
    match key_command(key) {
        Some(command) => view.command(command, frame),
        None => Change::None,
    }
}

// Prefer the text generated by the keyboard layout, including dead-key
// combinations. AltGr may be reported as Ctrl+Alt on Windows.
fn editing_key(key: Key, text: Option<Key>, modifiers: ModifiersState) -> Option<Key> {
    if modifiers.super_key() || (modifiers.control_key() && !modifiers.alt_key()) {
        return matches!(key, Key::Character(k) if k.eq_ignore_ascii_case("u"))
            .then_some(Key::Named(NamedKey::Clear));
    }
    if matches!(key, Key::Character(_))
        && let Some(text) = text
    {
        return Some(text);
    }
    Some(key)
}

struct App<'a> {
    profile: String,
    view: &'a mut dyn WindowView,
    frame: Frame,
    screen: Option<Screen>,
    cursor_x: Option<f64>,
    modifiers: ModifiersState,
    error: Option<Box<dyn std::error::Error>>,
}

pub(crate) fn title(profile: &str, frame: &Frame, view: &dyn WindowView) -> String {
    if let Some(summary) = view.statistics_title() {
        return summary;
    }
    if let Some(title) = view.dictionary_title() {
        return title;
    }
    if let Some(title) = view.library_title() {
        return title;
    }
    if view.menu_open() {
        return "Aa  •  ← / → change  •  ↑ / ↓ focus  •  Enter select  •  Esc cancel".into();
    }
    let view = view.content();
    if let Some(page) = view.page_number() {
        return format!(
            "Page {page}  •  {}  •  A  Type  •  S  Stats  •  D  Dictionary",
            view.chapter_title().unwrap_or("Sinopia")
        );
    }
    format!(
        "Sinopia  •  {profile}  •  {} × {}  •  ← / →",
        frame.width(),
        frame.height()
    )
}

impl ApplicationHandler for App<'_> {
    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        if let Some(screen) = &self.screen
            && self.view.advance()
        {
            self.view.draw(&mut self.frame);
            screen
                .window
                .set_title(&title(&self.profile, &self.frame, self.view));
            screen.window.request_redraw();
            events.set_control_flow(ControlFlow::Poll);
        } else {
            events.set_control_flow(ControlFlow::Wait);
        }
    }

    fn suspended(&mut self, _: &ActiveEventLoop) {
        self.view.lifecycle(Cause::Suspend);
    }

    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.screen.is_none() {
            match Screen::open(
                events,
                &title(&self.profile, &self.frame, self.view),
                &self.frame,
            ) {
                Ok(screen) => {
                    self.screen = Some(screen);
                    self.view.lifecycle(Cause::Open);
                }
                Err(error) => {
                    self.error = Some(error);
                    events.exit();
                }
            }
        } else {
            self.view.lifecycle(Cause::Resume);
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(screen) = &mut self.screen else {
            return;
        };
        let searching = self.view.search_focused();
        let change = match event {
            WindowEvent::Occluded(hidden) => {
                self.view
                    .lifecycle(if hidden { Cause::Hidden } else { Cause::Shown });
                return;
            }
            WindowEvent::CloseRequested => return events.exit(),
            WindowEvent::Resized(_) => return screen.window.request_redraw(),
            WindowEvent::RedrawRequested => {
                if let Err(error) = screen.present(&self.frame) {
                    self.error = Some(error.into());
                    events.exit();
                }
                return;
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
                return;
            }
            WindowEvent::Ime(Ime::Commit(text)) if searching => self
                .view
                .search_key(&Key::Character(text.into()), &self.frame),
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && (searching || !event.repeat) =>
            {
                let key = if searching {
                    let Some(key) = editing_key(
                        event.logical_key,
                        event.text.map(Key::Character),
                        self.modifiers,
                    ) else {
                        return;
                    };
                    key
                } else {
                    event.logical_key
                };
                handle_key(self.view, &key, &self.frame)
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_x = Some(position.x);
                return;
            }
            WindowEvent::CursorLeft { .. } => {
                self.cursor_x = None;
                return;
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                let Some(x) = self.cursor_x else { return };
                let input = if x < f64::from(screen.window.inner_size().width) / 2.0 {
                    Input::Previous
                } else {
                    Input::Next
                };
                self.view.command(Command::Turn(input), &self.frame)
            }
            _ => return,
        };
        match change {
            Change::None => return,
            Change::Exit => return events.exit(),
            _ => {}
        }
        if searching != self.view.search_focused() {
            screen.window.set_ime_allowed(self.view.search_focused());
        }
        self.view.draw(&mut self.frame);
        screen
            .window
            .set_title(&title(&self.profile, &self.frame, self.view));
        screen.window.request_redraw();
    }
}

pub fn run(profile: String, view: &mut dyn WindowView, mut frame: Frame) -> Result<()> {
    let events = EventLoop::new()?;
    events.set_control_flow(ControlFlow::Wait);
    view.draw(&mut frame);
    let mut app = App {
        profile,
        view,
        frame,
        screen: None,
        cursor_x: None,
        modifiers: ModifiersState::empty(),
        error: None,
    };
    let result = events.run_app(&mut app);
    if app.screen.is_some() {
        app.view.lifecycle(Cause::Close);
    }
    result?;
    app.error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_keys_are_application_commands() {
        for (key, command) in [
            (NamedKey::Escape, Command::Back),
            (NamedKey::Enter, Command::Select),
            (NamedKey::ArrowLeft, Command::Left),
            (NamedKey::ArrowRight, Command::Right),
            (NamedKey::ArrowUp, Command::Up),
            (NamedKey::ArrowDown, Command::Down),
        ] {
            assert_eq!(key_command(&Key::Named(key)), Some(command));
        }
        assert_eq!(
            key_command(&Key::Character("A".into())),
            Some(Command::Menu)
        );
        assert_eq!(key_command(&Key::Character("x".into())), None);
        assert_eq!(shortcut(&Key::Named(NamedKey::Tab)), Some(Shortcut::Order));
        for (key, expected) in [
            ("R", Shortcut::Rescan),
            ("/", Shortcut::Search),
            ("x", Shortcut::Finished),
            ("C", Shortcut::FinishedFilter),
            ("f", Shortcut::Favourite),
            ("V", Shortcut::Filter),
            ("s", Shortcut::Statistics),
            ("D", Shortcut::Dictionary),
        ] {
            let key = Key::Character(key.into());
            assert_eq!(key_command(&key), None);
            assert_eq!(shortcut(&key), Some(expected));
        }
    }

    #[test]
    fn search_accepts_composed_text_and_clear_without_typing_shortcuts() {
        let key = |text: &str| Key::Character(text.into());
        for modifier in [ModifiersState::CONTROL, ModifiersState::SUPER] {
            assert_eq!(
                editing_key(key("u"), Some(key("u")), modifier),
                Some(Key::Named(NamedKey::Clear))
            );
            assert_eq!(editing_key(key("f"), Some(key("f")), modifier), None);
        }
        assert_eq!(
            editing_key(key("e"), Some(key("é")), ModifiersState::empty()),
            Some(key("é"))
        );
        assert_eq!(
            editing_key(
                key("q"),
                Some(key("@")),
                ModifiersState::CONTROL | ModifiersState::ALT
            ),
            Some(key("@"))
        );
    }

    #[test]
    fn scales_packed_rows_without_showing_padding() {
        let mut frame = Frame::with_format(9, 2, sinopia_core::PixelFormat::Mono1, 4).unwrap();
        frame.set_gray(8, 0, 0);
        frame.set_gray(0, 1, 0);
        let mut buf = [0; 18 * 4];
        blit(&frame, &mut buf, 18, 4);
        let (rows, _) = buf.as_chunks::<18>();
        for row in &rows[..2] {
            assert_eq!(&row[..16], &[0xffffff; 16]);
            assert_eq!(&row[16..], &[0; 2]);
        }
        for row in &rows[2..] {
            assert_eq!(&row[..2], &[0; 2]);
            assert_eq!(&row[2..], &[0xffffff; 16]);
        }
    }

    #[test]
    fn letterboxes_without_blending() {
        let mut frame = Frame::new(2, 1, 2).unwrap();
        frame.rows_mut().next().unwrap()[0] = 17;
        let mut buf = [0; 16];
        blit(&frame, &mut buf, 4, 4);
        assert_eq!(&buf[0..4], &[0x242424; 4]);
        assert_eq!(&buf[4..8], &[0x111111, 0x111111, 0xffffff, 0xffffff]);
        assert_eq!(&buf[8..12], &buf[4..8]);
        assert_eq!(&buf[12..16], &[0x242424; 4]);
    }
}
