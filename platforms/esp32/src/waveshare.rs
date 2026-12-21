//! Waveshare ESP32-S3-ePaper-3.97. Register sequence and wiring references
//! are in the platform README. Only the full monochrome waveform is used.
use alloc::boxed::Box;
use core::fmt;
use sinopia_core::{
    Card, Display, EpubError, Frame, FrameError, Input, PixelFormat, TextError, View,
    controls::{Change, Command, ReaderScreen, TypeLabels},
};
use sinopia_reader::{Effects, Limits, Refresh, Session};

pub(crate) const SIZES: core::ops::RangeInclusive<u16> = 12..=64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Page(Input),
    Middle,
    HoldMiddle,
    Tools,
}

impl Button {
    #[cfg(feature = "sdcard")]
    pub(crate) fn menu_command(self) -> Command {
        match self {
            Self::Page(Input::Previous) => Command::Up,
            Self::Page(Input::Next) => Command::Down,
            Self::Middle => Command::Select,
            Self::HoldMiddle => Command::Back,
            Self::Tools => Command::Menu,
        }
    }

    /// Resolve gestures on the reader task, after any queued screen changes.
    pub fn command(self, menu_open: bool) -> Command {
        match (self, menu_open) {
            (Self::Page(Input::Previous), true) => Command::Left,
            (Self::Page(Input::Next), true) => Command::Right,
            (Self::Page(input), false) => Command::Turn(input),
            (Self::Middle, false) => Command::Menu,
            (Self::Middle, true) => Command::Select,
            // Back cancels Aa. In the reader, Exit opens the library.
            (Self::HoldMiddle, _) => Command::Back,
            // The SD session intercepts this gesture for its tools menu.
            (Self::Tools, _) => Command::Menu,
        }
    }
}

/// Sample the side keys every 10 ms. Four identical samples span 30 ms.
/// Start disarmed so a key held during boot cannot turn a page.
#[derive(Default)]
pub struct Buttons {
    candidate: Option<Button>,
    samples: u8,
    armed: bool,
    middle_samples: u8,
    defer_page: bool,
    pending_page: Option<Input>,
}

impl Buttons {
    pub const POLL_MS: u64 = 10;
    const HOLD_SAMPLES: u8 = (800 / Self::POLL_MS) as u8 + 1;

    /// On the three-key reader, wait for release before turning. Either
    /// side of the tools chord can arrive first, even after debounce.
    pub fn for_reader() -> Self {
        Self {
            defer_page: true,
            ..Self::default()
        }
    }

    pub fn sample(&mut self, up: bool, middle: bool, down: bool) -> Option<Button> {
        let key = match (up, middle, down) {
            (false, false, false) => None,
            (true, false, false) => Some(Button::Page(Input::Previous)),
            (false, false, true) => Some(Button::Page(Input::Next)),
            (false, true, false) => Some(Button::Middle),
            (true, false, true) => Some(Button::Tools),
            _ => {
                // Ignore any chord involving Middle until a clean release.
                *self = Self {
                    defer_page: self.defer_page,
                    ..Self::default()
                };
                return None;
            }
        };
        if key != self.candidate {
            if self.candidate == Some(Button::Tools) {
                // Contact bounce can briefly leave just one key down. Restart
                // the hold timer without turning that key into a page gesture.
                if matches!(key, Some(Button::Page(_))) {
                    self.samples = 0;
                    return None;
                }
                self.armed = false;
            }
            self.candidate = key;
            self.samples = 0;
        }
        self.samples = self.samples.saturating_add(1);
        if let Some(input) = self.pending_page {
            match key {
                Some(Button::Tools) => {
                    self.pending_page = None;
                    self.armed = true;
                }
                None if self.samples >= 4 => {
                    self.pending_page = None;
                    self.armed = true;
                    return Some(Button::Page(input));
                }
                Some(other) if other != Button::Page(input) => self.pending_page = None,
                _ => return None,
            }
        }
        if key == Some(Button::Tools) {
            self.middle_samples = 0;
            if self.armed && self.samples == Self::HOLD_SAMPLES {
                self.armed = false;
                return Some(Button::Tools);
            }
            return None;
        }
        // Defer a middle tap until a stable release. Bounce cannot fire a
        // second gesture, and a long hold consumes the tap before release.
        if self.middle_samples != 0 {
            match key {
                Some(Button::Middle) => {
                    self.middle_samples += 1;
                    if self.middle_samples >= Self::HOLD_SAMPLES {
                        self.middle_samples = 0;
                        return Some(Button::HoldMiddle);
                    }
                }
                None if self.samples >= 4 => {
                    self.middle_samples = 0;
                    self.armed = true;
                    return Some(Button::Middle);
                }
                Some(_) => self.middle_samples = 0,
                None => {}
            }
            return None;
        }
        if self.samples >= 4 {
            if key.is_none() {
                self.armed = true;
            } else if self.armed {
                self.armed = false;
                if key == Some(Button::Middle) {
                    self.middle_samples = self.samples;
                } else if self.defer_page
                    && let Some(Button::Page(input)) = key
                {
                    self.pending_page = Some(input);
                } else {
                    return key;
                }
            }
        }
        None
    }
}

