use crate::Result;
use sinopia_core::{Display, Frame, Input, View};
use softbuffer::{Context, Surface};
use std::{num::NonZeroU32, rc::Rc};
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::{ElementState, MouseButton, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key, NamedKey},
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

struct App<'a> {
    profile: String,
    view: &'a mut dyn View,
    frame: Frame,
    screen: Option<Screen>,
    cursor_x: Option<f64>,
    error: Option<Box<dyn std::error::Error>>,
}

fn title(profile: &str, frame: &Frame, view: &dyn View) -> String {
    if let Some(page) = view.page_number() {
        return format!(
            "Page {page}  •  {}",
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
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.screen.is_none() {
            match Screen::open(
                events,
                &title(&self.profile, &self.frame, self.view),
                &self.frame,
            ) {
                Ok(screen) => self.screen = Some(screen),
                Err(error) => {
                    self.error = Some(error);
                    events.exit();
                }
            }
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(screen) = &mut self.screen else {
            return;
        };
        let input = match event {
            WindowEvent::CloseRequested => return events.exit(),
            WindowEvent::Resized(_) => return screen.window.request_redraw(),
            WindowEvent::RedrawRequested => {
                if let Err(error) = screen.present(&self.frame) {
                    self.error = Some(error.into());
                    events.exit();
                }
                return;
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !event.repeat =>
            {
                match event.logical_key {
                    Key::Named(NamedKey::Escape) => return events.exit(),
                    Key::Named(NamedKey::ArrowRight) => Input::Next,
                    Key::Named(NamedKey::ArrowLeft) => Input::Previous,
                    _ => return,
                }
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
                if x < f64::from(screen.window.inner_size().width) / 2.0 {
                    Input::Previous
                } else {
                    Input::Next
                }
            }
            _ => return,
        };
        if self.view.handle(input) {
            self.view.render(&mut self.frame);
            screen
                .window
                .set_title(&title(&self.profile, &self.frame, self.view));
            screen.window.request_redraw();
        }
    }
}

pub fn run(profile: String, view: &mut dyn View, frame: Frame) -> Result<()> {
    let events = EventLoop::new()?;
    events.set_control_flow(ControlFlow::Wait);
    let mut app = App {
        profile,
        view,
        frame,
        screen: None,
        cursor_x: None,
        error: None,
    };
    events.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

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
