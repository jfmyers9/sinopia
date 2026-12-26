//! Portable input in logical framebuffer pixels. A host owns contact IDs,
//! cancellation, display scaling and elapsed time. No per-frame hit map.
use crate::{Frame, Input};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Gesture {
    Tap(u16, u16),
    Hold(u16, u16),
    Swipe(Direction),
}

/// Reading edge taps only. Hosts keep physical keys and modal gestures intact.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TapZones {
    #[default]
    Normal,
    Reversed,
    BothForward,
}

impl TapZones {
    /// Mirror only taps that need the opposite action on an unobscured page.
    /// Use the standard page resolver for the exact edge and viewport bounds.
    pub fn map(self, frame: &Frame, g: Gesture) -> Gesture {
        let Gesture::Tap(x, y) = g else { return g };
        if self != Self::Normal
            && let Some(PageAction::Turn(direction)) = page(frame, g)
            && (self == Self::Reversed || direction == Input::Previous)
        {
            return Gesture::Tap((frame.width() - 1) as u16 - x, y);
        }
        g
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PageAction {
    Turn(Input),
    Typography,
    Library,
    Tools,
    Lookup(u16, u16),
}

/// Resolve one primary contact on release. Reject drags between the tap
/// and swipe thresholds, diagonal swipes and out-of-frame endpoints.
pub fn classify(
    width: usize,
    height: usize,
    start: (u16, u16),
    end: (u16, u16),
    elapsed_ms: u64,
) -> Option<Gesture> {
    let inside = |(x, y): (u16, u16)| usize::from(x) < width && usize::from(y) < height;
    if !inside(start) || !inside(end) {
        return None;
    }
    let dx = usize::from(start.0.abs_diff(end.0));
    let dy = usize::from(start.1.abs_diff(end.1));
    let side = width.min(height);
    if dx.max(dy) <= (side / 48).max(3) {
        return Some(if elapsed_ms >= 500 {
            Gesture::Hold(start.0, start.1)
        } else {
            Gesture::Tap(start.0, start.1)
        });
    }
    if dx.max(dy) < (side / 10).max(12) {
        return None;
    }
    let direction = if dx >= 2 * dy {
        if end.0 < start.0 {
            Direction::Left
        } else {
            Direction::Right
        }
    } else if dy >= 2 * dx {
        if end.1 < start.1 {
            Direction::Up
        } else {
            Direction::Down
        }
    } else {
        return None;
    };
    Some(Gesture::Swipe(direction))
}

/// Only call for an unobscured reading page. Modal surfaces consume their
/// own gestures, including misses.
pub fn page(frame: &Frame, gesture: Gesture) -> Option<PageAction> {
    use PageAction::*;
    let (w, h) = (frame.width(), frame.height());
    Some(match gesture {
        Gesture::Tap(x, y) if usize::from(x) < w && usize::from(y) < h => {
            let (x, y) = (usize::from(x), usize::from(y));
            if x < w / 3 {
                Turn(Input::Previous)
            } else if x >= w - w / 3 {
                Turn(Input::Next)
            } else if y < h / 4 {
                Tools
            } else if y >= h - h / 4 {
                Library
            } else {
                Typography
            }
        }
        Gesture::Hold(x, y) if usize::from(x) < w && usize::from(y) < h => Lookup(x, y),
        Gesture::Swipe(Direction::Left) => Turn(Input::Next),
        Gesture::Swipe(Direction::Right) => Turn(Input::Previous),
        _ => return None,
    })
}

/// Visible row in controls::draw_list. Borders and gutters have no action.
pub fn list_row(frame: &Frame, count: usize, x: u16, y: u16) -> Option<usize> {
    let (x, y) = (usize::from(x), usize::from(y));
    let unit = list_unit(frame, count);
    if unit < 6 {
        return None;
    }
    let left = (frame.width() - 16 * unit) / 2;
    let first = (frame.height() - (2 * count + 4) * unit) / 2 + 3 * unit;
    let i = y.checked_sub(first)? / (2 * unit);
    (i < count && (left + unit..left + 15 * unit).contains(&x)).then_some(i)
}
pub(crate) fn list_unit(frame: &Frame, count: usize) -> usize {
    (frame.width().min(frame.height()) / 20)
        .min(frame.height() / count.saturating_mul(2).saturating_add(5))
}

/// Visible row in controls::draw_library. Never select empty space.
pub fn library_row(frame: &Frame, count: usize, x: u16, y: u16) -> Option<usize> {
    let unit = frame.width().min(frame.height()) / 20;
    let (x, y) = (usize::from(x), usize::from(y));
    if unit < 8
        || y >= frame.height() - 2 * unit
        || !(unit / 2..frame.width() - unit / 2).contains(&x)
    {
        return None;
    }
    let i = y.checked_sub(5 * unit / 2)? / (3 * unit);
    (i < count).then_some(i)
}

/// Fixed five-slot portrait library. The host handles Home independently.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShelfTarget {
    Home,
    Row(usize),
    Page(Input),
}

pub(crate) const ROW_TOP: usize = 68;
pub(crate) const ROW_PITCH: usize = 124;
pub(crate) const PAGER_TOP: usize = 732;

/// Logical 480 × 800 coordinates. The caller filters unoccupied rows and
/// disabled directions. Header, rows and pager have disjoint hit areas.
pub fn portrait_shelf(x: u16, y: u16) -> Option<ShelfTarget> {
    let (x, y) = (usize::from(x), usize::from(y));
    if x < 112 && y < 64 {
        return Some(ShelfTarget::Home);
    }
    if (12..468).contains(&x) && (ROW_TOP..ROW_TOP + 5 * ROW_PITCH).contains(&y) {
        return Some(ShelfTarget::Row((y - ROW_TOP) / ROW_PITCH));
    }
    if (PAGER_TOP..PAGER_TOP + 64).contains(&y) {
        return match x {
            12..=147 => Some(ShelfTarget::Page(Input::Previous)),
            332..=467 => Some(ShelfTarget::Page(Input::Next)),
            _ => None,
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tap_zones_remap_only_valid_reading_edge_taps() {
        use Gesture::*;
        use Input::*;
        use TapZones::*;
        assert_eq!(TapZones::default(), Normal);
        for width in [2, 3, 479, 480, 481, 800] {
            let frame = Frame::new(width, 800, 800 * 800).unwrap();
            for (zones, left, right) in [
                (Normal, Previous, Next),
                (Reversed, Next, Previous),
                (BothForward, Next, Next),
            ] {
                for x in 0..width {
                    for y in [0, 400, 799] {
                        let tap = Tap(x, y);
                        let mapped = zones.map(&frame, tap);
                        if x < width / 3 || x >= width - width / 3 {
                            let key = if x < width / 3 { left } else { right };
                            assert_eq!(page(&frame, mapped), Some(PageAction::Turn(key)));
                        } else {
                            assert_eq!(mapped, tap);
                        }
                        if zones == Normal {
                            assert_eq!(mapped, tap);
                        }
                    }
                }
                for g in [
                    Tap(width, 0),
                    Tap(0, 800),
                    Hold(0, 1),
                    Hold(width - 1, 400),
                    Swipe(Direction::Left),
                    Swipe(Direction::Right),
                    Swipe(Direction::Up),
                    Swipe(Direction::Down),
                ] {
                    assert_eq!(zones.map(&frame, g), g);
                }
            }
        }
    }

    #[test]
    fn bounded_gestures_and_page_actions() {
        use Direction::*;
        use Gesture::*;
        let f = Frame::new(480, 800, 480 * 800).unwrap();
        let classify_to = |end, ms| classify(480, 800, (200, 300), end, ms);
        assert_eq!(classify_to((203, 300), 499), Some(Tap(200, 300)));
        assert_eq!(classify_to((204, 299), 500), Some(Hold(200, 300)));
        assert_eq!(classify_to((185, 300), 40), None);
        assert_eq!(classify_to((480, 300), 40), None);
        assert_eq!(classify_to((100, 200), 40), None);
        assert_eq!(classify_to((50, 300), 40), Some(Swipe(Left)));
        assert_eq!(page(&f, Tap(480, 300)), None);
        assert_eq!(page(&f, Swipe(Left)), page(&f, Tap(400, 400)));
        assert_eq!(page(&f, Swipe(Right)), page(&f, Tap(0, 0)));
        assert_eq!(page(&f, Tap(240, 400)), Some(PageAction::Typography));
        assert_eq!(page(&f, Tap(240, 780)), Some(PageAction::Library));
        assert_eq!(page(&f, Tap(240, 20)), Some(PageAction::Tools));
        assert_eq!(list_row(&f, 6, 240, 280), Some(0));
        assert_eq!(list_row(&f, 6, 240, 568), None);
        assert_eq!(library_row(&f, 2, 240, 140), Some(1));
        assert_eq!(library_row(&f, 2, 240, 204), None);
    }
}
