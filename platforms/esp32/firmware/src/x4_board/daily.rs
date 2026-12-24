//! Physical offline reading. Keep the last acknowledged reader frame intact
//! while a separate settings frame is visible. No background sync or radio.
use super::{idle, power, settings, touch};
use sinopia_core::{Display, Frame, PixelFormat};
use sinopia_esp32::x4::{App, Event, SHELF_LABELS, light};
use std::{io, path::Path};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn frame() -> Result<Frame> {
    let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000)?;
    #[cfg(not(test))]
    if !crate::memory::in_psram(frame.pixels()) {
        return Err("X4 frame outside PSRAM".into());
    }
    Ok(frame)
}

struct Overlay {
    controls: settings::Settings,
    frame: Frame,
    battery: Option<(u8, bool)>,
}

pub(super) struct Reader<'a> {
    root: &'a Path,
    pub(super) app: App<'a>,
    overlay: Option<Overlay>,
    lamp: Option<power::Light>,
    levels: (u8, u8),
    saved: (u8, u8),
}

impl<'a> Reader<'a> {
    pub(super) fn open(root: &'a Path) -> Result<Self> {
        let app = App::open(root, frame()?)?;
        let levels = light::load(root).unwrap_or(light::DEFAULT);
        let lamp = power::Light::open()
            .and_then(|mut lamp| {
                lamp.set(levels.0, levels.1)?;
                Ok(lamp)
            })
            .inspect_err(|_| println!("X4 frontlight unavailable"))
            .ok();
        Ok(Self {
            root,
            app,
            overlay: None,
            lamp,
            levels,
            saved: levels,
        })
    }

    fn save(&mut self) {
        if self.levels != self.saved {
            match light::save(self.root, self.levels) {
                Ok(()) => self.saved = self.levels,
                Err(_) => println!("X4 frontlight save failed"),
            }
        }
    }

    /// Return true only after suspending the reader for a cold restart.
    pub(super) fn step(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        power: Option<idle::Action>,
        event: Option<Event>,
        touch: &mut Option<touch::Touch>,
    ) -> Result<bool> {
        use settings::Action;
        let action = match (power, &mut self.overlay) {
            (Some(idle::Action::Sleep), _) => Action::Sleep,
            (Some(idle::Action::Settings), Some(_)) => Action::Close,
            (Some(idle::Action::Settings), None) => {
                let frame = frame()?;
                self.app.step(panel, Event::Sleep, &SHELF_LABELS)?;
                let battery = touch.as_mut().and_then(touch::Touch::battery);
                println!("X4 settings battery={battery:?}");
                self.overlay = Some(Overlay {
                    controls: settings::Settings::new(self.levels.0, self.levels.1),
                    frame,
                    battery,
                });
                Action::Redraw
            }
            (None, Some(view)) => event.map_or(Action::None, |e| view.controls.input(e)),
            (None, None) => {
                if let Some(event) = event {
                    self.app.step(panel, event, &SHELF_LABELS)?;
                }
                return Ok(false);
            }
        };
        match action {
            Action::None => return Ok(false),
            Action::Sleep => {
                if !self.app.sleeping() {
                    self.app.step(panel, Event::Sleep, &SHELF_LABELS)?;
                }
                self.save();
                return Ok(true);
            }
            Action::Close => {
                self.overlay = None;
                self.save();
                self.app.step(panel, Event::Wake, &SHELF_LABELS)?;
                return Ok(false);
            }
            Action::Light(level, warmth) => {
                if let Some(lamp) = &mut self.lamp {
                    if lamp.set(level, warmth).is_ok() {
                        self.levels = (level, warmth);
                    } else {
                        self.lamp = None;
                        println!("X4 frontlight disabled");
                    }
                }
            }
            Action::Redraw => {}
        }
        let view = self.overlay.as_mut().ok_or("missing X4 settings")?;
        if self.lamp.is_none() && matches!(action, Action::Light(..)) {
            view.controls = settings::Settings::new(self.levels.0, self.levels.1);
        }
        view.controls.draw(&mut view.frame, view.battery)?;
        panel.present(&view.frame)?;
        Ok(false)
    }
}

#[cfg(not(test))]
pub(super) fn run() -> Result<()> {
    use super::{Bus, Panel, card::Card, pins::Pins};
    use sinopia_esp32::{
        waveshare::Buttons,
        x4::{UI_FONT, input::PageKeys},
    };
    let mut panel = Panel::open(Pins::open()?, true)?.ok_or("X4 display unavailable")?;
    panel.0.enable_keys()?;
    let card = match Card::mount() {
        Ok(card) => card,
        Err(error) => {
            println!("X4 card unavailable: {error}");
            let mut message = frame()?;
            sinopia_core::controls::draw_list(
                &mut message,
                UI_FONT,
                "Check SD card",
                &["Insert a FAT card with EPUBs", "Press Power to retry"],
                0,
            )?;
            panel.present(&message)?;
            return Ok(());
        }
    };
    println!("X4 card mounted");
    {
        let mut reader = Reader::open(card.root())?;
        let mut touch = touch::Touch::open().ok();
        let mut keys = PageKeys::default();
        reader.app.start(&mut panel)?;
        println!(
            "X4 daily ready touch={} light={} shelf={} entries={}",
            touch.is_some(),
            reader.lamp.is_some(),
            reader.app.session().library_open(),
            reader.app.session().shelf().map_or(0, |s| s.books().len())
        );
        crate::memory::checkpoint("daily-ready");
        let mut timer = idle::Idle::new(panel.0.now_ms());
        loop {
            std::thread::sleep(std::time::Duration::from_millis(Buttons::POLL_MS));
            let (left, right) = panel.0.levels();
            let high = panel.0.power_high();
            let now = panel.0.now_ms();
            let key = if high {
                keys.sample(left, right)
            } else {
                keys = PageKeys::default();
                None
            };
            // Always drain touch, even when keys have priority.
            let gesture = touch::sample(&mut touch, !high || !left || !right || key.is_some());
            let input = key.or(gesture);
            if input.is_some() || !left || !right {
                timer.activity(now);
            }
            let action = timer.sample(now, high);
            let event = input.or_else(|| {
                (reader.overlay.is_none() && reader.app.session().tools().loading())
                    .then_some(Event::Poll)
            });
            if action.is_none() && event.is_none() {
                continue;
            }
            if reader.step(&mut panel, action, event, &mut touch)? {
                break;
            }
            if action.is_some() || input.is_some() {
                let session = reader.app.session();
                println!(
                    "X4 reader shelf={} settings={} turns={} size={} anchor={:?}",
                    session.library_open(),
                    reader.overlay.is_some(),
                    session.tools().totals().turns,
                    session.screen().size(),
                    session.displayed()
                );
                crate::memory::checkpoint("daily-input");
            }
        }
    }
    card.close()?;
    let mut message = frame()?;
    sinopia_core::controls::draw_list(
        &mut message,
        UI_FONT,
        "Sinopia",
        &["Sleeping", "Press Power to wake"],
        0,
    )?;
    panel.present(&message)?;
    println!("X4 sleep card=closed");
    Ok(())
}
