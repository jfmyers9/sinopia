//! Local BookOrbit field editing. Only explicit submission returns a value.
mod touch;

use super::{Key, Menu, invalid};
use sinopia_core::{
    Display, PixelFormat,
    controls::{Command, move_focus},
};
use std::{io, sync::atomic::Ordering};

struct Editing;

impl Editing {
    fn enter() -> Self {
        crate::EDITING.store(true, Ordering::Release);
        Self
    }
}

impl Drop for Editing {
    fn drop(&mut self) {
        crate::EDITING.store(false, Ordering::Release);
    }
}

// Printable ASCII, with URL punctuation first. Space has its own key.
const GROUPS: [&str; 11] = [
    ":/.-_@?",
    "0123456789",
    "abcdefghi",
    "jklmnopqr",
    "stuvwxyz",
    "ABCDEFGHI",
    "JKLMNOPQR",
    "STUVWXYZ",
    "!#$%&*+=",
    "[](){}<>",
    "\"',;\\^`|~",
];

#[derive(Clone, Copy)]
enum Keyboard {
    Typing,
    Groups,
    Characters(&'static str),
}

enum Edit {
    Submit,
    Cancel,
    Shift,
    Symbols,
    Delete,
    Clear,
    Add(char),
    Show(Keyboard),
}

impl Keyboard {
    fn rows(self, blocked: bool) -> Vec<String> {
        let submit = if blocked { "Done unavailable" } else { "Done" };
        match self {
            Self::Typing => Vec::new(),
            Self::Groups => {
                let actions = [submit, "Delete last", "Clear all", "Space"];
                let groups = GROUPS
                    .iter()
                    .map(|s| s.chars().flat_map(|c| [c, ' ']).collect());
                actions
                    .into_iter()
                    .map(String::from)
                    .chain(groups)
                    .collect()
            }
            Self::Characters(group) => group.chars().map(|c| c.to_string()).collect(),
        }
    }

    fn select(self, focus: usize) -> Edit {
        match (self, focus) {
            (Self::Typing, _) | (Self::Groups, 0) => Edit::Submit,
            (Self::Groups, 1) => Edit::Delete,
            (Self::Groups, 2) => Edit::Clear,
            (Self::Groups, 3) => Edit::Add(' '),
            (Self::Groups, index) => Edit::Show(Self::Characters(GROUPS[index - 4])),
            (Self::Characters(group), index) => Edit::Add(char::from(group.as_bytes()[index])),
        }
    }
}

fn printable(c: char) -> bool {
    !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}')
}

// Keep the cursor visible even for an unbroken URL. A secret never enters
// a label, including when editing an existing value or showing a warning.
fn preview(value: &str, secret: bool) -> String {
    if secret {
        let count = value.chars().count();
        return if count > 20 {
            format!("••••••••  ({count} characters)")
        } else {
            format!("{}_", "•".repeat(count))
        };
    }
    let (prefix, tail) = match value.char_indices().rev().nth(35) {
        Some((at, _)) if at > 0 => ("…", &value[at..]),
        _ => ("", value),
    };
    format!("{prefix}{tail}_")
}

