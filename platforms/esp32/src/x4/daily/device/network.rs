//! Device-wide Wi-Fi and Tailscale settings. The radio runs only during
//! explicit actions. A saved network is not evidence of a live connection.
use super::{
    Frame, Item, Page, Panel, Result,
    list::{chevron, fill, icon, invert, outline},
};
use sinopia_core::{PixelFormat, controls::bookshelf::Labels};

fn center(item: Item, index: usize) -> usize {
    match item {
        Item::Toggle => 143,
        Item::Networks => 342,
        Item::Account(false) => 426,
        Item::Account(true) => 510,
        Item::SignIn => 592,
        Item::SignOut => 714,
        _ => 143 + 87 * index,
    }
}

impl Panel {
    pub(super) fn network_tap(&self, x: u16, y: u16) -> Option<Item> {
        if (24..132).contains(&x) && (14..74).contains(&y) {
            return Some(Item::Back);
        }
        if !(24..456).contains(&x) {
            return None;
        }
        self.rows.iter().enumerate().find_map(|(i, (item, _))| {
            if matches!(item, Item::Toggle) && (x >= 240) == self.active.is_some() {
                return None;
            }
            (center(*item, i).abs_diff(usize::from(y)) < 37).then_some(*item)
        })
    }

    pub(super) fn draw_network(&self, frame: &mut Frame) -> Result<()> {
        if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
            return Err("Expected portrait X4 display".into());
        }
        frame.clear();
        let font = Labels::new(sinopia_fonts::SANS)?;
        let heading = Labels::new(crate::x4::UI_FONT)?;
        let wifi = matches!(self.page, Page::Wifi);
        heading.line(
            frame,
            42.,
            if wifi { "Wi-Fi" } else { "Tailscale" },
            140..340,
            44,
            true,
        );
        outline(frame, 24, 14, 108, 60);
        chevron(frame, 42, 44, false);
        font.line(frame, 26., "Back", 53..126, 44, true);
        if self.focus == self.rows.len() {
            invert(frame, 24, 132, 14, 60);
        }
        fill(frame, 24, 86, 432, 2);
        let on = self.active.is_some();
        for (i, (item, name)) in self.rows.iter().enumerate() {
            let y = center(*item, i);
            match item {
                Item::Toggle => {
                    outline(frame, 24, y - 37, 432, 74);
                    font.line(frame, 29., "Off", 24..240, y, true);
                    font.line(frame, 29., "On", 240..456, y, true);
                    let x = if on { 240 } else { 24 };
                    invert(frame, x, x + 216, y - 37, 74);
                    icon(frame, Item::Private, 240, &heading);
                    heading.line(frame, 36., "sinopia-x4", 78..456, 240, false);
                }
                Item::Network(_) => {
                    icon(frame, Item::Networks, y, &heading);
                    // All supported SSIDs are printable ASCII of length <=32.
                    // Split at a byte boundary so similar names are distinguishable.
                    if font.fit(26., name, 349) == name.len() {
                        font.line(frame, 26., name, 75..424, y, false);
                    } else {
                        let (a, b) = name.split_at(name.len() / 2);
                        font.line(frame, 22., a, 75..424, y - 14, false);
                        font.line(frame, 22., b, 75..424, y + 14, false);
                    }
                    chevron(frame, 444, y, true);
                    fill(frame, 24, y + 42, 432, 1);
                }
                Item::Networks | Item::Account(_) => {
                    icon(frame, *item, y, &heading);
                    font.line(frame, 27., name, 75..266, y, false);
                    if matches!(item, Item::Account(_)) {
                        font.line(
                            frame,
                            23.,
                            if on { "Tailscale" } else { "Direct HTTPS" },
                            270..424,
                            y,
                            true,
                        );
                    }
                    chevron(frame, 444, y, true);
                    fill(frame, 24, y + 41, 432, 1);
                }
                Item::Add | Item::SignIn | Item::SignOut => {
                    outline(frame, 24, y - 37, 432, 74);
                    font.line(
                        frame,
                        28.,
                        if *item == Item::SignIn {
                            name
                        } else if *item == Item::Add {
                            "+  Add network"
                        } else {
                            "Sign out…"
                        },
                        24..456,
                        y,
                        true,
                    );
                }
                _ => return Err("Unexpected network control".into()),
            }
            if self.focus == i {
                fill(frame, 12, y - 29, 5, 58);
            }
        }
        if let Some(note) = self.note {
            font.line(
                frame,
                22.,
                note,
                24..456,
                if wifi { 638 } else { 651 },
                true,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tapping_the_selected_route_is_idempotent_and_never_signs_out() {
        let mut menu = Panel::new(Page::Tailnet).unwrap();
        menu.add(Item::Toggle, "").unwrap();
        menu.add(Item::SignOut, "").unwrap();
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        for (active, here, other) in [(false, 125, 355), (true, 355, 125)] {
            menu.active = active.then_some(0);
            menu.draw(&mut frame).unwrap();
            assert!(menu.network_tap(here, 143).is_none());
            assert!(menu.network_tap(other, 143) == Some(Item::Toggle));
            assert!(menu.network_tap(240, 714) == Some(Item::SignOut));
            assert!(menu.network_tap(76, 42) == Some(Item::Back));
        }
    }

    #[test]
    fn wifi_targets_include_long_saved_names_and_the_add_action() {
        let mut menu = Panel::new(Page::Wifi).unwrap();
        menu.add(Item::Network(0), &"W".repeat(32)).unwrap();
        menu.add(Item::Add, "Add network").unwrap();
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        menu.draw(&mut frame).unwrap();
        assert!(menu.network_tap(240, 143) == Some(Item::Network(0)));
        assert!(menu.network_tap(240, 230) == Some(Item::Add));
        assert!(menu.network_tap(240, 714).is_none());
    }
}
