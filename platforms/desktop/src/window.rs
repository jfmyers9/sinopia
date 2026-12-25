use crate::Result;
use sinopia_core::{
    Card, Display, Frame, Input, PixelFormat, View,
    controls::{Cause, Change, Command},
    touch::{self, Gesture, PageAction},
};
use softbuffer::{Context, Surface};
use std::{
    num::NonZeroU32,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::{ElementState, Ime, MouseButton, TouchPhase, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key, ModifiersState, NamedKey},
    window::{Window, WindowId},
};

pub const FLUID_INITIAL_WIDTH: u16 = 640;
pub const FLUID_INITIAL_HEIGHT: u16 = 860;
const FLUID_MIN_WIDTH: f64 = 320.0;
const FLUID_MIN_HEIGHT: f64 = 400.0;
pub const MAX_FLUID_FRAME_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowMode {
    /// Fixed panel geometry (e.g. `--profile`, `--frame-budget`, calibration cards).
    Fixed,
    /// Fluid desktop viewport that reflows to physical window pixels and display scale.
    Fluid,
}

pub(crate) fn scale_percent(scale_factor: f64) -> u16 {
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        return 100;
    }
    (scale_factor * 100.0).round().clamp(50.0, 400.0) as u16
}

struct Screen {
    window: Rc<Window>,
    surface: Surface<Rc<Window>, Rc<Window>>,
    presented: Option<Viewport>,
}

impl Screen {
    fn open(
        events: &ActiveEventLoop,
        title: &str,
        mode: WindowMode,
        frame: &Frame,
    ) -> Result<Self> {
        let attrs = match mode {
            WindowMode::Fixed => Window::default_attributes()
                .with_title(title)
                .with_inner_size(PhysicalSize::new(
                    frame.width() as u32,
                    frame.height() as u32,
                )),
            WindowMode::Fluid => Window::default_attributes()
                .with_title(title)
                .with_inner_size(LogicalSize::new(
                    f64::from(FLUID_INITIAL_WIDTH),
                    f64::from(FLUID_INITIAL_HEIGHT),
                ))
                .with_min_inner_size(LogicalSize::new(FLUID_MIN_WIDTH, FLUID_MIN_HEIGHT)),
        };
        let window = Rc::new(events.create_window(attrs)?);
        let context = Context::new(window.clone())?;
        let surface = Surface::new(&context, window.clone())?;
        window.request_redraw();
        Ok(Self {
            window,
            surface,
            presented: None,
        })
    }
}

impl Display for Screen {
    type Error = softbuffer::SoftBufferError;

    fn present(&mut self, frame: &Frame) -> std::result::Result<(), Self::Error> {
        self.presented = None;
        let size = self.window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return Ok(());
        };
        self.surface.resize(w, h)?;
        let mut buffer = self.surface.buffer_mut()?;
        let viewport = blit(
            frame,
            &mut buffer,
            size.width as usize,
            size.height as usize,
        );
        buffer.present()?;
        self.presented = Some(viewport);
        Ok(())
    }
}

// Keep the panel fixed when resizing the host window. Nearest-neighbor
// sampling preserves the panel's gray values, including on Retina displays.
#[derive(Clone, Copy)]
struct Viewport {
    left: usize,
    top: usize,
    w: usize,
    h: usize,
}

impl Viewport {
    fn point(self, frame: &Frame, position: PhysicalPosition<f64>) -> Option<(u16, u16)> {
        let (x, y) = (position.x, position.y);
        if !(x >= self.left as f64
            && x < (self.left + self.w) as f64
            && y >= self.top as f64
            && y < (self.top + self.h) as f64)
        {
            return None;
        }
        Some((
            u16::try_from((x as usize - self.left) * frame.width() / self.w).ok()?,
            u16::try_from((y as usize - self.top) * frame.height() / self.h).ok()?,
        ))
    }
}

fn blit(frame: &Frame, output: &mut [u32], width: usize, height: usize) -> Viewport {
    let (fw, fh) = (frame.width(), frame.height());
    if fw == width && fh == height && frame.format() == PixelFormat::Gray8 {
        for (dst, &gray) in output.iter_mut().zip(frame.pixels()) {
            *dst = u32::from(gray) * 0x010101;
        }
        return Viewport {
            left: 0,
            top: 0,
            w: width,
            h: height,
        };
    }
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
    Viewport { left, top, w, h }
}

#[derive(PartialEq)]
enum Source {
    Mouse,
    Touch(u64),
}

struct Contact {
    source: Source,
    start: (u16, u16),
    time: Instant,
    dragged: bool,
}

