#[cfg(target_os = "macos")]
pub(crate) mod accessibility;
#[cfg(target_os = "macos")]
mod macos;

use crate::Result;
use sinopia_core::{
    Card, Frame, Input, PixelFormat, View,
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
    event::{ElementState, Ime, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent},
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
    presented: Option<Presented>,
    #[cfg(target_os = "macos")]
    appearance: Option<(PhysicalSize<u32>, [u32; 256])>,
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
            #[cfg(target_os = "macos")]
            appearance: None,
        })
    }
}

impl Screen {
    fn present(
        &mut self,
        frame: &Frame,
        view: &dyn WindowView,
    ) -> std::result::Result<(), softbuffer::SoftBufferError> {
        self.presented = None;
        let size = self.window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return Ok(());
        };
        self.surface.resize(w, h)?;
        let mut buffer = self.surface.buffer_mut()?;
        let (width, height) = (size.width as usize, size.height as usize);
        #[cfg(target_os = "macos")]
        let viewport = match &self.appearance {
            Some((page, palette)) => {
                macos::paint(frame, &mut buffer, width, height, *page, palette)
            }
            None => blit(frame, &mut buffer, width, height),
        };
        #[cfg(not(target_os = "macos"))]
        let viewport = blit(frame, &mut buffer, width, height);
        let default_colors = (0xfaf9f7, 0x22242a);
        #[cfg(target_os = "macos")]
        let (paper, ink) = self
            .appearance
            .as_ref()
            .map_or(default_colors, |(_, colors)| (colors[255], colors[0]));
        #[cfg(not(target_os = "macos"))]
        let (paper, ink) = default_colors;
        let input = view.paint_window(&mut buffer, width, paper, ink, viewport);
        view.paint_color(
            frame,
            &mut buffer,
            width,
            (viewport.left, viewport.top, viewport.w, viewport.h),
        );
        buffer.present()?;
        self.presented = Some(Presented {
            page: viewport,
            input,
        });
        Ok(())
    }
}

// Keep the panel fixed when resizing the host window. Nearest-neighbor
// sampling preserves the panel's gray values, including on Retina displays.
#[derive(Clone, Copy)]
pub struct Viewport {
    frame_h: usize,
    left: usize,
    top: usize,
    w: usize,
    h: usize,
}

/// Input coordinates for the last successfully presented surface. Compact
/// menus live in the book frame. Desktop panels paint in physical window pixels.
#[derive(Clone, Copy)]
pub enum InputSpace {
    Page,
    Window(usize, usize),
}

impl InputSpace {
    pub fn window(pixels: &[u32], width: usize) -> Self {
        Self::Window(width, pixels.len() / width)
    }
}

#[derive(Clone, Copy)]
struct Presented {
    page: Viewport,
    input: InputSpace,
}

impl Viewport {
    pub fn window_y(self, y: usize) -> usize {
        self.top + (y * self.h).div_ceil(self.frame_h)
    }

    pub fn page_point(self, frame: &Frame, x: u16, y: u16) -> Option<(u16, u16)> {
        self.point(frame, PhysicalPosition::new(x.into(), y.into()))
    }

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
            frame_h: fh,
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
    Viewport {
        left,
        top,
        w,
        h,
        frame_h: fh,
    }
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
    selecting: bool,
    fingers: usize,
    last_touch: Option<Instant>,
}

impl Pointer {
    fn cancel(&mut self) {
        self.cursor = None;
        self.active = None;
        self.selecting = false;
        self.fingers = 0;
    }

    // Only a mouse drag that starts on a word consumes the page gesture.
    // If the first move crosses a line gap, still try selecting the start.
    fn drag(&mut self, to: (u16, u16), mut select: impl FnMut(ReaderAction) -> bool) -> bool {
        let Some(Contact {
            source: Source::Mouse,
            start,
            ..
        }) = self.active.as_ref()
        else {
            return false;
        };
        let start = *start;
        if !self.selecting && start.0.abs_diff(to.0).max(start.1.abs_diff(to.1)) < 6 {
            return false;
        }
        if select(ReaderAction::Drag(start, to))
            || (!self.selecting && select(ReaderAction::Drag(start, start)))
        {
            self.selecting = true;
            return true;
        }
        false
    }

