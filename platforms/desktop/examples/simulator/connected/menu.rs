mod field;
#[cfg(test)]
mod review;
use super::{Device, Key, invalid, panel};
use sinopia_core::{
    Display, Frame, PixelFormat,
    controls::{Command, move_focus},
    touch::{Direction, Gesture},
};
use std::io;

pub(super) struct Menu<'a, D> {
    display: &'a mut D,
    keys: &'a mut dyn Iterator<Item = Key>,
    frame: Frame,
    ended: bool,
}

impl<'a, D: Display<Error = io::Error>> Menu<'a, D> {
    pub fn new(
        device: Device,
        display: &'a mut D,
        keys: &'a mut dyn Iterator<Item = Key>,
    ) -> io::Result<Self> {
        let (w, h, format) = match device {
            Device::X4Pro | Device::X4Daily => (480, 800, PixelFormat::Mono1),
            Device::Waveshare => (800, 480, PixelFormat::Mono1),
            Device::Pw5 => (1236, 1648, PixelFormat::Gray8),
            Device::Pw6 => (1264, 1680, PixelFormat::Gray8),
        };
        let frame = Frame::with_format(w, h, format, usize::from(w) * usize::from(h))
            .map_err(io::Error::other)?;
        Ok(Self {
            display,
            keys,
            frame,
            ended: false,
        })
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    fn show(
        &mut self,
        title: &str,
        details: &[String],
        items: &[String],
        selected: usize,
    ) -> io::Result<panel::Layout> {
        let layout = panel::draw(&mut self.frame, title, details, items, selected)?;
        self.display.present(&self.frame)?;
        Ok(layout)
    }

    pub fn status(&mut self, title: &str) -> io::Result<()> {
        self.show(title, &["Please wait…".into()], &[], 0).map(drop)
    }

    pub fn note(&mut self, title: &str, message: &str) -> io::Result<()> {
        self.pick(title, &[message.into()], &["Continue".into()])?;
        Ok(())
    }

    pub fn confirm(&mut self, title: &str, what: &str, action: &str) -> io::Result<bool> {
        Ok(self.pick(title, &[what.into()], &["Cancel".into(), action.into()])? == Some(1))
    }

    pub fn pick(
        &mut self,
        title: &str,
        details: &[String],
        items: &[String],
    ) -> io::Result<Option<usize>> {
        if items.is_empty() {
            return Err(invalid("Empty menu"));
        }
        let mut selected = 0;
        let mut layout = self.show(title, details, items, selected)?;
        while let Some(key) = self.keys.next() {
            let focus = match key {
                Key::Touch(Gesture::Tap(x, y)) => match layout.tap(x, y) {
                    Some(panel::Hit::Row(index)) => return Ok(Some(index)),
                    Some(panel::Hit::Back) => return Ok(None),
                    None => continue,
                },
                // Scroll to the nearest hidden row, keeping some context.
                // With every row visible, move focus one step without activating.
                Key::Touch(Gesture::Swipe(Direction::Up)) if layout.visible < items.len() => {
                    (layout.first + layout.visible).min(items.len() - 1)
                }
                Key::Touch(Gesture::Swipe(Direction::Down)) if layout.visible < items.len() => {
                    layout.first.saturating_sub(1)
                }
                Key::Back | Key::Connect => return Ok(None),
                Key::Select => return Ok(Some(selected)),
                Key::Down | Key::Right | Key::Touch(Gesture::Swipe(Direction::Up)) => {
                    move_focus(selected, items.len(), Command::Down)
                }
                Key::Up | Key::Left | Key::Touch(Gesture::Swipe(Direction::Down)) => {
                    move_focus(selected, items.len(), Command::Up)
                }
                Key::Touch(_)
                | Key::Drag(..)
                | Key::Text(_)
                | Key::Erase
                | Key::Menu
                | Key::Sleep
                | Key::Wake
                | Key::Home
                | Key::Idle
                | Key::HoldHome
                | Key::Power => {
                    continue;
                }
            };
            if focus != selected {
                selected = focus;
                layout = self.show(title, details, items, selected)?;
            }
        }
        self.ended = true;
        Ok(None)
    }

    pub fn query(&mut self) -> io::Result<Option<String>> {
        Ok(self
            .edit("Search catalog", "", false, 32)?
            .filter(|text| !text.trim().is_empty()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Direction::{Left, Up};
    use Gesture::{Hold, Swipe, Tap};
    use Key::{Back, Connect, Down, Select, Touch};
    struct TestPanel(usize);
    impl Display for TestPanel {
        type Error = io::Error;
        fn present(&mut self, _: &Frame) -> io::Result<()> {
            self.0 += 1;
            Ok(())
        }
    }

    #[test]
    fn search_accepts_keyboard_input_and_requires_explicit_submit() {
        use Key::{Erase, Text};
        for (input, expected) in [
            (
                vec![Text('c'), Text('q'), Erase, Text('m'), Select],
                Some("cm"),
            ),
            (vec![Text('a'), Back], None),
            (vec![Text('a')], None),
            (vec![Text(' '), Select], None),
        ] {
            let mut keys = input.into_iter();
            let mut display = TestPanel(0);
            let mut menu = Menu::new(Device::Waveshare, &mut display, &mut keys).unwrap();
            assert_eq!(menu.query().unwrap().as_deref(), expected);
        }
    }

    #[test]
    fn cancellation_is_default_and_eof_never_confirms() {
        for keys in [
            vec![],
            vec![Select],
            vec![Down],
            vec![Down, Back],
            vec![Down, Connect],
            vec![Touch(Tap(240, 125))],
            vec![Touch(Tap(240, 780)), Down, Select],
            vec![Touch(Swipe(Up))],
            vec![
                Touch(Tap(240, 30)),
                Touch(Tap(240, 85)),
                Touch(Tap(240, 200)),
                Touch(Tap(9, 175)),
                Touch(Hold(240, 175)),
                Touch(Swipe(Left)),
                Select,
            ],
        ] {
            let mut keys = keys.into_iter();
            let mut display = TestPanel(0);
            let mut menu = Menu::new(Device::X4Pro, &mut display, &mut keys).unwrap();
            assert!(
                !menu
                    .confirm("Confirm", "The Tide Clock", "Push local")
                    .unwrap()
            );
        }
    }

    #[test]
    fn tap_any_visible_catalog_entry_after_scrolling_either_way() {
        let items: Vec<_> = (0..35).map(|i| format!("Book {i}")).collect();
        let next = Touch(Swipe(Up));
        let prev = Touch(Swipe(Direction::Down));
        let top = Touch(Tap(240, 85));
        let bottom = Touch(Tap(240, 735));
        // Fourteen visible rows in portrait. After the first upward swipe,
        // entry 14 is focused and entries 7 through 20 are visible.
        for (keys, expected) in [
            (vec![bottom], 13),
            (vec![next, top], 7),
            (vec![next, bottom], 20),
            (vec![next, next, next, bottom], 34),
            (vec![next, prev, top], 0),
            (vec![next, prev, bottom], 13),
            (vec![next, Select], 14),
        ] {
            let mut keys = keys.into_iter();
            let mut display = TestPanel(0);
            let mut menu = Menu::new(Device::X4Pro, &mut display, &mut keys).unwrap();
            assert_eq!(menu.pick("Catalog", &[], &items).unwrap(), Some(expected));
            assert_eq!(keys.next(), None);
        }
    }
}