#[derive(Default)]
struct Pointer {
    cursor: Option<PhysicalPosition<f64>>,
    active: Option<Contact>,
    fingers: usize,
    last_touch: Option<Instant>,
}

impl Pointer {
    fn cancel(&mut self) {
        self.cursor = None;
        self.active = None;
        self.fingers = 0;
    }

    fn event(
        &mut self,
        event: &WindowEvent,
        presented: Option<Viewport>,
        frame: &Frame,
        now: Instant,
    ) -> Option<Gesture> {
        let (source, phase, position) = match *event {
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = Some(position);
                (Source::Mouse, TouchPhase::Moved, self.cursor)
            }
            WindowEvent::CursorLeft { .. } => {
                self.cursor = None;
                (Source::Mouse, TouchPhase::Cancelled, None)
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                let phase = match state {
                    ElementState::Pressed => TouchPhase::Started,
                    ElementState::Released => TouchPhase::Ended,
                };
                (Source::Mouse, phase, self.cursor)
            }
            WindowEvent::Touch(touch) => {
                (Source::Touch(touch.id), touch.phase, Some(touch.location))
            }
            _ => return None,
        };
        let point = position.and_then(|pos| presented?.point(frame, pos));
        self.contact(source, phase, point, now, frame)
    }

    fn contact(
        &mut self,
        source: Source,
        phase: TouchPhase,
        point: Option<(u16, u16)>,
        now: Instant,
        frame: &Frame,
    ) -> Option<Gesture> {
        match source {
            // Some platforms also send a mouse click for the primary touch.
            Source::Mouse
                if self.fingers != 0
                    || self.last_touch.is_some_and(|last| {
                        now.duration_since(last) < Duration::from_millis(400)
                    }) =>
            {
                return None;
            }
            Source::Mouse => {}
            Source::Touch(_) => {
                self.last_touch = Some(now);
                match phase {
                    TouchPhase::Started => {
                        self.fingers += 1;
                        if self.fingers > 1 {
                            self.active = None;
                            return None;
                        }
                    }
                    TouchPhase::Ended | TouchPhase::Cancelled => {
                        self.fingers = self.fingers.saturating_sub(1);
                    }
                    TouchPhase::Moved => {}
                }
            }
        }
        if phase == TouchPhase::Started {
            self.active = point.map(|start| Contact {
                source,
                start,
                time: now,
                dragged: false,
            });
            return None;
        }
        let contact = self.active.as_mut()?;
        if contact.source != source {
            return None;
        }
        if phase == TouchPhase::Cancelled || point.is_none() {
            self.active = None;
            return None;
        }
        let gesture = touch::classify(
            frame.width(),
            frame.height(),
            contact.start,
            point?,
            now.duration_since(contact.time).as_millis() as u64,
        );
        if phase == TouchPhase::Moved {
            // Returning to the start cannot undo a drag, even a short one.
            contact.dragged |= !matches!(gesture, Some(Gesture::Tap(..) | Gesture::Hold(..)));
            return None;
        }
        let dragged = contact.dragged;
        self.active = None;
        gesture.filter(|g| !dragged || matches!(g, Gesture::Swipe(_)))
    }
}