    fn event(
        &mut self,
        event: &WindowEvent,
        presented: Option<Presented>,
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
        if self.selecting
            && source == Source::Mouse
            && matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled)
        {
            self.selecting = false;
            self.active = None;
            return None;
        }
        let (point, size) = match presented {
            Some(Presented {
                input: InputSpace::Window(w, h),
                ..
            }) => {
                let point = position.and_then(|p| {
                    if p.x >= 0. && p.y >= 0. && p.x < w as f64 && p.y < h as f64 {
                        Some((
                            u16::try_from(p.x as usize).ok()?,
                            u16::try_from(p.y as usize).ok()?,
                        ))
                    } else {
                        None
                    }
                });
                (point, (w, h))
            }
            _ => (
                position.and_then(|p| presented?.page.point(frame, p)),
                (frame.width(), frame.height()),
            ),
        };
        self.contact(source, phase, point, now, size)
    }

    fn contact(
        &mut self,
        source: Source,
        phase: TouchPhase,
        point: Option<(u16, u16)>,
        now: Instant,
        size: (usize, usize),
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
            size.0,
            size.1,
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

/// Replay a mouse click through presentation and winit at the specified
/// physical window size. The book is centred above the reserved footer.
#[cfg(test)]
pub(crate) fn window_click(
    view: &mut dyn WindowView,
    frame: &Frame,
    (width, height): (usize, usize),
    x: u16,
    y: u16,
) -> Change {
    let mut pixels = vec![0; width * height];
    #[cfg(target_os = "macos")]
    let page = macos::paint(
        frame,
        &mut pixels,
        width,
        height,
        PhysicalSize::new(frame.width() as u32, frame.height() as u32),
        &appearance::Theme::Paper.palette(false),
    );
    #[cfg(not(target_os = "macos"))]
    let page = Viewport {
        frame_h: frame.height(),
        left: (width - frame.width()) / 2,
        top: 0,
        w: frame.width(),
        h: frame.height(),
    };
    let input = view.paint_window(&mut pixels, width, 0xfaf9f7, 0x22242a, page);
    let presented = Some(Presented { page, input });
    let mut pointer = Pointer::default();
    let device_id = winit::event::DeviceId::dummy();
    let now = Instant::now();
    let mut send = |event| pointer.event(&event, presented, frame, now);
    let button = |state| WindowEvent::MouseInput {
        device_id,
        state,
        button: MouseButton::Left,
    };
    send(WindowEvent::CursorMoved {
        device_id,
        position: PhysicalPosition::new(x.into(), y.into()),
    });
    assert_eq!(send(button(ElementState::Pressed)), None);
    send(button(ElementState::Released)).map_or(Change::None, |g| view.touch(g, frame))
}

const SCROLL_THRESHOLD: f64 = 48.0;
const SCROLL_COOLDOWN: Duration = Duration::from_millis(250);

#[derive(Default)]
struct ScrollWheel {
    accum: f64,
    last_turn: Option<Instant>,
}

impl ScrollWheel {
    fn reset(&mut self) {
        self.accum = 0.0;
    }

    fn event(
        &mut self,
        delta: MouseScrollDelta,
        phase: TouchPhase,
        scale_factor: f64,
        now: Instant,
    ) -> Option<Input> {
        if phase == TouchPhase::Cancelled {
            self.accum = 0.0;
            return None;
        }
        if phase == TouchPhase::Started {
            self.accum = 0.0;
        }
        let ended = phase == TouchPhase::Ended;
        if self
            .last_turn
            .is_some_and(|last| now.duration_since(last) < SCROLL_COOLDOWN)
        {
            self.accum = 0.0;
            return None;
        }
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        let (dx, dy) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (
                f64::from(x) * SCROLL_THRESHOLD,
                f64::from(y) * SCROLL_THRESHOLD,
            ),
            MouseScrollDelta::PixelDelta(pos) => (pos.x / scale, pos.y / scale),
        };
        if !dx.is_finite() || !dy.is_finite() {
            if ended {
                self.accum = 0.0;
            }
            return None;
        }
        let primary = if dy.abs() >= dx.abs() { dy } else { dx };
        if primary == 0.0 {
            if ended {
                self.accum = 0.0;
            }
            return None;
        }
        if (self.accum > 0.0 && primary < 0.0) || (self.accum < 0.0 && primary > 0.0) {
            self.accum = 0.0;
        }
        self.accum += primary;
        let turn = if self.accum <= -SCROLL_THRESHOLD {
            self.accum = 0.0;
            self.last_turn = Some(now);
            Some(Input::Next)
        } else if self.accum >= SCROLL_THRESHOLD {
            self.accum = 0.0;
            self.last_turn = Some(now);
            Some(Input::Previous)
        } else {
            None
        };
        if ended {
            self.accum = 0.0;
        }
        turn
    }
}

#[cfg(any(target_os = "macos", test))]
mod appearance;

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, PartialEq, Eq)]
pub struct ReadingStatus {
    pub chapter: String,
    pub page: usize,
    pub pages: Option<usize>,
    pub chapter_number: Option<usize>,
    pub chapter_count: Option<usize>,
    pub book_permille: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoteEdit {
    SelectAll,
    #[cfg(target_os = "macos")]
    SelectRange(usize, usize),
    #[cfg(target_os = "macos")]
    DeleteSelection,
    Copy,
    Cut,
    Undo,
    Redo,
    Move {
        key: NamedKey,
        extend: bool,
        word: bool,
    },
    DeleteWord(Input),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReaderAction {
    EditNote(NoteEdit),
    Find,
    Match(Input),
    Bookmark,
    Marks,
    PassageFilter(sinopia_device::annotations::Filter),
    Remove,
    Advanced,
    Copy,
    Select,
    Extend(Input),
    Drag((u16, u16), (u16, u16)),
    Highlight,
    History(Input),
}

#[derive(Default)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct ReaderTools {
    pub illustration: bool,
    pub unsaved: bool,
    pub selection: bool,
    pub bookmarked: bool,
    pub previous: bool,
    pub next: bool,
    pub matches: bool,
    pub title: Option<&'static str>,
    pub notice: Option<&'static str>,
}

pub enum Departure {
    Back,
    Quit,
    Open(PathBuf),
}

pub trait WindowView {
    #[cfg(target_os = "macos")]
    fn accessible_page(&self, _frame: &Frame) -> accessibility::Page {
        accessibility::Page::default()
    }

    #[cfg(target_os = "macos")]
    fn accessible_open(&mut self, _index: usize, _frame: &Frame) -> Change {
        Change::None
    }

    #[cfg(target_os = "macos")]
    fn reopen_last(&mut self, _frame: &Frame) -> Change {
        Change::None
    }

    #[cfg(any(target_os = "macos", test))]
    fn notebook_open(&self) -> bool {
        false
    }
    #[cfg(any(target_os = "macos", test))]
    fn exporting_notebook(&self) -> bool {
        false
    }
    // The library returns None while its snapshot is being written.
    // The reader can resolve preview-only quotations only while open.
    #[cfg(any(target_os = "macos", test))]
    fn start_notebook_export(&mut self, path: &std::path::Path) -> std::io::Result<Option<usize>> {
        crate::notebook_export::save(self, path).map(Some)
    }
    #[cfg(any(target_os = "macos", test))]
    fn notebook_export(&self, _file: &mut std::fs::File) -> std::io::Result<usize> {
        Err(std::io::Error::other("Open the notebook first."))
    }
    #[cfg(target_os = "macos")]
    fn recovery_title(&self, _id: sinopia_core::BookId) -> Option<&str> {
        None
    }
    #[cfg(target_os = "macos")]
    fn notes_recovered(&mut self) {}
    #[cfg(target_os = "macos")]
    fn take_notebook_export(&mut self) -> bool {
        false
    }
    fn notebook_jump(
        &mut self,
        _book: sinopia_core::BookId,
        _position: sinopia_core::ReadingPosition,
    ) -> bool {
        false
    }
    fn prepare_leave(&mut self, _why: Departure) -> bool {
        true
    }
    fn take_departure(&mut self) -> Option<Departure> {
        None
    }
    fn cancel_leave(&mut self) {}
    #[cfg(feature = "networking")]
    fn confirm_restore(&mut self) {}

