//! One explicit scan at a time. The panel owns the worker's bounded name
//! list, never a password or a radio identifier. Six names fit on screen.
//! Keep saved rows pinned while paging through the remaining names.
use super::super::{Button, Event, Gesture, connect::Networks};
use super::{Frame, Item, Labels, Page, Panel, Result, chevron, fill, icon, outline};

pub(in crate::x4::daily::device) enum Discovery {
    Unavailable,
    Idle,
    Scanning,
    Failed,
    Ready {
        names: Networks,
        page: usize,
        visible: u8,
    },
}

const ROWS: usize = 6;
const MAX_SAVED: usize = 5;

#[derive(Clone, Copy)]
struct Area {
    left: usize,
    right: usize,
    y: usize,
}

impl Area {
    fn new(item: Item, saved: usize) -> Self {
        let scan = 160 + 70 * saved;
        let (left, right, y) = match item {
            Item::Network(i) => (24, 456, 160 + 70 * i),
            Item::Nearby(i) => (24, 456, scan + 70 * (i + 1)),
            Item::Scan => (248, 456, scan),
            Item::NearbyPage(false) => (24, 166, 650),
            Item::NearbyPage(true) => (314, 456, 650),
            Item::Add => (24, 456, 736),
            _ => unreachable!("Wi-Fi control"),
        };
        Self { left, right, y }
    }

    fn hit(self, x: u16, y: u16) -> bool {
        (self.left..self.right).contains(&usize::from(x)) && self.y.abs_diff(usize::from(y)) < 32
    }

    fn button(self, frame: &mut Frame, font: &Labels<'_>, text: &str) {
        outline(frame, self.left, self.y - 32, self.right - self.left, 64);
        font.line(
            frame,
            26.,
            text,
            self.left + 4..self.right - 4,
            self.y,
            true,
        );
    }
}

impl Panel {
    fn saved_count(&self) -> usize {
        self.rows
            .iter()
            .take_while(|(item, _)| matches!(item, Item::Network(_)))
            .count()
    }

    pub(in crate::x4::daily::device) fn wifi_controls(&mut self, available: bool) -> Result<()> {
        self.page = Page::Wifi(if available {
            Discovery::Idle
        } else {
            Discovery::Unavailable
        });
        self.rebuild_wifi(false)
    }

    pub(in crate::x4::daily) fn scanning(&self) -> bool {
        matches!(self.page, Page::Wifi(Discovery::Scanning))
    }

    pub(in crate::x4::daily::device) fn begin_scan(&mut self) -> Result<()> {
        self.note = None;
        self.page = Page::Wifi(Discovery::Scanning);
        self.rebuild_wifi(true)
    }

    pub(in crate::x4::daily::device) fn cancel_scan(&self, event: Event) -> bool {
        match event {
            Event::Button(Button::Middle | Button::HoldMiddle) => true,
            Event::Touch(Gesture::Tap(x, y)) => {
                matches!(self.network_tap(x, y), Some(Item::Back | Item::Scan))
            }
            _ => false,
        }
    }

    pub(in crate::x4::daily) fn finish_scan(&mut self, names: Option<Networks>) -> Result<()> {
        if !self.scanning() {
            return Ok(());
        }
        let saved = self.saved_count();
        self.page = Page::Wifi(if let Some(mut names) = names {
            // At most 18 names against five saved ones. A network appearing
            // in both lists retains its saved actions and is never re-entered.
            let mut visible = 0u8;
            names.retain(|name| {
                if let Some(i) = self.rows[..saved].iter().position(|(_, s)| s == name) {
                    visible |= 1 << i;
                    false
                } else {
                    true
                }
            });
            Discovery::Ready {
                names,
                page: 0,
                visible,
            }
        } else {
            Discovery::Failed
        });
        self.rebuild_wifi(true)
    }

    fn pages(&self) -> usize {
        match &self.page {
            Page::Wifi(Discovery::Ready { names, .. }) => {
                names.names().len().div_ceil(ROWS - self.saved_count())
            }
            _ => 0,
        }
    }

    pub(in crate::x4::daily::device) fn page_nearby(&mut self, next: bool) -> Result<()> {
        let count = self.pages();
        if count > 1
            && let Page::Wifi(Discovery::Ready { page, .. }) = &mut self.page
        {
            *page = (*page + if next { 1 } else { count - 1 }) % count;
            self.rebuild_wifi(true)?;
        }
        Ok(())
    }

