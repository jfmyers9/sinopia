//! Native contacts are meaningful only for the presented pixels and the
//! adapter input request on which they began.
use super::view::{Layout, Viewport};
use crate::Key;
use sinopia_core::{
    Frame,
    touch::{self, Gesture},
};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use winit::{
    dpi::PhysicalPosition,
    event::{ElementState, TouchPhase},
};

type Point = PhysicalPosition<f64>;
const SYNTHETIC_CLICK_WINDOW: Duration = Duration::from_millis(600);

enum Target {
    Panel { start: (u16, u16), dragged: bool },
    Button { key: Key, start: Point },
}

struct Contact {
    ticket: usize,
    since: Instant,
    target: Target,
}

#[derive(Default)]
pub(super) struct Pointer {
    presented: Option<(Layout, Viewport)>,
    cursor: Option<Point>,
    contact: Option<Contact>,
    fingers: HashSet<u64>,
    last_touch: Option<Instant>,
    last_click: Option<Instant>,
}

impl Pointer {
    // Native size queries can change before Resized is delivered.
    pub fn check_layout(&mut self, layout: Layout) {
        if self.presented.is_some_and(|(shown, _)| shown != layout) {
            self.invalidate();
            self.cursor = None;
        }
    }

    pub fn presented(&mut self, layout: Layout, frame: Option<&Frame>) {
        // Repainting the same frame on expose or hover preserves a hold.
        let next = frame.map(|frame| (layout, layout.viewport(frame)));
        if self.presented != next {
            self.contact = None;
            self.presented = next;
        }
    }

    pub fn invalidate(&mut self) {
        self.presented = None;
        self.contact = None;
    }

    pub fn focus_lost(&mut self) {
        self.contact = None;
        self.cursor = None;
        self.fingers.clear();
    }

    pub fn cursor(&mut self, position: Option<Point>) {
        self.cursor = position;
        if self.fingers.is_empty() {
            if let Some(point) = position {
                self.moved(point);
            } else {
                self.contact = None;
            }
        }
    }

    pub fn mouse(
        &mut self,
        state: ElementState,
        ticket: Option<usize>,
        now: Instant,
    ) -> Option<Key> {
        // Several backends synthesize left clicks from a touch, sometimes
        // after the resulting confirmation screen has already appeared.
        if !self.fingers.is_empty()
            || self
                .last_touch
                .is_some_and(|end| now.saturating_duration_since(end) < SYNTHETIC_CLICK_WINDOW)
        {
            return None;
        }
        let point = self.cursor?;
        match state {
            ElementState::Pressed => self.start(point, ticket, now),
            ElementState::Released => {
                let key = self.finish(point, ticket, now)?;
                self.last_click = Some(now);
                return Some(key);
            }
        }
        None
    }

    pub fn touch(
        &mut self,
        id: u64,
        phase: TouchPhase,
        point: Point,
        ticket: Option<usize>,
        now: Instant,
    ) -> Option<Key> {
        self.last_touch = Some(now);
        match phase {
            TouchPhase::Started => {
                // A touch supersedes a synthesized mouse-down. Quarantine
                // the entire multi-finger sequence until every finger lifts.
                self.contact = None;
                // Some hosts can deliver the emulated click first.
                let after_click = self
                    .last_click
                    .is_some_and(|end| now.saturating_duration_since(end) < SYNTHETIC_CLICK_WINDOW);
                if self.fingers.insert(id) && self.fingers.len() == 1 && !after_click {
                    self.start(point, ticket, now);
                }
            }
            TouchPhase::Moved if self.fingers.contains(&id) => self.moved(point),
            TouchPhase::Ended if self.fingers.remove(&id) && self.fingers.is_empty() => {
                return self.finish(point, ticket, now);
            }
            TouchPhase::Cancelled => {
                self.fingers.remove(&id);
                self.contact = None;
            }
            // An unmatched update cannot safely complete a live contact.
            _ => self.contact = None,
        }
        None
    }

    fn start(&mut self, point: Point, ticket: Option<usize>, now: Instant) {
        if self.contact.take().is_some() {
            return; // duplicate mouse-down
        }
        let (Some((layout, view)), Some(ticket)) = (self.presented, ticket) else {
            return;
        };
        let target = if let Some(key) = layout.hit(point) {
            Target::Button { key, start: point }
        } else if let Some(start) = view.pixel(point) {
            Target::Panel {
                start,
                dragged: false,
            }
        } else {
            return;
        };
        self.contact = Some(Contact {
            ticket,
            since: now,
            target,
        });
    }

    fn moved(&mut self, point: Point) {
        let (Some((layout, view)), Some(contact)) = (self.presented, &mut self.contact) else {
            return;
        };
        match &mut contact.target {
            Target::Button { key, start } if layout.within_button(*start, point, *key) => return,
            Target::Panel { start, dragged } => {
                if let Some(pixel) = view.pixel(point) {
                    let (w, h) = view.frame;
                    // A drag returning to its origin cannot become a tap.
                    *dragged |= !matches!(
                        touch::classify(w, h, *start, pixel, 0),
                        Some(Gesture::Tap(..))
                    );
                    return;
                }
            }
            _ => {}
        }
        self.contact = None;
    }

    fn finish(&mut self, point: Point, ticket: Option<usize>, now: Instant) -> Option<Key> {
        let contact = self.contact.take()?;
        if ticket != Some(contact.ticket) {
            return None;
        }
        let (layout, view) = self.presented?;
        match contact.target {
            Target::Button { key, start } => {
                if !layout.within_button(start, point, key) {
                    return None;
                }
                let elapsed = now.saturating_duration_since(contact.since);
                Some(
                    if key == Key::Home
                        && elapsed >= Duration::from_millis(sinopia_esp32::x4::input::HOME_HOLD_MS)
                    {
                        Key::HoldHome
                    } else {
                        key
                    },
                )
            }
            Target::Panel { start, dragged } => {
                let ms = now.saturating_duration_since(contact.since).as_millis() as u64;
                let (w, h) = view.frame;
                let end = view.pixel(point)?;
                // The reader knows whether this is a handle drag or a swipe.
                // Preserve short and diagonal movements until dispatch.
                if layout.daily()
                    && !matches!(
                        touch::classify(w, h, start, end, ms),
                        Some(Gesture::Tap(..) | Gesture::Hold(..))
                    )
                {
                    return Some(Key::Drag(start, end));
                }
                let gesture = if (w, h) == (480, 800) {
                    crate::sd::x4::contact(start, end, ms)?
                } else {
                    touch::classify(w, h, start, end, ms)?
                };
                if dragged && !matches!(gesture, Gesture::Swipe(_)) {
                    return None;
                }
                Some(Key::Touch(gesture))
            }
        }
    }
}