impl<D: Display<Error = io::Error>> Menu<'_, D> {
    /// Select accepts even an empty value. Back or input EOF discards it.
    /// An invalid initial value is a caller error. Rejected keystrokes
    /// require an explicit delete or clear before submission can resume.
    pub fn edit(
        &mut self,
        title: &str,
        initial: &str,
        secret: bool,
        max_bytes: usize,
    ) -> io::Result<Option<String>> {
        let _editing = Editing::enter();
        if initial.len() > max_bytes || !initial.chars().all(printable) {
            return Err(invalid("Invalid initial field value"));
        }
        let mut value = initial.to_owned();
        let mut keyboard = Keyboard::Typing;
        let mut layout = touch::Layout::default();
        let mut painted = None;
        let mut warning: Option<String> = None;
        let toolbar = match self.frame.format() {
            PixelFormat::Mono1 => "Tools",
            PixelFormat::Gray8 => "Menu",
        };

        while !self.ended {
            let mut details = vec![preview(&value, secret)];
            let rows = keyboard.rows(warning.is_some());
            let mut focus = 0;
            if matches!(keyboard, Keyboard::Typing) {
                let state = (layout, warning.is_some());
                if painted != Some(state) {
                    layout.draw(&mut self.frame, warning.is_some())?;
                    painted = Some(state);
                }
                touch::header(
                    &mut self.frame,
                    title,
                    &details[0],
                    toolbar,
                    warning.as_deref(),
                )?;
                self.display.present(&self.frame)?;
            } else {
                painted = None;
                details.push(if matches!(keyboard, Keyboard::Groups) {
                    format!("Choose a group · {toolbar} to type")
                } else {
                    format!("Choose a key · {toolbar} for groups")
                });
                details.extend(warning.iter().cloned());
                self.show(title, &details, &rows, focus)?;
            }
            let edit = loop {
                let direction = match self.keys.next() {
                    Some(
                        Key::Drag(..)
                        | Key::Sleep
                        | Key::Wake
                        | Key::Home
                        | Key::Idle
                        | Key::HoldHome
                        | Key::Power,
                    ) => {
                        continue;
                    }
                    Some(Key::Up | Key::Left) => Command::Up,
                    Some(Key::Down | Key::Right) => Command::Down,
                    Some(Key::Touch(gesture)) => {
                        if matches!(keyboard, Keyboard::Typing)
                            && let Some(edit) = layout.hit(&self.frame, gesture)
                        {
                            break edit;
                        }
                        continue;
                    }
                    Some(Key::Back | Key::Connect) => return Ok(None),
                    Some(Key::Menu) => {
                        break Edit::Show(match keyboard {
                            Keyboard::Groups => Keyboard::Typing,
                            _ => Keyboard::Groups,
                        });
                    }
                    Some(Key::Select) => break keyboard.select(focus),
                    Some(Key::Text(c)) => {
                        keyboard = Keyboard::Typing;
                        break Edit::Add(c);
                    }
                    Some(Key::Erase) => {
                        keyboard = Keyboard::Typing;
                        break Edit::Delete;
                    }
                    None => {
                        self.ended = true;
                        return Ok(None);
                    }
                };
                if !rows.is_empty() {
                    focus = move_focus(focus, rows.len(), direction);
                    self.show(title, &details, &rows, focus)?;
                }
            };
            // After picking a character, offer the groups again with Done
            // focused. Physical typing always returns to the touch field.
            if matches!(keyboard, Keyboard::Characters(_)) {
                keyboard = Keyboard::Groups;
            }
            match edit {
                Edit::Cancel => return Ok(None),
                Edit::Shift => layout.shift(),
                Edit::Symbols => layout.symbols(),
                Edit::Show(next) => keyboard = next,
                Edit::Clear => {
                    value.clear();
                    warning = None;
                }
                Edit::Delete => {
                    value.pop();
                    warning = None;
                }
                Edit::Submit if warning.is_none() => return Ok(Some(value)),
                Edit::Add(c) if !printable(c) => {
                    warning = Some("Invalid character. Delete or clear.".into());
                }
                Edit::Add(c) if c.len_utf8() > max_bytes - value.len() => {
                    warning = Some(format!("Limit {max_bytes} bytes. Delete or clear."));
                }
                Edit::Add(c) if warning.is_none() => value.push(c),
                _ => {}
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Device,
        Key::{Back, Down, Erase, Select, Text, Touch},
    };
    use sinopia_core::{
        Frame,
        touch::{Direction, Gesture::*},
    };

    #[derive(Default)]
    struct Panel {
        frames: Vec<u32>,
        fail_at: Option<usize>,
    }

    impl Display for Panel {
        type Error = io::Error;
        fn present(&mut self, frame: &Frame) -> io::Result<()> {
            if self.fail_at == Some(self.frames.len()) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            self.frames.push(sinopia_esp32::checksum(frame));
            Ok(())
        }
    }

    fn edit(
        device: Device,
        initial: &str,
        secret: bool,
        limit: usize,
        input: impl IntoIterator<Item = Key>,
    ) -> (Option<String>, bool, Vec<u32>) {
        let mut panel = Panel::default();
        let mut keys = input.into_iter();
        let mut menu = Menu::new(device, &mut panel, &mut keys).unwrap();
        let result = menu.edit("Field", initial, secret, limit).unwrap();
        (result, menu.ended(), panel.frames)
    }

    // Independent of the drawing code, like a replay in framebuffer pixels.
    fn center(w: usize, h: usize, row: usize, col: usize) -> Key {
        let x = (2 * col + 1) * w / if row == 5 { 12 } else { 20 };
        let y = h / 3 + (2 * row + 1) * (h - h / 3) / 12;
        Touch(Tap(x as u16, y as u16))
    }

    #[test]
    fn touch_alone_enters_a_server_and_username() {
        let tap = |r, c| center(480, 800, r, c);
        let rows = "1234567890qwertyuiopasdfghjkl:zxcvbnm./-@_?!#&=+%~";
        for target in ["https://127.0.0.1:8123", "a_b-4@example.org"] {
            let keys = target
                .chars()
                .map(|c| {
                    let i = rows.find(c).unwrap();
                    tap(i / 10, i % 10)
                })
                .chain([tap(5, 5)]);
            let (value, ended, _) = edit(Device::X4Pro, "", false, 160, keys);
            assert_eq!(value.as_deref(), Some(target));
            assert!(!ended);
        }
    }

    #[test]
    fn masked_taps_never_echo_a_key_and_block_partial_submission() {
        let tap = |r, c| center(800, 480, r, c);
        let enter = |column, expected| {
            let keys = [
                tap(5, 0),
                tap(1, column),
                tap(2, column), // Shift stays on
                tap(5, 1),
                tap(2, 0),
                tap(5, 1), // [
                tap(0, 1),
                tap(5, 5), // overflow, Done must fail
                tap(5, 3),
                tap(3, column),
                tap(5, 5),
            ];
            let (value, ended, frames) = edit(Device::Waveshare, "", true, 3, keys);
            assert!(value.as_deref() == Some(expected) && !ended);
            frames
        };
        let frames = enter(0, "QAZ");
        assert_eq!(frames, enter(1, "WSX"));
        assert_ne!(frames[1], frames[2]);
    }

    #[test]
    fn button_groups_and_typing_can_return_to_the_same_touch_layout() {
        let tap = |r, c| center(480, 800, r, c);
        let keys = [
            tap(5, 1),
            Key::Menu,
            Key::Menu, // show symbols again
            tap(2, 9),
            tap(5, 1),
            tap(5, 0),
            tap(1, 0),
            Key::Menu,
            Text('é'),
            tap(5, 0),
            tap(1, 0),
            tap(5, 5),
        ];
        let (value, _, frames) = edit(Device::X4Pro, "", false, 5, keys);
        assert_eq!(frames[1], frames[3]);
        assert_eq!(value.as_deref(), Some("\\Qéq"));
    }

    #[test]
    fn search_ignores_gutters_stray_gestures_and_cancels_without_submitting() {
        for (device, w, h) in [(Device::Pw5, 1236, 1648), (Device::Pw6, 1264, 1680)] {
            let tap = |r, c| center(w, h, r, c);
            let mut keys = [
                tap(2, 0),
                Touch(Tap(1, 1)),
                Touch(Tap((w / 10) as u16, (h / 2) as u16)),
                Touch(Tap(w as u16, h as u16)),
                Touch(Swipe(Direction::Right)),
                Touch(Hold((11 * w / 12) as u16, (17 * h / 18) as u16)),
                tap(5, 2),
                tap(3, 4),
                tap(5, 5),
                tap(1, 1),
                tap(5, 4),
            ]
            .into_iter();
            let mut panel = Panel::default();
            let mut menu = Menu::new(device, &mut panel, &mut keys).unwrap();
            assert_eq!(menu.query().unwrap().as_deref(), Some("a b"));
            assert_eq!(menu.query().unwrap(), None);
            assert!(!menu.ended());
            assert_eq!(panel.frames.len(), 6);
        }
    }

    #[test]
    fn shortcut_letters_spaces_and_unicode_are_literal_input() {
        let keys = [
            Text('c'),
            Text('q'),
            Text('m'),
            Text(' '),
            Text('界'),
            Erase,
            Text('é'),
            Select,
        ];
        let (value, ended, _) = edit(Device::X4Pro, " ", false, 8, keys);
        assert_eq!(value.as_deref(), Some(" cqm é"));
        assert!(!ended);
        let (blank, ended, _) = edit(Device::Pw5, "", false, 0, [Select]);
        assert_eq!(blank.as_deref(), Some(""));
        assert!(!ended);
    }

    #[test]
    fn back_and_eof_discard_edits_including_in_the_keyboard() {
        for cancel in [Back, Key::Connect] {
            let (value, ended, _) = edit(
                Device::Waveshare,
                "old",
                false,
                12,
                [Text('x'), Key::Menu, cancel],
            );
            assert!(value.is_none() && !ended);
        }
        let (value, ended, _) = edit(Device::Pw6, "old", false, 12, [Text('x')]);
        assert!(value.is_none() && ended);
    }

    #[test]
    fn password_frames_depend_on_length_only_even_in_the_picker() {
        let enter = |initial, c| {
            let (value, _, frames) = edit(
                Device::X4Pro,
                initial,
                true,
                8,
                [Text(c), Key::Menu, Down, Select, Select],
            );
            assert!(value.as_deref() == Some(initial));
            frames
        };
        let first = enter("test", 'q');
        assert_eq!(first, enter("Ωπxy", 'é'));
        assert_ne!(first[0], first[1]);
        let (_, _, public) = edit(Device::X4Pro, "test", false, 8, [Select]);
        assert_ne!(first[0], public[0]);
    }

    #[test]
    fn overflow_cannot_submit_a_prefix_and_can_be_corrected() {
        let (value, ended, frames) = edit(Device::Waveshare, "ab", true, 3, [Text('é'), Select]);
        assert!(value.is_none() && ended);
        assert_ne!(frames[0], frames[1]);
        let keys = [Text('é'), Select, Erase, Text('é'), Select];
        let (value, ended, _) = edit(Device::X4Pro, "ab", false, 3, keys);
        assert_eq!(value.as_deref(), Some("aé"));
        assert!(!ended);
        let (value, _, _) = edit(Device::X4Pro, "ab", false, 3, [Text('\n'), Select]);
        assert!(value.is_none());
    }

    #[test]
    fn long_fields_keep_the_utf8_suffix_visible_without_losing_the_prefix() {
        let initial = "é".repeat(40);
        let suffix = preview(&initial, false);
        assert!(suffix.starts_with('…') && suffix.ends_with("é_"));
        assert!(preview(&initial, true) == preview(&"x".repeat(40), true));
        let (value, _, _) = edit(Device::X4Pro, &initial, false, 81, [Text('x'), Select]);
        assert_eq!(value.unwrap(), format!("{initial}x"));
    }

    #[test]
    fn toolbar_alone_can_clear_type_mixed_case_and_symbols_and_delete() {
        let mut symbols = GROUPS.concat().into_bytes();
        symbols.sort_unstable();
        assert_eq!(symbols, (b'!'..=b'~').collect::<Vec<_>>());
        let mut keys = vec![Key::Menu];
        let mut choose = |row| {
            keys.extend(std::iter::repeat_n(Down, row));
            keys.push(Select);
        };
        choose(2); // Clear initial text
        choose(9);
        choose(0); // A
        choose(6);
        choose(1); // b
        choose(4);
        choose(0); // :
        choose(4);
        choose(1); // /
        choose(5);
        choose(2); // 2
        choose(3); // Space
        choose(1); // Delete last
        choose(0); // Done
        let (value, ended, _) = edit(Device::Waveshare, "old", false, 6, keys);
        assert_eq!(value.as_deref(), Some("Ab:/2"));
        assert!(!ended);
    }

    #[test]
    fn bad_initial_value_and_failed_refresh_do_not_consume_submit() {
        let mut panel = Panel {
            fail_at: Some(1),
            ..Panel::default()
        };
        let mut keys = [Text('x'), Select].into_iter();
        let mut menu = Menu::new(Device::X4Pro, &mut panel, &mut keys).unwrap();
        let invalid = menu.edit("Password", "abcd", true, 3);
        assert!(
            matches!(invalid, Err(e) if e.kind() == io::ErrorKind::InvalidInput && !e.to_string().contains("abcd"))
        );
        let failed = menu.edit("Password", "", true, 3);
        assert!(matches!(failed, Err(e) if e.kind() == io::ErrorKind::BrokenPipe));
        assert_eq!(keys.next(), Some(Select));
    }
}
