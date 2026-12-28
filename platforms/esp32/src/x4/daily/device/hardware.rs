//! Persistent board policy. A damaged or interrupted write keeps safe defaults.
use super::super::{Display, View, appearance, sleep::Mode};
use super::{Frame, Host, Item, Page, Panel, Path, Reader, Result, fat, io, list::*};
use alloc::format;
use sinopia_core::controls::bookshelf::Labels;

// Keep established tap targets inside their rows. The final two rows
// tighten slightly to leave room for Diagnostics and the bottom bezel.
const DEVICE_EDGES: [usize; 10] = [178, 250, 320, 390, 460, 530, 600, 668, 730, 786];
const SLEEP: [(u8, &str); 4] = [(5, "5 min"), (15, "15 min"), (30, "30 min"), (0, "Never")];
const REFRESH: [(u8, &str); 3] = [(1, "Every page"), (6, "6 pages"), (12, "12 pages")];
const FILE: &str = "x4device.txt";
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::x4::daily) struct Options {
    pub minutes: u8,
    pub refresh: u8,
    pub reverse: bool,
    pub sleep: Mode,
}
fn label(list: &[(u8, &'static str)], v: u8) -> Option<&'static str> {
    list.iter().find(|x| x.0 == v).map(|x| x.1)
}
fn parse(text: &str) -> Option<Options> {
    let mut fields = text.strip_suffix('\n')?.split(' ');
    let version = fields.next()?;
    let minutes = fields.next()?.parse().ok()?;
    let refresh = fields.next()?.parse().ok()?;
    let reverse = fields.next()?.parse().ok()?;
    let sleep = match version {
        "v1" => Mode::Cover,
        "v2" => Mode::parse(fields.next()?)?,
        _ => return None,
    };
    label(&SLEEP, minutes)?;
    label(&REFRESH, refresh)?;
    fields.next().is_none().then_some(Options {
        minutes,
        refresh,
        reverse,
        sleep,
    })
}
impl Options {
    pub(in crate::x4::daily) fn load(root: &Path) -> Self {
        crate::x4::preference_path(root, FILE, false)
            .and_then(|p| fat::load(&p, parse))
            .ok()
            .flatten()
            .unwrap_or(Self {
                minutes: 15,
                refresh: 6,
                reverse: false,
                sleep: Mode::Cover,
            })
    }
    pub(in crate::x4::daily) fn save(self, root: &Path) -> io::Result<()> {
        let Self {
            minutes,
            refresh,
            reverse,
            sleep,
        } = self;
        fat::save(
            &crate::x4::preference_path(root, FILE, true)?,
            &format!("v2 {minutes} {refresh} {reverse} {}\n", sleep.key()),
            parse,
        )
    }
}

impl Reader<'_> {
    pub fn drive_requested(&self) -> bool {
        self.drive_requested
    }

    /// Consume the session before the board closes FAT and presents this frame.
    pub fn into_drive_screen(mut self) -> Result<Frame> {
        if !self.drive_requested {
            return Err(io::Error::other("USB drive not requested").into());
        }
        self.flush_diagnostics();
        let mut frame = self.app.frame;
        frame.clear();
        let title = Labels::new(sinopia_fonts::SERIF)?;
        let font = Labels::new(crate::x4::UI_FONT)?;
        title.line(&mut frame, 43., "USB Drive", 24..456, 350, true);
        font.line(
            &mut frame,
            26.,
            "Eject on computer to resume",
            20..460,
            420,
            true,
        );
        Ok(frame)
    }

    pub(in crate::x4::daily) fn hardware_menu(
        &mut self,
        panel: &mut impl Display<Error = io::Error>,
        host: &impl Host,
        item: Item,
    ) -> Result<bool> {
        let mut menu = Panel::new(match item {
            Item::Install => Page::Usb,
            Item::Timer => Page::Timer,
            Item::SleepScreen => Page::SleepScreen,
            Item::Refresh => Page::Refresh,
            Item::Keys => Page::Keys,
            Item::Storage => Page::Storage(
                host.storage()
                    .filter(|(total, free)| *total > 0 && free <= total),
            ),
            Item::Fonts => Page::Fonts,
            _ => return Ok(false),
        })?;
        if matches!(menu.page, Page::Usb) && host.supports_usb_drive() {
            menu.add(Item::Drive, "USB Drive")?;
        }
        menu.populate(self)?;
        self.show(panel, host, View::Device(menu))
    }
}

fn capacity(bytes: u64) -> alloc::string::String {
    let tenths = bytes / 100_000_000;
    format!("{}.{} GB", tenths / 10, tenths % 10)
}

impl Panel {
    pub(super) fn hardware(&self) -> bool {
        matches!(
            self.page,
            Page::Device
                | Page::Diagnostics { .. }
                | Page::ClearHistory
                | Page::Usb
                | Page::Storage(_)
                | Page::Keys
                | Page::SleepScreen
                | Page::Timer
                | Page::Refresh
                | Page::Fonts
        )
    }
    pub(super) fn populate(&mut self, reader: &Reader<'_>) -> Result<()> {
        let opt = reader.options;
        let fonts = appearance::catalog(reader.root);
        match self.page {
            Page::Device => {
                self.battery = reader.battery.map(|b| b.0).filter(|&b| b <= 100);
                self.add(Item::Install, "USB transfer")?;
                self.add(Item::Timer, label(&SLEEP, opt.minutes).unwrap_or(""))?;
                self.add(Item::SleepScreen, opt.sleep.label())?;
                self.add(Item::Refresh, label(&REFRESH, opt.refresh).unwrap_or(""))?;
                self.add(
                    Item::Keys,
                    if opt.reverse { "Reversed" } else { "Standard" },
                )?;
                self.add(Item::Zones, super::zones_label(reader.zones))?;
                self.add(Item::Fonts, &format!("{}", fonts.font_count()))?;
                self.add(Item::Storage, "microSD")?;
                self.add(
                    Item::Diagnostics,
                    if reader.diagnostics_enabled() {
                        "On"
                    } else {
                        "Off"
                    },
                )?;
            }
            Page::Usb => self.add(
                Item::Start,
                if self.rows.is_empty() {
                    "Start transfer"
                } else {
                    "Serial transfer"
                },
            )?,
            Page::Storage(_) => self.add(Item::Install, "USB transfer")?,
            Page::SleepScreen => {
                for sleep in Mode::ALL {
                    self.choice(
                        Item::Choose(Options { sleep, ..opt }),
                        sleep.label(),
                        sleep == opt.sleep,
                    )?;
                }
                self.add(Item::Install, "USB transfer")?;
            }
            Page::Timer => {
                for (minutes, name) in SLEEP {
                    self.choice(
                        Item::Choose(Options { minutes, ..opt }),
                        name,
                        minutes == opt.minutes,
                    )?;
                }
            }
            Page::Refresh => {
                for (refresh, name) in REFRESH {
                    self.choice(
                        Item::Choose(Options { refresh, ..opt }),
                        name,
                        refresh == opt.refresh,
                    )?;
                }
            }
            Page::Keys => {
                for (reverse, name) in [(false, "Standard"), (true, "Reversed")] {
                    self.choice(
                        Item::Choose(Options { reverse, ..opt }),
                        name,
                        reverse == opt.reverse,
                    )?;
                }
            }
            Page::Fonts => {
                let active = appearance::defaults(reader.root).settings.font;
                for i in 0..fonts.font_count().min(6) {
                    self.choice(Item::Font(i), fonts.font_name(i), i == active)?;
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }
    fn center(&self, i: usize) -> usize {
        match self.page {
            Page::Device => (DEVICE_EDGES[i] + DEVICE_EDGES[i + 1]) / 2,
            Page::Usb if self.rows.len() == 2 && i == 0 => 620,
            Page::Usb | Page::Storage(_) => 724,
            Page::SleepScreen if i == 3 => 724,
            _ => 143 + i * 87,
        }
    }
    pub(super) fn hardware_tap(&self, x: u16, y: u16) -> Option<Item> {
        if (24..=137).contains(&x) && (12..77).contains(&y) {
            return Some(Item::Back);
        }
        if !(24..456).contains(&x) {
            return None;
        }
        if matches!(self.page, Page::Device) {
            return DEVICE_EDGES
                .windows(2)
                .position(|bounds| (bounds[0]..bounds[1]).contains(&usize::from(y)))
                .and_then(|i| self.rows.get(i))
                .map(|r| r.0);
        }
        self.rows
            .iter()
            .enumerate()
            .find_map(|(i, r)| (self.center(i).abs_diff(y.into()) <= 36).then_some(r.0))
    }
    pub(super) fn draw_hardware(&self, frame: &mut Frame) -> Result<()> {
        let title = Labels::new(crate::x4::UI_FONT)?;
        let font = Labels::new(sinopia_fonts::SANS)?;
        frame.clear();
        let heading = match self.page {
            Page::Device => "Device & USB",
            Page::Diagnostics { .. } => "Diagnostics",
            Page::ClearHistory => "Clear history?",
            Page::Usb => "USB transfer",
            Page::Keys => "Page buttons",
            Page::Storage(_) => "Storage",
            Page::Timer => "Auto sleep",
            Page::SleepScreen => "Sleep screen",
            Page::Refresh => "Full refresh",
            Page::Fonts => "Installed fonts",
            _ => unreachable!(),
        };
        title.line(frame, 40., heading, 145..454, 44, true);
        outline(frame, 24, 14, 112, 60);
        chevron(frame, 42, 44, false);
        font.line(frame, 26., "Back", 55..130, 44, true);
        if self.focus == self.rows.len() {
            invert(frame, 24, 136, 14, 60)
        }
        fill(frame, 24, 86, 432, 2);
        match self.page {
            Page::Device => {
                outline(frame, 30, 109, 43, 63);
                for y in [124, 132, 140, 148] {
                    fill(frame, 38, y, 26, 2)
                }
                fill(frame, 47, 163, 9, 3);
                title.line(frame, 38., "X4 Pro", 94..296, 142, false);
                if let Some(level) = self.battery {
                    font.line(frame, 26., &format!("{level}%"), 335..404, 142, true);
                    outline(frame, 412, 131, 38, 22);
                    fill(frame, 450, 137, 4, 10);
                    fill(frame, 416, 135, 30 * usize::from(level) / 100, 14);
                }
            }
            Page::Usb => {
                // A cable joining the computer and reader, in one-bit ink.
                outline(frame, 65, 210, 180, 114);
                fill(frame, 52, 324, 206, 6);
                title.line(frame, 42., "USB", 75..235, 267, true);
                outline(frame, 323, 182, 90, 148);
                outline(frame, 329, 190, 78, 124);
                for y in (226..280).step_by(12) {
                    fill(frame, 341, y, 54, 2)
                }
                fill(frame, 151, 330, 4, 54);
                fill(frame, 366, 330, 4, 54);
                fill(frame, 151, 384, 219, 4);
                let label = if self.rows.len() == 2 {
                    "Share entire SD card"
                } else {
                    "Fonts & sleep images"
                };
                title.line(frame, 38., label, 24..456, 477, true);
                font.line(frame, 26., "Connect a USB data cable", 24..456, 534, true);
            }
            Page::Storage(Some((total, free))) => {
                title.line(
                    frame,
                    44.,
                    &format!("{} free", capacity(free)),
                    24..456,
                    201,
                    true,
                );
                fill(frame, 24, 278, 432, 2);
                fill(
                    frame,
                    24,
                    274,
                    ((total - free) as u128 * 432 / total as u128) as usize,
                    10,
                );
                for (y, key, n) in [
                    (370, "Capacity", total),
                    (450, "Used", total - free),
                    (530, "Available", free),
                ] {
                    font.line(frame, 28., key, 28..260, y, false);
                    font.line(frame, 28., &capacity(n), 265..456, y, true);
                }
            }
            Page::Storage(None) => {
                title.line(frame, 32., "Storage unavailable", 24..456, 340, true)
            }
            _ => {}
        }
        if matches!(self.page, Page::Diagnostics { .. } | Page::ClearHistory) {
            for (i, (item, value)) in self.rows.iter().enumerate() {
                let y = self.center(i);
                outline(frame, 24, y - 36, 432, 72);
                if *item == Item::Recording {
                    font.line(frame, 29., value, 42..315, y, false);
                    let on = self.active == Some(i);
                    outline(frame, 344, y - 23, 92, 46);
                    font.line(frame, 26., if on { "On" } else { "Off" }, 344..436, y, true);
                    if on {
                        invert(frame, 344, 436, y - 23, 46)
                    }
                } else {
                    font.line(frame, 29., value, 34..446, y, true);
                }
                if self.focus == i {
                    if matches!(self.page, Page::ClearHistory) {
                        invert(frame, 24, 456, y - 36, 72)
                    } else {
                        fill(frame, 12, y - 28, 5, 56)
                    }
                }
            }
            if matches!(self.page, Page::Diagnostics { lost: true }) {
                font.line(frame, 25., "Some history was lost.", 24..456, 401, true);
            }
            if let Some(note) = self.note {
                font.line(frame, 25., note, 24..456, 446, true);
            }
            return Ok(());
        }
        for (i, (item, value)) in self.rows.iter().enumerate() {
            let y = self.center(i);
            if matches!(item, Item::Install | Item::Drive | Item::Start) {
                font.line(frame, 30., value, 70..410, y, true);
                chevron(frame, 433, y, true);
                invert(frame, 24, 456, y - 36, 72);
                if self.focus == i {
                    fill(frame, 12, y - 30, 5, 60)
                }
                continue;
            }
            if matches!(self.page, Page::Device) {
                let name = match item {
                    Item::Timer => "Auto sleep",
                    Item::SleepScreen => "Sleep screen",
                    Item::Refresh => "Full refresh",
                    Item::Keys => "Page buttons",
                    Item::Zones => "Tap zones",
                    Item::Fonts => "Installed fonts",
                    Item::Storage => "Storage",
                    Item::Diagnostics => "Diagnostics",
                    _ => unreachable!(),
                };
                let glyph = match item {
                    Item::Timer => Item::Light,
                    Item::Refresh => Item::Account(false),
                    Item::Keys => Item::Device,
                    Item::Fonts => Item::Reading,
                    Item::Storage => Item::Library,
                    _ => *item,
                };
                icon(frame, glyph, y, &title);
                font.line(frame, 28., name, 76..292, y, false);
                font.line(
                    frame,
                    if *item == Item::SleepScreen { 20. } else { 24. },
                    value,
                    292..423,
                    y,
                    true,
                );
                chevron(frame, 444, y, true);
            } else {
                font.line(frame, 28., value, 31..381, y, false);
                if self.active == Some(i) {
                    for j in 0..23 {
                        fill(frame, 391 + j, y + 7 - j.abs_diff(7), 3, 3)
                    }
                }
                if matches!(item, Item::Font(_)) {
                    chevron(frame, 444, y, true)
                }
            }
            if self.focus == i {
                fill(frame, 12, y - 28, 5, 56)
            }
            if i + 1 < self.rows.len() {
                let edge = if matches!(self.page, Page::Device) {
                    DEVICE_EDGES[i + 1]
                } else {
                    y + 37
                };
                fill(frame, 24, edge, 432, 1)
            }
        }
        if let Some(note) = self.note {
            font.line(frame, 22., note, 24..456, 770, true)
        }
        Ok(())
    }
}
