//! Native simulator. Winit and softbuffer stay on the calling thread.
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
    event::{ElementState, MouseButton, TouchPhase, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key as LogicalKey, NamedKey},
    window::{CursorIcon, Window, WindowId},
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
    let (controls, worker) = worker::start(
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
    Quit,
}

fn keyboard(device: Device, key: &LogicalKey) -> Option<Action> {
    Some(Action::Press(match key {
        LogicalKey::Named(NamedKey::ArrowUp) => Key::Up,
        LogicalKey::Named(NamedKey::ArrowDown) => Key::Down,
        LogicalKey::Named(NamedKey::ArrowLeft) if device.is_kindle() => Key::Left,
        LogicalKey::Named(NamedKey::ArrowRight) if device.is_kindle() => Key::Right,
        LogicalKey::Named(NamedKey::ArrowLeft) => Key::Up,
        LogicalKey::Named(NamedKey::ArrowRight) => Key::Down,
        LogicalKey::Named(NamedKey::Enter) => Key::Select,
        LogicalKey::Named(NamedKey::Escape) => Key::Back,
        #[cfg(feature = "networking")]
        LogicalKey::Character(c) if c.eq_ignore_ascii_case("c") => Key::Connect,
        LogicalKey::Character(c) if c.eq_ignore_ascii_case("m") => Key::Menu,
        LogicalKey::Character(c) if c.eq_ignore_ascii_case("q") => return Some(Action::Quit),
        _ => return None,
    }))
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
    format!(
        "Sinopia · {}   {navigation} · Enter select · Esc back · M {menu} · Q quit",
        device.name()
    )
}

struct Screen {
    window: Rc<Window>,
    surface: Surface<Rc<Window>, Rc<Window>>,
    labels: Labels,
    hover: Option<Key>,
    hidden: bool,
}

impl Screen {
    fn new(events: &ActiveEventLoop, device: Device) -> io::Result<Self> {
        let (width, mut height) = match device {
            Device::Waveshare => (800, 536),
            Device::X4Pro => (480, 856),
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
            hover: None,
            hidden: false,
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
        buffer.present().map_err(native)
    }
}

#[derive(Default)]
struct Frames {
    visible: Option<Frame>,
    pending: Option<Frame>,
    due: Option<Instant>,
}

impl Frames {
    fn schedule(&mut self, now: Instant, redraw: impl FnOnce()) -> ControlFlow {
        if let Some(due) = self.due {
            if due > now {
                return ControlFlow::WaitUntil(due);
            }
            self.due = None;
            redraw();
        }
        ControlFlow::Wait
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
                let now = Instant::now();
                self.frames.pending = Some(frame);
                self.frames.due = Some(now.checked_add(self.delay).unwrap_or(now));
            }
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        let flow = self.frames.schedule(Instant::now(), || {
            if let Some(screen) = &self.screen {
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
        match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => events.exit(),
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if event.state.is_pressed() && !event.repeat => {
                match keyboard(self.device, &event.logical_key) {
                    Some(Action::Press(key)) => self.controls.press(key),
                    Some(Action::Quit) => events.exit(),
                    None => {}
                }
            }
            WindowEvent::CursorMoved { position, .. } => screen.hover(layout.hit(position)),
            WindowEvent::CursorLeft { .. } | WindowEvent::Focused(false) => screen.hover(None),
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state: ElementState::Pressed,
                ..
            } => {
                if let Some(key) = screen.hover {
                    self.controls.press(key);
                }
            }
            WindowEvent::Touch(touch) if touch.phase == TouchPhase::Started => {
                if let Some(key) = layout.hit(touch.location) {
                    self.controls.press(key);
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                screen.hover(None);
                screen.window.request_redraw();
            }
            WindowEvent::Occluded(hidden) => {
                screen.hidden = hidden;
                if !hidden {
                    screen.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested if !screen.hidden => {
                if let Err(error) = self
                    .frames
                    .redraw(size, &self.controls, |frame, dimensions| {
                        screen.draw(&layout, frame, dimensions)
                    })
                {
                    self.error = Some(error);
                    events.exit();
                }
            }
            _ => {}
        }
    }
}