pub fn render_screen(screen: &ReaderScreen<'_>, frame: &mut Frame) -> Result<(), TextError> {
    screen.render_with_labels(
        frame,
        super::FONT,
        TypeLabels {
            smaller: "Up −",
            larger: "+ Down",
            apply: "Tap middle to apply",
            cancel: "Hold middle to cancel",
        },
    )
}

/// A boundary press leaves both the framebuffer and the panel untouched.
pub fn handle_command<D: Display>(
    screen: &mut ReaderScreen<'_>,
    frame: &mut Frame,
    display: &mut D,
    command: Command,
) -> Result<Change, Box<dyn core::error::Error>>
where
    D::Error: core::error::Error + 'static,
{
    let (change, effects) = dispatch(&mut Session::default(), screen, frame, command)?;
    if effects.refresh != Refresh::None {
        render_screen(screen, frame)?;
        display.present(frame)?;
    }
    Ok(change)
}

/// The size bounds apply only to the first row of Aa.
pub(crate) fn dispatch(
    session: &mut Session,
    screen: &mut ReaderScreen<'_>,
    frame: &Frame,
    command: Command,
) -> Result<(Change, Effects), EpubError> {
    if let Some((draft, 0)) = screen.menu_draft()
        && ((command == Command::Left && draft.style.font_size <= *SIZES.start())
            || (command == Command::Right && draft.style.font_size >= *SIZES.end()))
    {
        return Ok((Change::None, Effects::default()));
    }
    session.dispatch(screen, command, frame)
}

pub fn framebuffer() -> Result<Frame, FrameError> {
    Limits::embedded().frame(800, 480)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    Resolution,
    Cover,
    Page,
}

impl Scene {
    pub const SEQUENCE: [Self; 3] = [Self::Resolution, Self::Cover, Self::Page];

    pub fn desktop_crc32(self) -> u32 {
        match self {
            Self::Resolution => 0x8e7e_ed4b,
            Self::Cover => 0xd481_7a03,
            Self::Page => 0xe25c_794c,
        }
    }

    pub fn render(
        self,
        frame: &mut Frame,
        checkpoint: impl FnMut(&str),
    ) -> Result<(), Box<dyn core::error::Error>> {
        match self {
            Self::Resolution => Card::Resolution.render(frame),
            Self::Cover => Card::Cover.render(frame),
            Self::Page => return super::render_page(frame, checkpoint),
        }
        Ok(())
    }
}

/// Synchronous board I/O. SPI is mode 0, MSB first, with active-low CS.
pub trait Bus {
    type Error;
    fn read_pmic(&mut self, register: u8) -> Result<u8, Self::Error>;
    fn write_pmic(&mut self, register: u8, value: u8) -> Result<(), Self::Error>;
    fn reset_level(&mut self, high: bool) -> Result<(), Self::Error>;
    fn busy(&self) -> bool;
    fn write(&mut self, data: bool, bytes: &[u8]) -> Result<(), Self::Error>;
    /// Drive reset, D/C and CS low before switching off the display rail.
    fn park(&mut self) -> Result<(), Self::Error>;
    fn now_ms(&self) -> u64;
    fn delay_ms(&mut self, ms: u32);
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    InvalidFrame,
    UnexpectedPmic(u8),
    BusyTimeout,
    NoBusySignal,
    Bus(E),
}

impl<E> From<E> for Error<E> {
    fn from(error: E) -> Self {
        Self::Bus(error)
    }
}

impl<E: fmt::Debug> fmt::Display for Error<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Waveshare display: {self:?}")
    }
}

impl<E: fmt::Debug> core::error::Error for Error<E> {}

