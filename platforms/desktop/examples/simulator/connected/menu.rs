mod field;
use super::{Device, Key, invalid, panel};
use sinopia_core::{
    Display, Frame, PixelFormat,
    controls::{Command, move_focus},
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
            Device::X4Pro => (480, 800, PixelFormat::Mono1),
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
    ) -> io::Result<()> {
        panel::draw(&mut self.frame, title, details, items, selected)?;
        self.display.present(&self.frame)
    }

    pub fn status(&mut self, title: &str) -> io::Result<()> {
        self.show(title, &["Please wait…".into()], &[], 0)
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
        self.show(title, details, items, selected)?;
        while let Some(key) = self.keys.next() {
            let direction = match key {
                Key::Back | Key::Connect => return Ok(None),
                Key::Select => return Ok(Some(selected)),
                Key::Down | Key::Right => Command::Down,
                Key::Up | Key::Left => Command::Up,
                Key::Text(_) | Key::Erase | Key::Menu => continue,
            };
            let focus = move_focus(selected, items.len(), direction);
            if focus != selected {
                selected = focus;
                self.show(title, details, items, selected)?;
            }
        }
        self.ended = true;
        Ok(None)
    }

    // Button-only editor. Bounded input and explicit submit, never a request
    // per keystroke. Back from a letter group retains the previous text.
    pub fn query(&mut self) -> io::Result<Option<String>> {
        const GROUPS: [&str; 6] = ["abcdef", "ghijkl", "mnopqr", "stuvwx", "yz0123", "456789"];
        let rows = [
            "Search",
            "Space",
            "Delete",
            "a b c d e f",
            "g h i j k l",
            "m n o p q r",
            "s t u v w x",
            "y z 0 1 2 3",
            "4 5 6 7 8 9",
        ]
        .map(String::from);
        let mut text = String::new();
        while !self.ended {
            let prompt = [format!("{}_", text)];
            match self.pick("Search catalog", &prompt, &rows)? {
                None => break,
                Some(0) if !text.trim().is_empty() => return Ok(Some(text)),
                Some(0) => self.note(
                    "Search catalog",
                    "Choose letters to enter a title or author.",
                )?,
                Some(2) => {
                    text.pop();
                }
                Some(_) if text.len() == 32 => {
                    self.note("Search catalog", "Limit of 32 characters.")?
                }
                Some(1) => text.push(' '),
                Some(index) => {
                    let letters: Vec<_> =
                        GROUPS[index - 3].chars().map(|c| c.to_string()).collect();
                    if let Some(i) = self.pick("Add letter", &prompt, &letters)? {
                        text.push_str(&letters[i]);
                    }
                }
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Key::{Back, Connect, Down, Select};
    struct TestPanel(usize);
    impl Display for TestPanel {
        type Error = io::Error;
        fn present(&mut self, _: &Frame) -> io::Result<()> {
            self.0 += 1;
            Ok(())
        }
    }

    #[test]
    fn submit_after_editing_and_backing_out_of_a_letter_group() {
        let group = [Down, Down, Down, Select];
        let mut keys = group
            .into_iter()
            .chain([Select, Down, Select, Down, Down, Select])
            .chain(group)
            .chain([Back])
            .chain(group)
            .chain([Down, Select, Select]);
        let mut display = TestPanel(0);
        let mut menu = Menu::new(Device::Waveshare, &mut display, &mut keys).unwrap();
        assert_eq!(menu.query().unwrap().as_deref(), Some("ab"));
    }

    #[test]
    fn cancellation_is_default_and_eof_never_confirms() {
        for keys in [
            vec![],
            vec![Select],
            vec![Down],
            vec![Down, Back],
            vec![Down, Connect],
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
}
