//! Offline X4 Pro controls shared by the desktop device simulator and ESP-IDF.
//! A menu suspends reading while retaining the acknowledged frame. Deep
//! sleep is a host effect. The next boot opens a new reader from the card.
mod settings;
use super::{App, Event, Result, ShelfLabels, State, UI_FONT, light, menu};
use crate::waveshare::Button;
use sinopia_core::{
    Display, Frame, PixelFormat,
    controls::{TypeLabels, draw_list},
    touch::{self, Gesture, PageAction},
};
use std::{io, path::Path};

const LABELS: ShelfLabels = ShelfLabels {
    browse: "Tap a book · Tap page center for menu",
    actions: "Tap an action or go back",
    empty: "Add EPUBs to Books and restart",
    scan_error: "Check the card and restart",
    open_error: "Cannot open this book. Try another.",
};

/// Hosts provide peripheral access without sharing device handles with the reader.
pub trait Host {
    fn light(&mut self, brightness: u8, warmth: u8) -> io::Result<()>;
    fn battery(&mut self) -> Option<(u8, bool)>;
    fn check_frame(&self, _pixels: &[u8]) -> io::Result<()> {
        Ok(())
    }
}

fn frame(host: &impl Host) -> Result<Frame> {
    let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000)?;
    host.check_frame(frame.pixels())?;
    Ok(frame)
}

pub fn sleep_screen(host: &impl Host) -> Result<Frame> {
    let mut screen = frame(host)?;
    settings::sleeping(&mut screen)?;
    Ok(screen)
}

enum View {
    Menu(menu::Menu),
    Light(settings::Settings, Option<(u8, bool)>),
    Warning(&'static str),
}

struct Overlay {
    view: View,
    frame: Frame,
}

pub struct Reader<'a> {
    root: &'a Path,
    app: App<'a>,
    overlay: Option<Overlay>,
    levels: (u8, u8),
    saved: (u8, u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Settings,
    Sleep,
    Reader(Event),
}

impl<'a> Reader<'a> {
    pub fn open(root: &'a Path, host: &mut impl Host) -> Result<Self> {
        let app = App::mounted(root, frame(host)?, || TypeLabels {
            smaller: "−",
            larger: "+",
            apply: "Apply",
            cancel: "Cancel",
        })?;
        let levels = light::load(root).unwrap_or(light::DEFAULT);
        if levels != light::DEFAULT && host.light(levels.0, levels.1).is_err() {
            std::println!("X4 frontlight restore failed");
        }
        Ok(Self {
            root,
            app,
            overlay: None,
            levels,
            saved: levels,
        })
    }

    pub fn start(&mut self, panel: &mut impl Display<Error = io::Error>) -> Result<()> {
        self.app.start_with_labels(panel, &LABELS)
    }

    pub fn app(&self) -> &App<'a> {
        &self.app
    }
    pub fn levels(&self) -> (u8, u8) {
        self.levels
    }

    pub fn loading(&self) -> bool {
        self.overlay.is_none() && self.app.session().tools().loading()
    }

    fn save_light(&mut self) -> io::Result<()> {
        if self.levels != self.saved {
            light::save(self.root, self.levels)?;
            self.saved = self.levels;
        }
        Ok(())
    }

    fn show(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        view: View,
    ) -> Result<bool> {
        if let Some(current) = &mut self.overlay {
            current.view = view;
        } else {
            let frame = frame(host)?;
            self.app.step(panel, Event::Sleep, &LABELS)?;
            self.overlay = Some(Overlay { view, frame });
        }
        self.redraw(panel)
    }

    fn redraw(&mut self, panel: &mut impl Display<Error = io::Error>) -> Result<bool> {
        let overlay = self.overlay.as_mut().ok_or("missing overlay")?;
        match &overlay.view {
            View::Menu(menu) => menu.draw(&mut overlay.frame)?,
            View::Light(settings, battery) => settings.draw(&mut overlay.frame, *battery)?,
            View::Warning(title) => draw_list(
                &mut overlay.frame,
                UI_FONT,
                title,
                &["Tap to return", "Check card before sleeping"],
                0,
            )?,
        }
        panel.present(&overlay.frame)?;
        Ok(false)
    }