// AXP2101. ALDO3 feeds the panel. Preserve the other rails and reserved bits.
const LDO_ENABLE: u8 = 0x90;
const ALDO3: u8 = 1 << 2;
const ALDO3_VOLTAGE: u8 = 0x94;
const VOLTAGE_3V3: u8 = 28; // 500 mV + 28 × 100 mV

pub struct Waveshare<B>(B);

impl<B: Bus> Waveshare<B> {
    pub fn new(bus: B) -> Self {
        Self(bus)
    }

    fn wait_level(&mut self, busy: bool, timeout_ms: u64) -> Result<(), Error<B::Error>> {
        let start = self.0.now_ms();
        while self.0.busy() != busy {
            if self.0.now_ms() - start >= timeout_ms {
                return Err(if busy {
                    Error::NoBusySignal
                } else {
                    Error::BusyTimeout
                });
            }
            self.0.delay_ms(10);
        }
        Ok(())
    }

    fn command(&mut self, opcode: u8, parameters: &[u8]) -> Result<(), Error<B::Error>> {
        self.0.write(false, &[opcode])?;
        if !parameters.is_empty() {
            self.0.write(true, parameters)?;
        }
        Ok(())
    }

    fn update(&mut self, pixels: &[u8]) -> Result<(), Error<B::Error>> {
        self.0.delay_ms(10);
        self.0.reset_level(true)?;
        self.0.delay_ms(20);
        self.0.reset_level(false)?;
        self.0.delay_ms(2);
        self.0.reset_level(true)?;
        self.0.delay_ms(20);
        self.wait_level(false, 10_000)?;
        self.command(0x12, &[])?; // Software reset
        self.0.delay_ms(10);
        self.wait_level(false, 10_000)?;

        // SSD1677 internal temperature sensor, booster, scan and border.
        self.command(0x18, &[0x80])?;
        self.command(0x0c, &[0xae, 0xc7, 0xc3, 0xc0, 0x80])?;
        self.command(0x01, &[0xdf, 0x01, 0x02])?;
        self.command(0x3c, &[0x01])?;
        self.command(0x11, &[0x01])?; // X increases, Y decreases
        self.command(0x44, &[0, 0, 0x1f, 0x03])?; // X 0..799
        self.command(0x45, &[0xdf, 0x01, 0, 0])?; // Y 479..0

        // Waveshare starts both BW and reference RAM at (0, 0).
        // The ESP32-S3 non-DMA SPI FIFO holds 64 bytes per transaction.
        for plane in [0x24, 0x26] {
            self.command(0x4e, &[0, 0])?;
            self.command(0x4f, &[0, 0])?;
            self.command(plane, &[])?;
            for chunk in pixels.chunks(64) {
                self.0.write(true, chunk)?;
            }
        }
        self.command(0x22, &[0xf7])?; // Full update using OTP waveform
        self.command(0x20, &[])?;
        // A missing or disconnected display must not look like a fast success.
        self.wait_level(true, 100)?;
        self.wait_level(false, 10_000)?;
        self.command(0x10, &[0x01])?; // Deep sleep, wake via hardware reset
        self.0.delay_ms(100);
        Ok(())
    }
}

impl<B: Bus> Display for Waveshare<B> {
    type Error = Error<B::Error>;

    fn present(&mut self, frame: &Frame) -> Result<(), Self::Error> {
        if (frame.width(), frame.height(), frame.format()) != (800, 480, PixelFormat::Mono1) {
            return Err(Error::InvalidFrame);
        }
        let id = self.0.read_pmic(0x03)?;
        if id != 0x4a {
            return Err(Error::UnexpectedPmic(id));
        }
        let voltage = self.0.read_pmic(ALDO3_VOLTAGE)?;
        if voltage & 0x1f != VOLTAGE_3V3 {
            self.0
                .write_pmic(ALDO3_VOLTAGE, (voltage & 0xe0) | VOLTAGE_3V3)?;
        }
        let rails = self.0.read_pmic(LDO_ENABLE)?;
        // This one-shot adapter exclusively owns the PMIC during present.
        // Attempt both cleanup operations even if reset or transfer failed.
        let result = self
            .0
            .write_pmic(LDO_ENABLE, rails | ALDO3)
            .map_err(Error::Bus)
            .and_then(|()| self.update(frame.pixels()));
        let park = self.0.park();
        let off = self.0.write_pmic(LDO_ENABLE, rails & !ALDO3);
        result?;
        park?;
        off?;
        Ok(())
    }
}