    fn edit_sources(
        &mut self,
        _edit: crate::library::sources::Edit,
    ) -> std::result::Result<(), &'static str> {
        Err("Open a library first")
    }
    #[cfg(target_os = "macos")]
    fn library_sources(&self) -> Option<&crate::library::sources::Sources> {
        None
    }
    #[cfg(target_os = "macos")]
    fn current_book(&self) -> Option<(&std::path::Path, sinopia_core::BookId)> {
        None
    }
    #[cfg(target_os = "macos")]
    fn book_added(
        &mut self,
        _path: &std::path::Path,
        _id: sinopia_core::BookId,
    ) -> std::result::Result<(), &'static str> {
        Ok(())
    }

    fn layout_shelf(&mut self, _frame: &Frame, _scale: u16) {}
    fn paint_color(
        &self,
        _frame: &Frame,
        _output: &mut [u32],
        _stride: usize,
        _viewport: (usize, usize, usize, usize),
    ) {
    }
    fn paint_window(
        &self,
        _pixels: &mut [u32],
        _width: usize,
        _paper: u32,
        _ink: u32,
        _page: Viewport,
    ) -> InputSpace {
        InputSpace::Page
    }

    #[cfg(test)]
    fn paint_shelf(&self, pixels: &mut [u32], width: usize, paper: u32, ink: u32) {
        let page = Viewport {
            frame_h: pixels.len() / width,
            left: 0,
            top: 0,
            w: width,
            h: pixels.len() / width,
        };
        self.paint_window(pixels, width, paper, ink, page);
    }

    #[cfg(feature = "networking")]
    fn sync_anchor(&self) -> Option<sinopia_core::ReadingPosition> {
        None
    }
    #[cfg(feature = "networking")]
    fn sync_status(&self) -> Option<crate::handoff::Status> {
        None
    }
    #[cfg(feature = "networking")]
    fn handoff(&mut self) -> Option<&mut crate::handoff::Handoff> {
        None
    }
    fn reader_tools(&self) -> ReaderTools {
        ReaderTools::default()
    }
    #[cfg(target_os = "macos")]
    fn welcome_focus(&self) -> Option<usize> {
        None
    }
    #[cfg(target_os = "macos")]
    fn library_folder(&self) -> Option<&std::path::Path> {
        None
    }
    #[cfg(target_os = "macos")]
    fn book_name(&self) -> Option<String> {
        None
    }
    #[cfg(target_os = "macos")]
    fn native_back(&mut self, frame: &Frame) -> Change {
        self.command(Command::Back, frame)
    }
    #[cfg(any(target_os = "macos", test))]
    fn reading_status(&self) -> Option<ReadingStatus> {
        None
    }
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
    fn service_title(&self) -> Option<String> {
        None
    }
    fn shortcut(&mut self, _key: Shortcut, _frame: &Frame) -> Change {
        Change::None
    }
    /// Process one pending batch between input events. Stop polling when idle.
    fn advance(&mut self) -> bool {
        false
    }
    /// Process one pending batch with frame access (for actions that may open a book).
    fn advance_with_frame(&mut self, _frame: &Frame) -> bool {
        self.advance()
    }
    /// Watch only an idle, visible shelf. Return now to redraw a changed
    /// library or a future deadline for the next metadata batch.
    fn watch_library(&mut self, _now: Instant) -> Option<Instant> {
        None
    }

    /// Whether a background worker is still running and needs periodic polling.
    fn pending_work(&self) -> bool {
        false
    }
    #[cfg(feature = "networking")]
    fn restore_position(
        &mut self,
        _book: sinopia_core::BookId,
        _position: sinopia_core::ReadingPosition,
    ) -> bool {
        false
    }
    fn search_focused(&self) -> bool {
        false
    }
    fn search_key(&mut self, _key: &Key, _frame: &Frame) -> Change {
        Change::None
    }
    fn paste_text(&mut self, text: &str, frame: &Frame) -> Change {
        self.search_key(&paste_query(text), frame)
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
    Details,
    Collections,
    Devices,
    GoTo,
    #[cfg(target_os = "macos")]
    ReaderFolder(PathBuf),
    #[cfg(all(target_os = "macos", feature = "networking"))]
    PendingFile(PathBuf),
    Grid,
    List,
    Continue,
    Reader(ReaderAction),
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
    Notebook,
    References,
    Opds,
    Sync,
    ZoomIn,
    ZoomOut,
    ZoomReset,
}

fn zoom_shortcut(key: &Key) -> Option<Shortcut> {
    match key {
        Key::Character(k) if k == "+" || k == "=" => Some(Shortcut::ZoomIn),
        Key::Character(k) if k == "-" || k == "_" => Some(Shortcut::ZoomOut),
        Key::Character(k) if k == "0" => Some(Shortcut::ZoomReset),
        _ => None,
    }
}

