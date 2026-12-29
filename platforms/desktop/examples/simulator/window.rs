//! Native simulator. Winit and softbuffer stay on the calling thread.
mod pointer;
#[cfg(test)]
mod tests;
mod view;
mod worker;

use crate::{Device, Key};
use sinopia_core::Frame;
use softbuffer::{Context, Surface};
use std::{
    io,
    num::NonZeroU32,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};
use view::{Labels, Layout};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalSize},
    event::{Ime, MouseButton, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key as LogicalKey, ModifiersState, NamedKey},
    window::{CursorIcon, ImePurpose, Window, WindowId},
};
use worker::{Controls, Event};

// Native display errors can contain non-Send platform handles.
fn native(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

pub fn open(
    device: Device,
    root: PathBuf,
    delay: Duration,
    demo: Option<Vec<Key>>,
) -> io::Result<()> {
    let events = EventLoop::<Event>::with_user_event()
        .build()
        .map_err(native)?;
    let proxy = events.create_proxy();
    let scripted = demo.is_some();
    let (controls, worker) = worker::start_with_idle(
        device == Device::X4Daily && !scripted,
        move |event| proxy.send_event(event).is_ok(),
        move |display, keys| {
            if let Some(commands) = demo {
                crate::replay::drive(device, &root, display, commands)
            } else {
                crate::run(device, &root, display, keys)
            }
        },
    )?;
    let mut app = App {
        device,
        delay,
        controls,
        screen: None,
        frames: Frames::default(),
        error: None,
        finished: false,
    };
    let result = events.run_app(&mut app).map_err(native);
    // Never join with a live input or display acknowledgement sender, even
    // if creation failed or the OS stopped the event loop unexpectedly.
    let error = app.error.take();
    let interrupted = scripted && !app.finished;
    #[cfg(feature = "networking")]
    crate::connected::cancel();
    drop(app);
    let adapter = worker
        .join()
        .map_err(|_| io::Error::other("Simulator worker panicked"))?;
    result?;
    error.map_or(adapter, Err)?;
    if interrupted {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Window closed during demo",
        ));
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Press(Key),
    Text,
    Quit,
}

fn editing() -> bool {
    #[cfg(feature = "networking")]
    return crate::EDITING.load(std::sync::atomic::Ordering::Acquire);
    #[cfg(not(feature = "networking"))]
    false
}

fn keyboard(device: Device, key: &LogicalKey, editing: bool) -> Option<Action> {
    Some(Action::Press(match key {
        LogicalKey::Named(NamedKey::ArrowUp) => Key::Up,
        LogicalKey::Named(NamedKey::ArrowDown) => Key::Down,
        LogicalKey::Named(NamedKey::ArrowLeft) if device.is_kindle() => Key::Left,
        LogicalKey::Named(NamedKey::ArrowRight) if device.is_kindle() => Key::Right,
        LogicalKey::Named(NamedKey::ArrowLeft) => Key::Up,
        LogicalKey::Named(NamedKey::ArrowRight) => Key::Down,
        LogicalKey::Named(NamedKey::Enter) => Key::Select,
        LogicalKey::Named(NamedKey::Home) if device == Device::X4Daily => Key::Home,
        LogicalKey::Character(c) if device == Device::X4Daily && c.eq_ignore_ascii_case("p") => {
            Key::Power
        }
        LogicalKey::Named(NamedKey::Escape) => Key::Back,
        LogicalKey::Named(NamedKey::Backspace | NamedKey::Delete) if editing => Key::Erase,
        // Never fall through to a shortcut when a field has keyboard focus.
        _ if editing => return Some(Action::Text),
        LogicalKey::Character(c)
            if matches!(device, Device::X4Pro | Device::X4Daily) && c.eq_ignore_ascii_case("s") =>
        {
            Key::Sleep
        }
        LogicalKey::Character(c)
            if matches!(device, Device::X4Pro | Device::X4Daily) && c.eq_ignore_ascii_case("w") =>
        {
            Key::Wake
        }
        #[cfg(feature = "networking")]
        LogicalKey::Character(c) if device != Device::X4Daily && c.eq_ignore_ascii_case("c") => {
            Key::Connect
        }
        LogicalKey::Character(c) if c.eq_ignore_ascii_case("m") => Key::Menu,
        LogicalKey::Character(c) if c.eq_ignore_ascii_case("q") => return Some(Action::Quit),
        _ => return None,
    }))
}

fn type_text(controls: &Controls, text: &str) -> io::Result<()> {
    for ch in text.chars() {
        if !ch.is_control() && !matches!(ch, '\u{2028}' | '\u{2029}') {
            controls.press(Key::Text(ch), true)?;
        }
    }
    Ok(())
}