    pub(in crate::x4::daily::device) fn nearby_name(&self, i: usize) -> Option<&str> {
        if self.saved_count() >= MAX_SAVED {
            return None;
        }
        match &self.page {
            Page::Wifi(Discovery::Ready { names, page, .. }) => {
                names.names().nth(page * (ROWS - self.saved_count()) + i)
            }
            _ => None,
        }
    }

    fn rebuild_wifi(&mut self, focus_scan: bool) -> Result<()> {
        let saved = self.saved_count();
        self.rows.truncate(saved);
        self.focus = 0;
        if !matches!(self.page, Page::Wifi(Discovery::Unavailable)) {
            self.add(Item::Scan, "")?;
            if focus_scan {
                self.focus = saved;
            }
        }
        if let Page::Wifi(Discovery::Ready { names, page, .. }) = &self.page {
            let size = ROWS - saved;
            let visible = (names.names().len() - page * size).min(size);
            if visible > 0 && saved < MAX_SAVED {
                self.focus = self.rows.len();
            }
            for i in 0..visible {
                self.add(Item::Nearby(i), "")?;
            }
            if self.pages() > 1 {
                self.add(Item::NearbyPage(false), "")?;
                self.add(Item::NearbyPage(true), "")?;
            }
        }
        if saved < MAX_SAVED && !self.scanning() {
            self.add(Item::Add, "")?;
        }
        Ok(())
    }

    pub(super) fn wifi_tap(&self, x: u16, y: u16) -> Option<Item> {
        let saved = self.saved_count();
        self.rows
            .iter()
            .find_map(|(item, _)| Area::new(*item, saved).hit(x, y).then_some(*item))
    }