pub trait WindowView {
    fn content(&self) -> &dyn View;
    fn command(&mut self, command: Command, frame: &Frame) -> Change;
    fn touch(&mut self, _gesture: Gesture, _frame: &Frame) -> Change {
        Change::None
    }
    fn draw(&self, frame: &mut Frame) {
        self.content().render(frame);
    }
    /// Reflow for a fluid viewport size and display scale percentage.
    /// Return `false` to retain the previous frame (scaled cleanly by the host).
    fn resize(&mut self, _frame: &Frame, _scale_percent: u16) -> bool {
        false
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
    fn contents_title(&self) -> Option<String> {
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
    fn open_path(&mut self, _path: PathBuf, _frame: &Frame) -> Change {
        Change::None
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
    Contents,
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
        Key::Character(k) if k.eq_ignore_ascii_case("t") => Some(Shortcut::Contents),
        _ => None,
    }
}

impl WindowView for Card {
    fn content(&self) -> &dyn View {
        self
    }

    fn touch(&mut self, gesture: Gesture, frame: &Frame) -> Change {
        // Calibration has just two images and no reading menus.
        let input = match gesture {
            Gesture::Tap(x, _) if usize::from(x) < frame.width() / 2 => Input::Previous,
            Gesture::Tap(..) => Input::Next,
            _ => match touch::page(frame, gesture) {
                Some(PageAction::Turn(input)) => input,
                _ => return Change::None,
            },
        };
        self.command(Command::Turn(input), frame)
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
    mode: WindowMode,
    view: &'a mut dyn WindowView,
    frame: Frame,
    scale_percent: u16,
    attempted_viewport: Option<(u32, u32, u16)>,
    screen: Option<Screen>,
    pointer: Pointer,
    more_batches: bool,
    modifiers: ModifiersState,
    error: Option<Box<dyn std::error::Error>>,
}

impl App<'_> {
    fn sync_fluid_frame(&mut self) -> bool {
        if self.mode != WindowMode::Fluid {
            return false;
        }
        let Some(screen) = &self.screen else {
            return false;
        };
        let size = screen.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return false;
        }
        let scale = scale_percent(screen.window.scale_factor());
        let target = (size.width, size.height, scale);
        if self.attempted_viewport == Some(target) {
            return false;
        }
        self.attempted_viewport = Some(target);
        if usize::try_from(size.width).ok() == Some(self.frame.width())
            && usize::try_from(size.height).ok() == Some(self.frame.height())
            && scale == self.scale_percent
        {
            return false;
        }
        let (Ok(w), Ok(h)) = (u16::try_from(size.width), u16::try_from(size.height)) else {
            return false;
        };
        let Ok(mut next) = Frame::with_format(w, h, self.frame.format(), MAX_FLUID_FRAME_BYTES)
        else {
            return false;
        };
        if !self.view.resize(&next, scale) {
            return false;
        }
        self.view.draw(&mut next);
        self.frame = next;
        self.scale_percent = scale;
        true
    }
}

pub(crate) fn title(profile: &str, frame: &Frame, view: &dyn WindowView) -> String {
    if let Some(summary) = view.statistics_title() {
        return summary;
    }
    if let Some(title) = view.dictionary_title() {
        return title;
    }
    if let Some(title) = view.contents_title() {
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
            "Page {page}  •  {}  •  A  Type  •  T  Contents  •  S  Stats  •  D  Dictionary",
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
    fn about_to_wait(&mut self, _: &ActiveEventLoop) {
        if self.more_batches
            && self.pointer.active.is_none()
            && let Some(screen) = &self.screen
        {
            screen.window.request_redraw();
        }
    }

    fn suspended(&mut self, _: &ActiveEventLoop) {
        self.pointer.cancel();
        if let Some(screen) = &mut self.screen {
            screen.presented = None;
        }
        self.view.lifecycle(Cause::Suspend);
    }

    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.screen.is_none() {
            match Screen::open(
                events,
                &title(&self.profile, &self.frame, self.view),
                self.mode,
                &self.frame,
            ) {
                Ok(screen) => {
                    self.screen = Some(screen);
                    if self.sync_fluid_frame()
                        && let Some(screen) = &self.screen
                    {
                        screen
                            .window
                            .set_title(&title(&self.profile, &self.frame, self.view));
                    }
                    self.view.lifecycle(Cause::Open);
                }
                Err(error) => {
                    self.error = Some(error);
                    events.exit();
                }
            }
        } else if let Some(screen) = &self.screen {
            self.view.lifecycle(Cause::Resume);
            screen.window.request_redraw();
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(screen) = &mut self.screen else {
            return;
        };
        let searching = self.view.search_focused();
        let change = match event {
            WindowEvent::Occluded(hidden) => {
                self.pointer.cancel();
                screen.presented = None;
                if !hidden {
                    screen.window.request_redraw();
                }
                self.view
                    .lifecycle(if hidden { Cause::Hidden } else { Cause::Shown });
                return;
            }
            WindowEvent::CloseRequested => return events.exit(),
            WindowEvent::Focused(false) => {
                self.pointer.cancel();
                return;
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.pointer.cancel();
                screen.presented = None;
                return screen.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                if self.sync_fluid_frame()
                    && let Some(screen) = &self.screen
                {
                    screen
                        .window
                        .set_title(&title(&self.profile, &self.frame, self.view));
                }
                let Some(screen) = &mut self.screen else {
                    return;
                };
                // Advance just before presenting, never between display and
                // input, or while a contact targets a row of the current page.
                if self.pointer.active.is_none() {
                    self.more_batches = self.view.advance();
                    if self.more_batches {
                        self.view.draw(&mut self.frame);
                        screen
                            .window
                            .set_title(&title(&self.profile, &self.frame, self.view));
                    }
                }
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
            WindowEvent::DroppedFile(path) => {
                self.pointer.cancel();
                self.attempted_viewport = None;
                self.view.open_path(path, &self.frame)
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
            _ => {
                let Some(gesture) =
                    self.pointer
                        .event(&event, screen.presented, &self.frame, Instant::now())
                else {
                    return;
                };
                self.view.touch(gesture, &self.frame)
            }
        };
        match change {
            Change::None => return,
            Change::Exit => return events.exit(),
            Change::Reflow | Change::Closed | Change::Opened => {
                // Re-check fluid fit after font changes or switching between
                // reader and library in case a previously too-small viewport fits.
                self.attempted_viewport = None;
            }
            _ => {}
        }
        if searching != self.view.search_focused() {
            screen.window.set_ime_allowed(self.view.search_focused());
        }
        self.pointer.active = None;
        screen.presented = None;
        self.view.draw(&mut self.frame);
        screen
            .window
            .set_title(&title(&self.profile, &self.frame, self.view));
        screen.window.request_redraw();
    }
}

pub fn run(
    profile: String,
    mode: WindowMode,
    view: &mut dyn WindowView,
    mut frame: Frame,
) -> Result<()> {
    let events = EventLoop::new()?;
    events.set_control_flow(ControlFlow::Wait);
    view.draw(&mut frame);
    let mut app = App {
        profile,
        mode,
        view,
        frame,
        scale_percent: 100,
        attempted_viewport: None,
        screen: None,
        pointer: Pointer::default(),
        more_batches: false,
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
            ("t", Shortcut::Contents),
            ("T", Shortcut::Contents),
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

    #[test]
    fn pointer_maps_exact_blit_pixels_and_rejects_both_gutters() {
        let mut frame = Frame::new(7, 5, 35).unwrap();
        for y in 0..5 {
            for x in 0..7 {
                frame.set_gray(x, y, (y * 7 + x) as u8);
            }
        }
        // Uneven downsampling, fractional scaling and a one-pixel viewport.
        for (w, h) in [(5, 7), (19, 8), (13, 19), (1, 1)] {
            let mut buffer = vec![0; w * h];
            let viewport = blit(&frame, &mut buffer, w, h);
            let hit = |x, y| viewport.point(&frame, PhysicalPosition::new(x, y));
            for (i, &pixel) in buffer.iter().enumerate() {
                let point = hit((i % w) as f64 + 0.99, (i / w) as f64 + 0.5);
                if pixel == 0x242424 {
                    assert_eq!(point, None);
                } else {
                    let (x, y) = point.unwrap();
                    assert_eq!(pixel, (u32::from(y) * 7 + u32::from(x)) * 0x010101);
                }
            }
            assert_eq!(hit(-0.1, 0.0), None);
            assert_eq!(hit(w as f64, 0.0), None);
            assert_eq!(hit(0.0, h as f64), None);
            assert_eq!(hit(f64::NAN, 0.0), None);
        }
    }

    #[test]
    fn mouse_and_touch_emit_one_release_gesture_and_cancel_on_exit() {
        use Source::*;
        use TouchPhase::*;
        let frame = Frame::new(480, 800, 384000).unwrap();
        let start = Instant::now();
        let mut pointer = Pointer::default();
        let a = Some((240, 300));
        let b = Some((50, 300));
        let mut send = |source, phase, point, ms| {
            pointer.contact(
                source,
                phase,
                point,
                start + Duration::from_millis(ms),
                &frame,
            )
        };
        assert_eq!(send(Mouse, Started, a, 0), None);
        assert_eq!(send(Mouse, Ended, a, 500), Some(Gesture::Hold(240, 300)));
        assert_eq!(send(Mouse, Ended, a, 510), None);
        send(Mouse, Started, a, 520);
        send(Mouse, Moved, None, 530);
        assert_eq!(send(Mouse, Ended, a, 540), None);
        send(Mouse, Started, a, 550);
        assert_eq!(
            send(Mouse, Ended, b, 600),
            Some(Gesture::Swipe(touch::Direction::Left))
        );
        send(Touch(1), Started, a, 610);
        send(Mouse, Started, a, 620);
        assert_eq!(send(Touch(1), Ended, a, 640), Some(Gesture::Tap(240, 300)));
        assert_eq!(send(Mouse, Ended, a, 650), None);
        send(Mouse, Started, a, 660);
        assert_eq!(send(Mouse, Ended, a, 670), None);
        send(Touch(1), Started, a, 680);
        send(Touch(2), Started, b, 690);
        assert_eq!(send(Touch(1), Ended, a, 700), None);
        assert_eq!(send(Touch(2), Ended, b, 710), None);
        send(Touch(3), Started, a, 720);
        assert_eq!(send(Touch(3), Cancelled, a, 730), None);
        send(Touch(4), Started, None, 740);
        assert_eq!(send(Touch(4), Ended, b, 750), None);
        send(Touch(5), Started, a, 760);
        pointer.cancel();
        assert_eq!(
            pointer.contact(Touch(5), Ended, a, start + Duration::from_secs(1), &frame),
            None
        );
    }

    #[test]
    fn returning_from_a_drag_cannot_tap_or_hold_but_swiping_still_works() {
        use TouchPhase::*;
        let frame = Frame::new(480, 800, 384000).unwrap();
        let start = Instant::now();
        for finger in [false, true] {
            let drag = |via, end, ms| {
                let mut pointer = Pointer::default();
                let mut send = |phase, x, elapsed| {
                    let source = if finger {
                        Source::Touch(1)
                    } else {
                        Source::Mouse
                    };
                    pointer.contact(
                        source,
                        phase,
                        Some((x, 140)),
                        start + Duration::from_millis(elapsed),
                        &frame,
                    )
                };
                send(Started, 240, 0);
                assert_eq!(send(Moved, via, 10), None);
                assert_eq!(send(Moved, end, 20), None);
                send(Ended, end, ms)
            };
            assert_eq!(drag(225, 240, 100), None);
            assert_eq!(drag(100, 241, 600), None);
            assert_eq!(drag(235, 240, 100), Some(Gesture::Tap(240, 140)));
            assert_eq!(
                drag(225, 100, 100),
                Some(Gesture::Swipe(touch::Direction::Left))
            );
        }
    }

    #[test]
    fn winit_events_target_only_the_last_presented_frame() {
        use winit::event::{DeviceId, Touch};

        let frame = Frame::new(480, 800, 384000).unwrap();
        let viewport = blit(&frame, &mut vec![0; 400 * 400], 400, 400);
        let mut pointer = Pointer::default();
        let device_id = DeviceId::dummy();
        let cursor = |x| WindowEvent::CursorMoved {
            device_id,
            position: PhysicalPosition::new(x, 70.0),
        };
        let click = |state| WindowEvent::MouseInput {
            device_id,
            state,
            button: MouseButton::Left,
        };
        let finger = |phase| {
            WindowEvent::Touch(Touch {
                device_id,
                phase,
                id: 4,
                location: PhysicalPosition::new(200.0, 70.0),
                force: None,
            })
        };
        let mut send = |event, ready: bool| {
            pointer.event(&event, ready.then_some(viewport), &frame, Instant::now())
        };
        send(cursor(200.0), true);
        send(click(ElementState::Pressed), false);
        assert_eq!(send(click(ElementState::Released), true), None);
        send(click(ElementState::Pressed), true);
        send(cursor(79.9), true); // Just inside the left letterbox.
        send(cursor(200.0), true);
        assert_eq!(send(click(ElementState::Released), true), None);
        let expected = Some(Gesture::Tap(240, 140));
        assert_eq!(send(click(ElementState::Pressed), true), None);
        assert_eq!(send(click(ElementState::Released), true), expected);
        assert_eq!(send(finger(TouchPhase::Started), true), None);
        assert_eq!(send(finger(TouchPhase::Ended), true), expected);
    }

    #[test]
    fn scale_percent_rounds_clamps_and_handles_invalid_factors() {
        assert_eq!(scale_percent(1.0), 100);
        assert_eq!(scale_percent(2.0), 200);
        assert_eq!(scale_percent(1.25), 125);
        assert_eq!(scale_percent(1.5), 150);
        assert_eq!(scale_percent(0.0), 100);
        assert_eq!(scale_percent(-2.0), 100);
        assert_eq!(scale_percent(f64::NAN), 100);
        assert_eq!(scale_percent(f64::INFINITY), 100);
        assert_eq!(scale_percent(0.25), 50);
        assert_eq!(scale_percent(8.0), 400);
    }

    #[test]
    fn blit_fast_path_matches_exact_gray8_pixels_at_native_size() {
        let mut frame = Frame::new(4, 3, 12).unwrap();
        for y in 0..3 {
            for x in 0..4 {
                frame.set_gray(x, y, (y * 4 + x) as u8 * 17);
            }
        }
        let mut output = vec![0; 12];
        let viewport = blit(&frame, &mut output, 4, 3);
        assert_eq!(
            (viewport.left, viewport.top, viewport.w, viewport.h),
            (0, 0, 4, 3)
        );
        for (i, &pixel) in output.iter().enumerate() {
            assert_eq!(pixel, (i as u32 * 17) * 0x010101);
        }
    }
}