    fn light_panel(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &mut impl Host,
    ) -> Result<bool> {
        let view = View::Light(
            settings::Settings::new(self.levels.0, self.levels.1),
            host.battery(),
        );
        self.show(panel, host, view)
    }

    fn close(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
    ) -> Result<bool> {
        if matches!(
            self.overlay.as_ref().map(|o| &o.view),
            Some(View::Light(..))
        ) && self.save_light().is_err()
        {
            return self.show(panel, host, View::Warning("Light not saved"));
        }
        self.app.step(panel, Event::Wake, &LABELS)?;
        self.overlay = None;
        Ok(false)
    }

    fn sleep(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
    ) -> Result<bool> {
        if !self.app.sleeping() {
            self.app.step(panel, Event::Sleep, &LABELS)?;
        }
        if self.app.session.checkpoint().is_err() || self.save_light().is_err() {
            return self.show(panel, host, View::Warning("Save failed"));
        }
        Ok(true)
    }

    fn plain_page(&self) -> bool {
        let s = self.app.session();
        !s.library_open() && !s.screen().menu_open() && !s.tools().active()
    }

    /// True means all saves succeeded. Drop Reader and unmount before sleep.
    pub fn step(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        input: Input,
        host: &mut impl Host,
    ) -> Result<bool> {
        use menu::Action as M;
        use settings::Action as L;
        let event = match input {
            Input::Sleep | Input::Reader(Event::Sleep) => return self.sleep(panel, host),
            Input::Reader(Event::Wake) => return Ok(false),
            Input::Settings => {
                return if self.overlay.is_some() {
                    self.close(panel, host)
                } else {
                    self.light_panel(panel, host)
                };
            }
            Input::Reader(event) => event,
        };
        let event = match self.overlay.as_mut().map(|o| &mut o.view) {
            None => {
                let open = match event {
                    Event::Touch(g) => {
                        touch::page(self.app.frame(), g) == Some(PageAction::Typography)
                    }
                    Event::Button(Button::Middle) => true,
                    _ => false,
                };
                if open && self.plain_page() {
                    return self.show(panel, host, View::Menu(menu::Menu::default()));
                }
                event
            }
            Some(View::Warning(_)) => {
                return if matches!(event, Event::Touch(Gesture::Tap(..)) | Event::Button(_)) {
                    self.close(panel, host)
                } else {
                    Ok(false)
                };
            }
            Some(View::Light(settings, _)) => {
                match settings.input(event) {
                    L::None => return Ok(false),
                    L::Close => return self.close(panel, host),
                    L::Sleep => return self.sleep(panel, host),
                    L::Light(level, warmth) => {
                        if host.light(level, warmth).is_ok() {
                            self.levels = (level, warmth);
                        } else {
                            *settings = settings::Settings::new(self.levels.0, self.levels.1);
                        }
                    }
                    L::Redraw => {}
                }
                return self.redraw(panel);
            }
            Some(View::Menu(menu)) => {
                let next = match menu.input(event) {
                    M::None => return Ok(false),
                    M::Redraw => return self.redraw(panel),
                    M::Close => return self.close(panel, host),
                    M::Light => return self.light_panel(panel, host),
                    M::Sleep => return self.sleep(panel, host),
                    M::Library => Button::HoldMiddle,
                    M::Typography => Button::Middle,
                    M::Tools => Button::Tools,
                };
                // These commands replace the menu with another surface. Avoid
                // a full refresh of the page in between the two overlays.
                self.overlay = None;
                self.app.session.resume_reading();
                self.app.state = State::Awake;
                Event::Button(next)
            }
        };
        self.app.step(panel, event, &LABELS)?;
        Ok(false)
    }
}