    pub(super) fn draw_wifi(&self, frame: &mut Frame, font: &Labels<'_>, title: &Labels<'_>) {
        let Page::Wifi(state) = &self.page else {
            return;
        };
        let saved = self.saved_count();
        if saved > 0 {
            font.line(frame, 22., "Saved networks", 24..456, 110, false);
        }
        let scan = Area::new(Item::Scan, saved).y;
        if !matches!(state, Discovery::Unavailable) {
            font.line(frame, 26., "Nearby", 24..230, scan, false);
        }
        for (i, (item, name)) in self.rows.iter().enumerate() {
            let area = Area::new(*item, saved);
            let y = area.y;
            match *item {
                Item::Scan => area.button(
                    frame,
                    font,
                    match state {
                        Discovery::Scanning => "Cancel",
                        Discovery::Idle => "Scan nearby",
                        _ => "Scan again",
                    },
                ),
                Item::Network(_) | Item::Nearby(_) => {
                    let found = matches!(state, Discovery::Ready{visible,..} if i<saved && visible & (1<<i) != 0);
                    let text = match (*item, state) {
                        (Item::Nearby(row), Discovery::Ready { names, page, .. }) => names
                            .names()
                            .nth(page * (ROWS - saved) + row)
                            .unwrap_or_default(),
                        _ => name.as_str(),
                    };
                    icon(frame, Item::Networks, y, title);
                    let end = if found { 340 } else { 424 };
                    if font.fit(26., text, end - 75) == text.len() {
                        font.line(frame, 26., text, 75..end, y, false);
                    } else {
                        // Validated printable ASCII, at most 32 bytes.
                        let (a, b) = text.split_at(text.len() / 2);
                        let size = if found { 19. } else { 22. };
                        font.line(frame, size, a, 75..end, y - 14, false);
                        font.line(frame, size, b, 75..end, y + 14, false);
                    }
                    if found {
                        font.line(frame, 21., "Nearby", 342..424, y, true);
                    }
                    if !self.scanning() && (i < saved || saved < MAX_SAVED) {
                        chevron(frame, 444, y, true);
                    }
                    fill(frame, 24, y + 34, 432, 1);
                }
                Item::Add => area.button(frame, font, "+  Add network"),
                Item::NearbyPage(next) => {
                    area.button(frame, font, if next { "Next" } else { "Previous" })
                }
                _ => unreachable!("Wi-Fi control"),
            }
            if self.focus == i {
                fill(frame, area.left - 11, y - 24, 5, 48);
            }
        }
        let status = match state {
            Discovery::Scanning => Some("Scanning…"),
            Discovery::Failed => Some("Wi-Fi scan failed"),
            Discovery::Ready { names, visible, .. } if names.names().len() == 0 => {
                Some(if *visible == 0 {
                    "No networks found"
                } else {
                    "Only saved networks found"
                })
            }
            _ => None,
        };
        if let Some(text) = status {
            font.line(frame, 25., text, 24..456, scan + 70, true);
        }
        if let Discovery::Ready { page, .. } = state
            && self.pages() > 1
        {
            font.line(
                frame,
                23.,
                &alloc::format!("{} / {}", page + 1, self.pages()),
                168..312,
                650,
                true,
            );
        } else if let Some(note) = self.note {
            font.line(frame, 22., note, 24..456, 650, true);
        }
        if saved >= MAX_SAVED {
            font.line(
                frame,
                23.,
                "Forget a network to add another.",
                24..456,
                736,
                true,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checksum;
    use sinopia_core::PixelFormat;

    fn menu(count: usize) -> Panel {
        let mut panel = Panel::new(Page::Wifi(Discovery::Unavailable)).unwrap();
        for i in 0..count {
            panel
                .add(Item::Network(i), &alloc::format!("Saved{i}"))
                .unwrap();
        }
        panel.wifi_controls(true).unwrap();
        panel
    }

    fn render(panel: &Panel) -> u32 {
        let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).unwrap();
        panel.draw(&mut frame).unwrap();
        checksum(&frame)
    }

    #[test]
    fn no_results_and_failed_scans_can_be_retried_or_skipped() {
        let mut panel = menu(0);
        let initial = render(&panel);
        assert!(!panel.scanning());
        panel.begin_scan().unwrap();
        let busy = render(&panel);
        assert!(panel.scanning());
        assert!(panel.cancel_scan(Event::Button(Button::Middle)));
        panel.finish_scan(None).unwrap();
        let failed = render(&panel);
        assert!(!panel.scanning());
        assert!(panel.network_tap(355, 160) == Some(Item::Scan));
        assert!(panel.network_tap(240, 736) == Some(Item::Add));
        panel.begin_scan().unwrap();
        panel.finish_scan(Some(Networks::default())).unwrap();
        let empty = render(&panel);
        assert_ne!(initial, empty);
        assert_ne!(failed, empty);
        assert_ne!(busy, failed);
        assert!(panel.network_tap(355, 160) == Some(Item::Scan));
        assert!(panel.network_tap(240, 736) == Some(Item::Add));
    }

    #[test]
    fn saved_names_are_pinned_and_deduplicated_across_pages() {
        let mut panel = menu(2);
        let mut found = Networks::default();
        for name in [
            "Saved0", "Other", "Cafe", "Cafe", "Saved1", "Office", "Hall", "Library",
        ] {
            found.add(name.as_bytes()).unwrap();
        }
        panel.begin_scan().unwrap();
        panel.finish_scan(Some(found)).unwrap();
        let first = render(&panel);
        assert_eq!(panel.pages(), 2);
        assert!(panel.network_tap(240, 160) == Some(Item::Network(0)));
        assert!(panel.network_tap(240, 370) == Some(Item::Nearby(0)));
        assert_eq!(panel.nearby_name(0), Some("Other"));
        assert_eq!(panel.nearby_name(3), Some("Hall"));
        assert!(panel.network_tap(390, 650) == Some(Item::NearbyPage(true)));
        panel.page_nearby(true).unwrap();
        assert_ne!(first, render(&panel));
        assert_eq!(panel.nearby_name(0), Some("Library"));
        assert!(panel.network_tap(240, 440).is_none());
        assert!(panel.network_tap(240, 230) == Some(Item::Network(1)));
        assert!(panel.network_tap(90, 650) == Some(Item::NearbyPage(false)));
        panel.page_nearby(false).unwrap();
        assert_eq!(first, render(&panel));
    }

    #[test]
    fn max_scan_cannot_evict_any_of_five_saved_networks() {
        let mut panel = menu(5);
        let mut names = Networks::default();
        for n in 0..24 {
            names.add(alloc::format!("Wi-Fi-{n}").as_bytes()).unwrap();
        }
        panel.begin_scan().unwrap();
        panel.finish_scan(Some(names)).unwrap();
        assert_eq!(panel.pages(), 18);
        assert!(panel.network_tap(240, 736).is_none());
        assert!(panel.nearby_name(0).is_none());
        assert!(panel.network_tap(240, 440) == Some(Item::Network(4)));
        panel.page_nearby(false).unwrap();
        render(&panel);
    }
}