fn typed<'a>(key: &'a LogicalKey, text: Option<&'a str>, modifiers: ModifiersState) -> &'a str {
    // Prefer the OS keyboard layout and dead-key output. AltGr can present
    // as Ctrl+Alt. Never turn clipboard shortcuts into literal letters.
    if modifiers.super_key() || (modifiers.control_key() && !modifiers.alt_key()) {
        return "";
    }
    text.or_else(|| key.to_text()).unwrap_or_default()
}

fn title(device: Device, editing: bool) -> String {
    if editing {
        return format!(
            "Sinopia · {}   BookOrbit · Enter select · Esc back",
            device.name()
        );
    }
    let menu = if device.is_kindle() { "menu" } else { "tools" };
    let navigation = if cfg!(feature = "networking") {
        "C BookOrbit"
    } else {
        "Arrows"
    };
    if device == Device::X4Daily {
        return "Sinopia · Offline X4 Pro   Home · P power · M light · Q quit".into();
    }
    if device == Device::X4Pro {
        return format!("Sinopia · x4-pro   {navigation} · S sleep · W wake · M tools · Q quit");
    }
    format!(
        "Sinopia · {}   {navigation} · Enter select · Esc back · M {menu} · Q quit",
        device.name()
    )
}

struct Screen {
    window: Rc<Window>,
    surface: Surface<Rc<Window>, Rc<Window>>,
    labels: Labels,
    pointer: pointer::Pointer,
    hover: Option<Key>,
    hidden: bool,
    editing: bool,
    modifiers: ModifiersState,
}

impl Screen {
    fn new(events: &ActiveEventLoop, device: Device) -> io::Result<Self> {
        let (width, mut height) = match device {
            Device::Waveshare => (800, 536),
            Device::X4Pro | Device::X4Daily => (480, 856),
            Device::Pw5 | Device::Pw6 => (540, 776),
        };
        // Leave space for native window decorations and the system taskbar.
        // Wayland may not designate a primary monitor.
        if let Some(monitor) = events.primary_monitor() {
            let logical = monitor.size().to_logical::<u32>(monitor.scale_factor());
            height = height.min(logical.height * 9 / 10);
        }
        let attrs = Window::default_attributes()
            .with_title(title(device, false))
            .with_inner_size(LogicalSize::new(width, height))
            .with_min_inner_size(LogicalSize::new(336, 240));
        let window = Rc::new(events.create_window(attrs).map_err(native)?);
        let context = Context::new(window.clone()).map_err(native)?;
        let surface = Surface::new(&context, window.clone()).map_err(native)?;
        Ok(Self {
            window,
            surface,
            labels: Labels::default(),
            pointer: pointer::Pointer::default(),
            hover: None,
            hidden: false,
            editing: false,
            modifiers: ModifiersState::empty(),
        })
    }

    fn hover(&mut self, key: Option<Key>) {
        if self.hover != key {
            self.hover = key;
            self.window.set_cursor(if key.is_some() {
                CursorIcon::Pointer
            } else {
                CursorIcon::Default
            });
            self.window.request_redraw();
        }
    }

    fn draw(
        &mut self,
        layout: &Layout,
        frame: Option<&Frame>,
        (w, h): (NonZeroU32, NonZeroU32),
    ) -> io::Result<()> {
        self.surface.resize(w, h).map_err(native)?;
        let mut buffer = self.surface.buffer_mut().map_err(native)?;
        layout.draw(&mut buffer, frame, self.hover, &mut self.labels)?;
        self.window.pre_present_notify();
        buffer.present().map_err(native)?;
        self.pointer.presented(*layout, frame);
        Ok(())
    }
}

#[derive(Default)]
struct Frames {
    visible: Option<Frame>,
    pending: Option<Frame>,
    due: Option<Instant>,
    retry: Option<Instant>,
}

impl Frames {
    fn schedule(&mut self, now: Instant, visible: bool, redraw: impl FnOnce()) -> ControlFlow {
        if !visible || self.pending.is_none() {
            return ControlFlow::Wait;
        }
        if let Some(deadline) = self.due.or(self.retry)
            && deadline > now
        {
            return ControlFlow::WaitUntil(deadline);
        }
        // AppKit can coalesce a request during a burst of consecutive frames.
        // Retry only while a visible window owes the worker a presentation.
        // Only redraw() can acknowledge it. Keep this separate from the
        // simulated delay so a real expose can present immediately.
        self.due = None;
        let retry = now + Duration::from_millis(250);
        self.retry = Some(retry);
        redraw();
        ControlFlow::WaitUntil(retry)
    }

    // Native exposes before the deadline repaint the last successful frame.
    // Neither exposes nor zero-size windows may release the adapter.
    fn redraw(
        &mut self,
        size: PhysicalSize<u32>,
        controls: &Controls,
        draw: impl FnOnce(Option<&Frame>, (NonZeroU32, NonZeroU32)) -> io::Result<()>,
    ) -> io::Result<()> {
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return Ok(());
        };
        if self.due.is_none() && self.pending.is_some() {
            draw(self.pending.as_ref(), (w, h))?;
            self.visible = self.pending.take();
            self.retry = None;
            controls.presented()
        } else {
            draw(self.visible.as_ref(), (w, h))
        }
    }
}