fn shortcut(key: &Key) -> Option<Shortcut> {
    match key {
        Key::Named(NamedKey::Tab) => Some(Shortcut::Order),
        Key::Character(k) if k == "1" => Some(Shortcut::Grid),
        Key::Character(k) if k == "2" => Some(Shortcut::List),
        Key::Character(k) if k.eq_ignore_ascii_case("i") => Some(Shortcut::Details),
        Key::Character(k) if k.eq_ignore_ascii_case("e") => Some(Shortcut::Devices),
        Key::Character(k) if k.eq_ignore_ascii_case("j") => Some(Shortcut::Collections),
        Key::Character(k) if k.eq_ignore_ascii_case("u") => Some(Shortcut::Continue),
        Key::Named(NamedKey::Backspace | NamedKey::Delete) => {
            Some(Shortcut::Reader(ReaderAction::Remove))
        }
        Key::Character(k) if k.eq_ignore_ascii_case("b") => {
            Some(Shortcut::Reader(ReaderAction::Bookmark))
        }
        Key::Character(k) if k.eq_ignore_ascii_case("m") => {
            Some(Shortcut::Reader(ReaderAction::Marks))
        }
        Key::Character(k) if k.eq_ignore_ascii_case("h") => {
            Some(Shortcut::Reader(ReaderAction::Highlight))
        }
        Key::Character(k) if k.eq_ignore_ascii_case("l") => {
            Some(Shortcut::Reader(ReaderAction::Advanced))
        }
        Key::Character(k) if k.eq_ignore_ascii_case("g") => {
            Some(Shortcut::Reader(ReaderAction::Match(Input::Next)))
        }
        Key::Character(k) if k == "[" => {
            Some(Shortcut::Reader(ReaderAction::History(Input::Previous)))
        }
        Key::Character(k) if k == "]" => Some(Shortcut::Reader(ReaderAction::History(Input::Next))),
        Key::Character(k) if k.eq_ignore_ascii_case("r") => Some(Shortcut::Rescan),
        Key::Character(k) if k == "/" => Some(Shortcut::Search),
        Key::Character(k) if k.eq_ignore_ascii_case("x") => Some(Shortcut::Finished),
        Key::Character(k) if k.eq_ignore_ascii_case("c") => Some(Shortcut::FinishedFilter),
        Key::Character(k) if k.eq_ignore_ascii_case("f") => Some(Shortcut::Favourite),
        Key::Character(k) if k.eq_ignore_ascii_case("v") => Some(Shortcut::Filter),
        Key::Character(k) if k.eq_ignore_ascii_case("s") => Some(Shortcut::Statistics),
        Key::Character(k) if k.eq_ignore_ascii_case("d") => Some(Shortcut::Dictionary),
        Key::Character(k) if k.eq_ignore_ascii_case("t") => Some(Shortcut::Contents),
        Key::Character(k) if k.eq_ignore_ascii_case("n") => Some(Shortcut::Notebook),
        Key::Character(k) if k.eq_ignore_ascii_case("p") => Some(Shortcut::References),
        Key::Character(k) if k.eq_ignore_ascii_case("o") => Some(Shortcut::Opds),
        Key::Character(k) if k.eq_ignore_ascii_case("k") => Some(Shortcut::Sync),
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
        Key::Named(NamedKey::PageUp) => Command::Turn(Input::Previous),
        Key::Named(NamedKey::PageDown) => Command::Turn(Input::Next),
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
    handle_key_with_modifiers(view, key, ModifiersState::empty(), frame)
}

pub(crate) fn handle_key_with_modifiers(
    view: &mut dyn WindowView,
    key: &Key,
    modifiers: ModifiersState,
    frame: &Frame,
) -> Change {
    if view.search_focused() {
        if view.reader_tools().title == Some("Edit Note")
            && let Some(edit) = note_edit(key, modifiers)
        {
            return view.shortcut(Shortcut::Reader(ReaderAction::EditNote(edit)), frame);
        }
        if *key == Key::Named(NamedKey::Paste) {
            return arboard::Clipboard::new()
                .and_then(|mut clipboard| clipboard.get_text())
                .map_or(Change::None, |text| view.paste_text(&text, frame));
        }
        return view.search_key(key, frame);
    }
    if view.content().page_number().is_some() && !view.menu_open() {
        if !modifiers.super_key()
            && !modifiers.alt_key()
            && matches!(key, Key::Character(k) if k.eq_ignore_ascii_case("j"))
        {
            return view.shortcut(Shortcut::GoTo, frame);
        }
        let action = if modifiers.control_key() && !modifiers.alt_key() {
            match key {
                Key::Character(k) if k.eq_ignore_ascii_case("c") => Some(ReaderAction::Copy),
                Key::Character(k) if k.eq_ignore_ascii_case("f") => Some(ReaderAction::Find),
                Key::Character(k) if k.eq_ignore_ascii_case("b") => Some(ReaderAction::Bookmark),
                Key::Character(k) if k.eq_ignore_ascii_case("g") => {
                    Some(ReaderAction::Match(if modifiers.shift_key() {
                        Input::Previous
                    } else {
                        Input::Next
                    }))
                }
                _ => None,
            }
        } else if !modifiers.super_key() {
            match key {
                Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight) => {
                    let direction = if *key == Key::Named(NamedKey::ArrowLeft) {
                        Input::Previous
                    } else {
                        Input::Next
                    };
                    if modifiers.shift_key() {
                        Some(ReaderAction::Extend(direction))
                    } else if modifiers.alt_key() {
                        Some(ReaderAction::History(direction))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        } else {
            None
        };
        if let Some(action) = action {
            return view.shortcut(Shortcut::Reader(action), frame);
        }
    }
    if modifiers.super_key() || (modifiers.control_key() && !modifiers.alt_key()) {
        return match zoom_shortcut(key) {
            Some(action) => view.shortcut(action, frame),
            None => Change::None,
        };
    }
    if let Some(action) = shortcut(key) {
        return view.shortcut(action, frame);
    }
    match key_command(key) {
        Some(command) => view.command(command, frame),
        None => Change::None,
    }
}

fn note_edit(key: &Key, modifiers: ModifiersState) -> Option<NoteEdit> {
    let command = modifiers.super_key() || (modifiers.control_key() && !modifiers.alt_key());
    let extend = modifiers.shift_key();
    let word = modifiers.alt_key() || (modifiers.control_key() && !cfg!(target_os = "macos"));
    match key {
        Key::Character(c) if command => Some(match c.as_str() {
            "a" | "A" => NoteEdit::SelectAll,
            "x" | "X" => NoteEdit::Cut,
            "c" | "C" => NoteEdit::Copy,
            "z" | "Z" if extend => NoteEdit::Redo,
            "z" | "Z" => NoteEdit::Undo,
            "y" | "Y" => NoteEdit::Redo,
            _ => return None,
        }),
        Key::Named(NamedKey::Cut) => Some(NoteEdit::Cut),
        Key::Named(NamedKey::Copy) => Some(NoteEdit::Copy),
        Key::Named(NamedKey::Undo) => Some(NoteEdit::Undo),
        Key::Named(NamedKey::Redo) => Some(NoteEdit::Redo),
        Key::Named(NamedKey::Backspace) if word => Some(NoteEdit::DeleteWord(Input::Previous)),
        Key::Named(NamedKey::Delete) if word => Some(NoteEdit::DeleteWord(Input::Next)),
        Key::Named(
            key @ (NamedKey::ArrowLeft | NamedKey::ArrowRight | NamedKey::Home | NamedKey::End),
        ) => {
            let key = match key {
                NamedKey::ArrowLeft if modifiers.super_key() => NamedKey::Home,
                NamedKey::ArrowRight if modifiers.super_key() => NamedKey::End,
                key => *key,
            };
            Some(NoteEdit::Move { key, extend, word })
        }
        _ => None,
    }
}

// Prefer the text generated by the keyboard layout, including dead-key
// combinations. AltGr may be reported as Ctrl+Alt on Windows.
fn editing_key(key: Key, text: Option<Key>, modifiers: ModifiersState) -> Option<Key> {
    if modifiers.super_key() || (modifiers.control_key() && !modifiers.alt_key()) {
        return match key {
            Key::Character(k) if k.eq_ignore_ascii_case("u") => Some(Key::Named(NamedKey::Clear)),
            Key::Character(k) if k.eq_ignore_ascii_case("v") => Some(Key::Named(NamedKey::Paste)),
            _ => None,
        };
    }
    if matches!(key, Key::Character(_))
        && let Some(text) = text
    {
        return Some(text);
    }
    Some(key)
}

pub(crate) fn paste_query(text: &str) -> Key {
    let text = &text[..text.floor_char_boundary(1024)];
    Key::Character(text.split_whitespace().collect::<Vec<_>>().join(" ").into())
}

struct App<'a> {
    #[cfg(target_os = "macos")]
    mac: Option<macos::Mac>,
    profile: String,
    mode: WindowMode,
    view: &'a mut dyn WindowView,
    frame: Frame,
    scale_percent: u16,
    attempted_viewport: Option<(u32, u32, u16)>,
    screen: Option<Screen>,
    pointer: Pointer,
    scroll: ScrollWheel,
    more_batches: bool,
    next_poll: Option<Instant>,
    closing: Option<Instant>,
    modifiers: ModifiersState,
    error: Option<Box<dyn std::error::Error>>,
}

impl App<'_> {
    // Normal exits keep pumping the event loop during the final guarded
    // send. A second quit skips the wait. Never start a pull on shutdown.
    fn request_exit(&mut self, events: &ActiveEventLoop) {
        #[cfg(target_os = "macos")]
        if self
            .mac
            .as_ref()
            .is_some_and(|m| m.installing() || m.preservation.busy())
        {
            return;
        }
        if self.closing.is_some() {
            #[cfg(feature = "networking")]
            if let Some(handoff) = self.view.handoff() {
                handoff.cancel();
            }
            return events.exit();
        }
        #[cfg(target_os = "macos")]
        if let Some(mac) = &mut self.mac
            && mac.adding()
            && !mac.quit_after_copy
        {
            mac.quit_after_copy = true;
            if let Some(screen) = &self.screen {
                screen.window.set_title("Sinopia — Finishing library copy…");
            }
            return;
        }
        let searching = self.view.search_focused();
        if !self.view.prepare_leave(Departure::Quit) {
            return self.changed(events, searching, Change::Opened);
        }
        self.view.lifecycle(Cause::Close);
        self.closing = Some(Instant::now());
        #[cfg(feature = "networking")]
        if self.view.handoff().is_some_and(|state| state.sending())
            && let Some(screen) = &self.screen
        {
            screen.window.set_title("Sinopia — Sending progress…");
            screen.window.request_redraw();
            return;
        }
        events.exit();
    }

    fn finish_window(&mut self) {
        // Some system terminations bypass CloseRequested. Give an existing
        // reader a short chance to finish without relying on another event.
        if self.screen.take().is_some() && self.closing.is_none() {
            #[cfg(feature = "networking")]
            if self.error.is_some()
                && let Some(handoff) = self.view.handoff()
            {
                handoff.cancel();
            }
            self.view.lifecycle(Cause::Close);
            #[cfg(feature = "networking")]
            if let Some(state) = self.view.handoff()
                && state.drain(Duration::from_secs(2))
            {
                state.cancel();
            }
        }
    }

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
        #[cfg(target_os = "macos")]
        let size = if let Some(mac) = &self.mac {
            mac.page_size(size, scale, self.view.content().page_number().is_some())
        } else {
            size
        };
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
    #[cfg(feature = "networking")]
    if !view.menu_open()
        && !(cfg!(target_os = "macos") && profile == "desktop")
        && let Some(status) = view.sync_status()
        && view.reader_tools().notice.is_none()
    {
        return format!("Sinopia  •  {}", status.label());
    }
    let tools = view.reader_tools();
    if let Some(title) = tools.title {
        return title.to_owned();
    }
    if !view.menu_open()
        && let Some(notice) = tools.notice
        && !(cfg!(target_os = "macos") && profile == "desktop")
    {
        return notice.to_owned();
    }
    #[cfg(target_os = "macos")]
    if profile == "desktop" && !view.menu_open() && !view.search_focused() {
        if let Some(book) = view.book_name() {
            return book;
        }
        if let Some(folder) = view.library_folder() {
            return format!(
                "Library — {}",
                folder.file_name().unwrap_or_default().to_string_lossy()
            );
        }
        return "Sinopia".to_owned();
    }
    if let Some(title) = view.service_title() {
        return title;
    }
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

impl ApplicationHandler<(String, String)> for App<'_> {
    #[cfg(target_os = "macos")]
    fn user_event(&mut self, events: &ActiveEventLoop, (action, value): (String, String)) {
        if self.closing.is_none() || action == "quit" {
            self.native_action(events, &action, value);
        }
    }
    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.finish_window();
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        #[cfg(feature = "networking")]
        if let Some(started) = self.closing {
            if let Some(state) = self.view.handoff()
                && state.drain(Duration::ZERO)
            {
                if started.elapsed() < Duration::from_secs(5) {
                    events.set_control_flow(ControlFlow::WaitUntil(
                        Instant::now() + Duration::from_millis(40),
                    ));
                    return;
                }
                state.cancel();
                eprintln!(
                    "sinopia: sync timed out on close. Review progress when you reopen the book."
                );
            }
            return events.exit();
        }
        #[cfg(target_os = "macos")]
        let adding = if let Some(mac) = &mut self.mac {
            mac.finish_settings();
            mac.preservation.poll(&mac.native, self.view);
            if self.pointer.active.is_none() && mac.finish_addition(self.view) {
                if std::mem::take(&mut mac.quit_after_copy) {
                    return self.request_exit(events);
                }
                if let Some(screen) = &self.screen {
                    screen
                        .window
                        .set_title(&title(&self.profile, &self.frame, self.view));
                    screen.window.request_redraw();
                }
            }
            mac.installing() || mac.preservation.busy() || (mac.adding() && !mac.sheet)
        } else {
            false
        };
        #[cfg(not(target_os = "macos"))]
        let adding = false;
        if self.more_batches
            && self.pointer.active.is_none()
            && let Some(screen) = &self.screen
        {
            self.next_poll = None;
            events.set_control_flow(ControlFlow::Wait);
            screen.window.request_redraw();
        } else if (self.view.pending_work() || adding)
            && self.pointer.active.is_none()
            && let Some(screen) = &self.screen
        {
            let now = Instant::now();
            match self.next_poll {
                Some(when) if now < when => {
                    events.set_control_flow(ControlFlow::WaitUntil(when));
                }
                _ => {
                    let when = now + Duration::from_millis(40);
                    self.next_poll = Some(when);
                    events.set_control_flow(ControlFlow::WaitUntil(when));
                    screen.window.request_redraw();
                }
            }
        } else {
            self.next_poll = None;
            let now = Instant::now();
            let mut flow = ControlFlow::Wait;
            if self.pointer.active.is_none()
                && let Some(screen) = &self.screen
                && let Some(next) = self.view.watch_library(now)
            {
                if next <= now {
                    screen.window.request_redraw();
                } else {
                    flow = ControlFlow::WaitUntil(next);
                }
            }
            events.set_control_flow(flow);
        }
    }

    fn suspended(&mut self, _: &ActiveEventLoop) {
        self.pointer.cancel();
        self.scroll.reset();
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
        if self.closing.is_some()
            && !matches!(
                event,
                WindowEvent::CloseRequested | WindowEvent::RedrawRequested
            )
        {
            return;
        }
        let Some(screen) = &mut self.screen else {
            return;
        };
        let searching = self.view.search_focused();
        #[cfg(target_os = "macos")]
        if self.mac.as_ref().is_some_and(|m| m.preservation.open())
            && !matches!(
                event,
                WindowEvent::CloseRequested
                    | WindowEvent::RedrawRequested
                    | WindowEvent::Resized(_)
                    | WindowEvent::Occluded(_)
                    | WindowEvent::Focused(_)
            )
        {
            return;
        }
        let change = match event {
            WindowEvent::Occluded(hidden) => {
                self.pointer.cancel();
                self.scroll.reset();
                screen.presented = None;
                if !hidden {
                    screen.window.request_redraw();
                }
                #[cfg(target_os = "macos")]
                if let Some(mac) = &mut self.mac {
                    mac.occluded = hidden;
                    if mac.sheet {
                        return;
                    }
                }
                self.view
                    .lifecycle(if hidden { Cause::Hidden } else { Cause::Shown });
                return;
            }
            #[cfg(target_os = "macos")]
            WindowEvent::ThemeChanged(_) => return screen.window.request_redraw(),
            WindowEvent::CloseRequested => return self.request_exit(events),
            WindowEvent::Focused(false) => {
                self.pointer.cancel();
                self.scroll.reset();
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
                if self.mode == WindowMode::Fluid {
                    self.view.layout_shelf(&self.frame, self.scale_percent);
                }
                // Advance just before presenting, never between display and
                // input, or while a contact targets a row of the current page.
                if self.closing.is_none() && self.pointer.active.is_none() {
                    let was_searching = self.view.search_focused();
                    self.more_batches = self.view.advance_with_frame(&self.frame);
                    if self.more_batches {
                        if was_searching != self.view.search_focused() {
                            screen.window.set_ime_allowed(self.view.search_focused());
                        }
                        self.view.draw(&mut self.frame);
                        screen
                            .window
                            .set_title(&title(&self.profile, &self.frame, self.view));
                    }
                }
                #[cfg(target_os = "macos")]
                if let Some(mac) = &mut self.mac {
                    let window = &screen.window;
                    if self.view.take_notebook_export() && self.view.notebook_open() {
                        mac.native.export_notebook();
                    }
                    let palette = mac.refresh(self.view, window);
                    let page = mac.page_size(
                        window.inner_size(),
                        scale_percent(window.scale_factor()),
                        self.view.content().page_number().is_some(),
                    );
                    screen.appearance = Some((page, palette));
                }
                if let Err(error) = screen.present(&self.frame, self.view) {
                    self.error = Some(error.into());
                    events.exit();
                    return;
                }
                #[cfg(target_os = "macos")]
                if let Some(mac) = &mut self.mac
                    && let Some(viewport) = screen.presented
                {
                    // A bundled launch already presents native Welcome buttons
                    // (including the sample book) above the host canvas.
                    let mut page = self.view.accessible_page(&self.frame);
                    if mac.bundled && page.context == "welcome" {
                        page = accessibility::Page::default();
                    }
                    mac.access.present(
                        page,
                        viewport.page,
                        screen.window.inner_size().width as usize,
                        mac.prefs.footer,
                    );
                }
                return;
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
                return;
            }
            WindowEvent::DroppedFile(path) => {
                #[cfg(target_os = "macos")]
                if let Some(mac) = &mut self.mac {
                    mac.launch_pending = false;
                }
                self.pointer.cancel();
                self.scroll.reset();
                self.attempted_viewport = None;
                self.view.open_path(path, &self.frame)
            }
            WindowEvent::MouseInput {
                button: MouseButton::Right,
                state: ElementState::Pressed,
                ..
            } if self.mode == WindowMode::Fluid
                && self.view.library_title().is_some()
                && !self.view.menu_open() =>
            {
                let Some((x, y)) = self
                    .pointer
                    .cursor
                    .and_then(|p| screen.presented?.page.point(&self.frame, p))
                else {
                    return;
                };
                self.view.touch(Gesture::Hold(x, y), &self.frame)
            }
            WindowEvent::MouseWheel { delta, phase, .. } => {
                if searching || self.pointer.active.is_some() {
                    self.scroll.reset();
                    return;
                }
                let Some(input) =
                    self.scroll
                        .event(delta, phase, screen.window.scale_factor(), Instant::now())
                else {
                    return;
                };
                self.view.command(Command::Turn(input), &self.frame)
            }
            WindowEvent::Ime(Ime::Commit(text)) if searching => self
                .view
                .search_key(&Key::Character(text.into()), &self.frame),
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && (searching || !event.repeat) =>
            {
                #[cfg(target_os = "macos")]
                if event.logical_key == Key::Named(NamedKey::Enter)
                    && let Some(mac) = &self.mac
                    && mac.bundled
                    && let Some(focus) = self.view.welcome_focus()
                {
                    return mac.native.choose(focus as u32);
                }
                if searching
                    && self.view.reader_tools().title == Some("Edit Note")
                    && let Some(edit) = note_edit(&event.logical_key, self.modifiers)
                {
                    self.view
                        .shortcut(Shortcut::Reader(ReaderAction::EditNote(edit)), &self.frame)
                } else if searching {
                    let Some(key) = editing_key(
                        event.logical_key,
                        event.text.map(Key::Character),
                        self.modifiers,
                    ) else {
                        return;
                    };
                    handle_key(self.view, &key, &self.frame)
                } else {
                    handle_key_with_modifiers(
                        self.view,
                        &event.logical_key,
                        self.modifiers,
                        &self.frame,
                    )
                }
            }
            _ => {
                #[cfg(target_os = "macos")]
                if self.mac.as_ref().is_some_and(|mac| mac.bundled)
                    && self.view.welcome_focus().is_some()
                {
                    // AppKit handles clicks on the native welcome view.
                    return;
                }
                if let WindowEvent::CursorMoved { position, .. } = event
                    && (!self.view.menu_open()
                        || self.view.reader_tools().title == Some("Edit Note"))
                    && let Some(to) = screen
                        .presented
                        .and_then(|port| port.page.point(&self.frame, position))
                    && self.pointer.drag(to, |action| {
                        self.view.shortcut(Shortcut::Reader(action), &self.frame) != Change::None
                    })
                {
                    // Keep the presented viewport alive for live selection.
                    self.pointer.cursor = Some(position);
                    self.view.draw(&mut self.frame);
                    screen
                        .window
                        .set_title(&title(&self.profile, &self.frame, self.view));
                    screen.window.request_redraw();
                    return;
                }
                let Some(gesture) =
                    self.pointer
                        .event(&event, screen.presented, &self.frame, Instant::now())
                else {
                    return;
                };
                self.view.touch(gesture, &self.frame)
            }
        };
        self.changed(events, searching, change);
    }
}