struct App {
    finished: bool,
    device: Device,
    delay: Duration,
    controls: Controls,
    screen: Option<Screen>,
    frames: Frames,
    error: Option<io::Error>,
}

impl ApplicationHandler<Event> for App {
    fn suspended(&mut self, _: &ActiveEventLoop) {
        if let Some(screen) = &mut self.screen {
            screen.hidden = true;
            screen.pointer.invalidate();
            screen.pointer.focus_lost();
        }
    }

    fn resumed(&mut self, events: &ActiveEventLoop) {
        if let Some(screen) = &mut self.screen {
            screen.hidden = false;
            screen.window.request_redraw();
            return;
        }
        match Screen::new(events, self.device) {
            Ok(screen) => {
                screen.window.request_redraw();
                self.screen = Some(screen);
            }
            Err(error) => {
                self.error = Some(error);
                events.exit();
            }
        }
    }

    fn user_event(&mut self, events: &ActiveEventLoop, event: Event) {
        match event {
            Event::Finished => {
                self.finished = true;
                events.exit();
            }
            Event::Refresh(frame) => {
                if let Some(screen) = &mut self.screen {
                    screen.pointer.invalidate();
                }
                let now = Instant::now();
                self.frames.pending = Some(frame);
                self.frames.due = Some(now.checked_add(self.delay).unwrap_or(now));
            }
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        let visible = self.screen.as_ref().filter(|screen| {
            let size = screen.window.inner_size();
            !screen.hidden && size.width != 0 && size.height != 0
        });
        let flow = self.frames.schedule(Instant::now(), visible.is_some(), || {
            if let Some(screen) = visible {
                screen.window.request_redraw();
            }
        });
        events.set_control_flow(flow);
    }

    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(screen) = &mut self.screen else {
            return;
        };
        if events.exiting() || id != screen.window.id() {
            return;
        }
        let size = screen.window.inner_size();
        let layout = Layout::new(self.device, size, screen.window.scale_factor());
        screen.pointer.check_layout(layout);
        let ticket = || {
            if screen.hidden || self.frames.pending.is_some() {
                return None;
            }
            self.controls.ticket()
        };
        let editing = editing();
        if editing != screen.editing {
            screen.editing = editing;
            screen.window.set_title(&title(self.device, editing));
            // Fields may contain passwords. Do not request predictive input.
            screen.window.set_ime_purpose(ImePurpose::Password);
            screen.window.set_ime_allowed(editing);
        }
        let result = match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => return events.exit(),
            WindowEvent::ModifiersChanged(modifiers) => {
                screen.modifiers = modifiers.state();
                return;
            }
            WindowEvent::Ime(Ime::Commit(text)) if editing => type_text(&self.controls, &text),
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if event.state.is_pressed() => {
                match keyboard(self.device, &event.logical_key, editing) {
                    Some(Action::Text) => type_text(
                        &self.controls,
                        typed(&event.logical_key, event.text.as_deref(), screen.modifiers),
                    ),
                    Some(Action::Press(key)) if !event.repeat || key == Key::Erase => {
                        self.controls.press(key, editing)
                    }
                    Some(Action::Quit) if !event.repeat => return events.exit(),
                    _ => return,
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                screen.pointer.cursor(Some(position));
                return screen.hover(layout.hit(position));
            }
            WindowEvent::Focused(false) => {
                screen.modifiers = ModifiersState::empty();
                screen.pointer.focus_lost();
                return screen.hover(None);
            }
            WindowEvent::CursorLeft { .. } => {
                screen.pointer.cursor(None);
                return screen.hover(None);
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } => screen
                .pointer
                .mouse(state, ticket(), Instant::now())
                .map_or(Ok(()), |key| self.controls.press(key, editing)),
            WindowEvent::Touch(touch) => screen
                .pointer
                .touch(
                    touch.id,
                    touch.phase,
                    touch.location,
                    ticket(),
                    Instant::now(),
                )
                .map_or(Ok(()), |key| self.controls.press(key, editing)),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                screen.pointer.invalidate();
                screen.pointer.cursor(None);
                screen.hover(None);
                return screen.window.request_redraw();
            }
            WindowEvent::Occluded(hidden) => {
                screen.hidden = hidden;
                screen.pointer.invalidate();
                screen.pointer.focus_lost();
                if !hidden {
                    screen.window.request_redraw();
                }
                return;
            }
            WindowEvent::RedrawRequested if !screen.hidden => {
                self.frames
                    .redraw(size, &self.controls, |frame, dimensions| {
                        screen.draw(&layout, frame, dimensions)
                    })
            }
            _ => return,
        };
        if let Err(error) = result {
            self.error = Some(error);
            events.exit();
        }
    }
}