impl App<'_> {
    fn changed(&mut self, events: &ActiveEventLoop, searching: bool, change: Change) {
        let change = match self.view.take_departure() {
            Some(Departure::Quit) => return self.request_exit(events),
            Some(Departure::Open(path)) => {
                let result = self.view.open_path(path, &self.frame);
                self.view.cancel_leave();
                if result == Change::None {
                    Change::Closed
                } else {
                    result
                }
            }
            _ => change,
        };
        let Some(screen) = &mut self.screen else {
            return;
        };
        match change {
            Change::None => return,
            Change::Exit => return self.request_exit(events),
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
        self.pointer.selecting = false;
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
    let mut builder = EventLoop::<(String, String)>::with_user_event();
    #[cfg(target_os = "macos")]
    if mode == WindowMode::Fluid {
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        builder.with_default_menu(false);
    }
    let events = builder.build()?;
    events.set_control_flow(ControlFlow::Wait);
    view.draw(&mut frame);
    let mut app = App {
        #[cfg(target_os = "macos")]
        mac: (mode == WindowMode::Fluid)
            .then(|| macos::Mac::new(events.create_proxy()))
            .transpose()?,
        profile,
        mode,
        view,
        frame,
        scale_percent: 100,
        attempted_viewport: None,
        screen: None,
        pointer: Pointer::default(),
        scroll: ScrollWheel::default(),
        more_batches: false,
        next_poll: None,
        closing: None,
        modifiers: ModifiersState::empty(),
        error: None,
    };
    let result = events.run_app(&mut app);
    app.finish_window();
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
            ("p", Shortcut::References),
            ("n", Shortcut::Notebook),
            ("o", Shortcut::Opds),
            ("O", Shortcut::Opds),
            ("k", Shortcut::Sync),
            ("K", Shortcut::Sync),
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
            assert_eq!(
                editing_key(key("v"), Some(key("v")), modifier),
                Some(Key::Named(NamedKey::Paste))
            );
        }
        assert_eq!(
            editing_key(key("e"), Some(key("é")), ModifiersState::empty()),
            Some(key("é"))
        );
        assert_eq!(
            editing_key(
                key("v"),
                Some(key("@")),
                ModifiersState::CONTROL | ModifiersState::ALT
            ),
            Some(key("@"))
        );
        assert_eq!(paste_query("  one\n two  "), key("one two"));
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
    fn picker_tracks_the_word_in_letterboxed_and_scaled_views() {
        let frame = Frame::new(800, 480, 800 * 480).unwrap();
        let view = blit(&frame, &mut vec![0; 800 * 700], 800, 700);
        assert_eq!(view.window_y(450), 560);
        let scaled = blit(&frame, &mut vec![0; 400 * 350], 400, 350);
        assert_eq!(scaled.window_y(450), 280);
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
                (frame.width(), frame.height()),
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
            pointer.contact(
                Touch(5),
                Ended,
                a,
                start + Duration::from_secs(1),
                (frame.width(), frame.height())
            ),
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
                        (frame.width(), frame.height()),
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
    fn word_drag_consumes_the_release_but_leaves_touch_swipes_alone() {
        let frame = Frame::new(480, 800, 384_000).unwrap();
        let port = Some(Viewport {
            frame_h: 800,
            left: 0,
            top: 0,
            w: 480,
            h: 800,
        });
        let mut pointer = Pointer::default();
        let now = Instant::now();
        let start = (350, 50);
        pointer.contact(
            Source::Mouse,
            TouchPhase::Started,
            Some(start),
            now,
            (frame.width(), frame.height()),
        );
        assert!(!pointer.drag((352, 50), |_| panic!("jitter")));
        assert!(pointer.drag((200, 50), |action| action
            == ReaderAction::Drag(start, start)));
        assert!(pointer.drag((30, 50), |action| action
            == ReaderAction::Drag(start, (30, 50))));
        pointer.cursor = Some(PhysicalPosition::new(30.0, 50.0));
        let release = WindowEvent::MouseInput {
            device_id: winit::event::DeviceId::dummy(),
            state: ElementState::Released,
            button: MouseButton::Left,
        };
        assert_eq!(
            pointer.event(
                &release,
                port.map(|page| Presented {
                    page,
                    input: InputSpace::Page
                }),
                &frame,
                now
            ),
            None
        );
        assert!(pointer.active.is_none() && !pointer.selecting);
        pointer.contact(
            Source::Touch(1),
            TouchPhase::Started,
            Some(start),
            now,
            (frame.width(), frame.height()),
        );
        assert!(!pointer.drag((30, 50), |_| panic!("touch")));
        assert_eq!(
            pointer.contact(
                Source::Touch(1),
                TouchPhase::Ended,
                Some((30, 50)),
                now,
                (frame.width(), frame.height())
            ),
            Some(Gesture::Swipe(touch::Direction::Left))
        );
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
            pointer.event(
                &event,
                ready.then_some(Presented {
                    page: viewport,
                    input: InputSpace::Page,
                }),
                &frame,
                Instant::now(),
            )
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

    #[test]
    fn scroll_wheel_accumulates_lines_and_pixels_with_cooldown_and_scale() {
        let start = Instant::now();
        let mut wheel = ScrollWheel::default();
        let mut send = |delta, phase, scale, ms| {
            wheel.event(delta, phase, scale, start + Duration::from_millis(ms))
        };

        // Discrete line deltas turn immediately and respect cooldown.
        assert_eq!(
            send(
                MouseScrollDelta::LineDelta(0.0, -1.0),
                TouchPhase::Moved,
                1.0,
                0
            ),
            Some(Input::Next)
        );
        assert_eq!(
            send(
                MouseScrollDelta::LineDelta(0.0, -1.0),
                TouchPhase::Moved,
                1.0,
                100
            ),
            None
        );
        assert_eq!(
            send(
                MouseScrollDelta::LineDelta(0.0, 1.0),
                TouchPhase::Moved,
                1.0,
                260
            ),
            Some(Input::Previous)
        );

        // Fractional line deltas accumulate until 1 full line.
        for ms in [520, 530, 540] {
            assert_eq!(
                send(
                    MouseScrollDelta::LineDelta(0.0, -0.25),
                    TouchPhase::Moved,
                    1.0,
                    ms
                ),
                None
            );
        }
        assert_eq!(
            send(
                MouseScrollDelta::LineDelta(0.0, -0.25),
                TouchPhase::Moved,
                1.0,
                550
            ),
            Some(Input::Next)
        );

        // Smooth trackpad pixel deltas at 2x Retina scale: 48 logical px = 96 physical px.
        // A long momentum burst turns only one page within the cooldown window.
        assert_eq!(
            send(
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 0.0)),
                TouchPhase::Started,
                2.0,
                900
            ),
            None
        );
        for (i, ms) in [910, 920, 930].into_iter().enumerate() {
            assert_eq!(
                send(
                    MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, -24.0)),
                    TouchPhase::Moved,
                    2.0,
                    ms
                ),
                None,
                "step {i}"
            );
        }
        assert_eq!(
            send(
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, -24.0)),
                TouchPhase::Moved,
                2.0,
                940
            ),
            Some(Input::Next)
        );
        // Momentum events during cooldown must not burst or leak after cooldown.
        for ms in (950..=1150).step_by(20) {
            assert_eq!(
                send(
                    MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, -40.0)),
                    TouchPhase::Moved,
                    2.0,
                    ms
                ),
                None
            );
        }
        assert_eq!(
            send(
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, -20.0)),
                TouchPhase::Moved,
                2.0,
                1250
            ),
            None
        );
        // Ended resets partial accumulation so the next gesture starts fresh.
        assert_eq!(
            send(
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 0.0)),
                TouchPhase::Ended,
                2.0,
                1260
            ),
            None
        );
        // Horizontal scroll right (negative x) turns Next; left (positive x) turns Previous.
        assert_eq!(
            send(
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(-50.0, 0.0)),
                TouchPhase::Moved,
                1.0,
                1300
            ),
            Some(Input::Next)
        );
        assert_eq!(
            send(
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(50.0, 0.0)),
                TouchPhase::Moved,
                1.0,
                1600
            ),
            Some(Input::Previous)
        );
        // Direction reversal clears opposite accumulation and non-finite deltas are ignored.
        assert_eq!(
            send(
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, -30.0)),
                TouchPhase::Moved,
                1.0,
                1900
            ),
            None
        );
        assert_eq!(
            send(
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, f64::NAN)),
                TouchPhase::Moved,
                1.0,
                1910
            ),
            None
        );
        assert_eq!(
            send(
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 48.0)),
                TouchPhase::Moved,
                1.0,
                1920
            ),
            Some(Input::Previous)
        );
    }

    #[test]
    fn modified_zoom_shortcuts_do_not_conflict_with_single_keys_or_search() {
        struct RecordingView {
            searching: bool,
            shortcuts: Vec<Shortcut>,
            commands: Vec<Command>,
            search_keys: Vec<String>,
        }
        impl WindowView for RecordingView {
            fn content(&self) -> &dyn View {
                &Card::Cover
            }
            fn command(&mut self, command: Command, _: &Frame) -> Change {
                self.commands.push(command);
                Change::Redraw
            }
            fn shortcut(&mut self, key: Shortcut, _: &Frame) -> Change {
                self.shortcuts.push(key);
                Change::Redraw
            }
            fn search_focused(&self) -> bool {
                self.searching
            }
            fn search_key(&mut self, key: &Key, _: &Frame) -> Change {
                if let Key::Character(c) = key {
                    self.search_keys.push(c.to_string());
                }
                Change::Redraw
            }
        }

        let frame = Frame::new(480, 800, 384_000).unwrap();
        let mut view = RecordingView {
            searching: false,
            shortcuts: Vec::new(),
            commands: Vec::new(),
            search_keys: Vec::new(),
        };
        for modifier in [ModifiersState::SUPER, ModifiersState::CONTROL] {
            for (ch, expected) in [
                ("+", Shortcut::ZoomIn),
                ("=", Shortcut::ZoomIn),
                ("-", Shortcut::ZoomOut),
                ("_", Shortcut::ZoomOut),
                ("0", Shortcut::ZoomReset),
            ] {
                assert_eq!(
                    handle_key_with_modifiers(
                        &mut view,
                        &Key::Character(ch.into()),
                        modifier,
                        &frame
                    ),
                    Change::Redraw
                );
                assert_eq!(view.shortcuts.pop(), Some(expected));
            }
            // Cmd/Ctrl with single-key shortcuts must NOT fire them.
            for ch in ["a", "b", "s", "d", "t", "f", "r", "/"] {
                assert_eq!(
                    handle_key_with_modifiers(
                        &mut view,
                        &Key::Character(ch.into()),
                        modifier,
                        &frame
                    ),
                    Change::None
                );
            }
        }
        // Bare +, =, -, 0 must NOT zoom.
        for ch in ["+", "=", "-", "0"] {
            assert_eq!(
                handle_key(&mut view, &Key::Character(ch.into()), &frame),
                Change::None
            );
        }
        // AltGr (Ctrl+Alt) must NOT trigger zoom.
        assert_eq!(
            handle_key_with_modifiers(
                &mut view,
                &Key::Character("=".into()),
                ModifiersState::CONTROL | ModifiersState::ALT,
                &frame
            ),
            Change::None
        );
        assert!(view.shortcuts.is_empty() && view.commands.is_empty());

        // While searching, keys route to search_key and never zoom.
        view.searching = true;
        assert_eq!(
            handle_key_with_modifiers(
                &mut view,
                &Key::Character("=".into()),
                ModifiersState::SUPER,
                &frame
            ),
            Change::Redraw
        );
        assert!(view.shortcuts.is_empty());
        assert_eq!(view.search_keys, vec!["="]);
    }
}
