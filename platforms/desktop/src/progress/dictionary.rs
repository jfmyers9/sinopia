//! Desktop dictionary controls reuse the reader's modal, worker and selection.
//! Only the last painted targets and definition page are retained.
use super::*;
use crate::library::shelf::{
    Rect,
    canvas::{Canvas, Face},
};
use sinopia_core::dictionary::DefinitionPage;

#[derive(Clone, Copy)]
pub(super) enum Hit {
    Key(Command),
    Source(Option<usize>),
    Cycle,
    Ignore,
}

pub(super) struct Layout {
    scale: f32,
    pub viewport: crate::window::Viewport,
    bounds: Rect,
    hits: Vec<(Rect, Hit)>,
    pager: Option<Pager>,
}

// Keep the last painted measurements. A second key can arrive before
// repaint, so resolve its page against the live overlay every time.
struct Pager {
    rows: usize,
    width: usize,
    fit: Box<dyn Fn(&str) -> usize>,
}

impl Layout {
    pub fn current(&self, overlay: &DictionaryOverlay) -> Option<DefinitionPage> {
        let p = self.pager.as_ref()?;
        overlay.definition_page(p.rows, p.width, &p.fit, |_, _| {})
    }

    pub fn hit(&self, x: u16, y: u16) -> Option<Hit> {
        let x = (x as f32 / self.scale) as i32;
        let y = (y as f32 / self.scale) as i32;
        if !self.bounds.contains(x, y) {
            return None;
        }
        Some(
            self.hits
                .iter()
                .find(|(r, _)| r.contains(x, y))
                .map_or(Hit::Ignore, |(_, hit)| *hit),
        )
    }
    fn button(&mut self, c: &mut Canvas<'_>, rect: Rect, label: &str, active: bool, hit: Hit) {
        self.hits.push((rect, hit));
        c.rect(rect, 7, if active { c.accent } else { c.fill });
        c.text(
            rect,
            label,
            14,
            Face::Strong,
            if active { c.paper } else { c.ink },
            true,
        );
    }
}

impl<S: DesktopStore<Error: Display>, F: EventSink> ReadingView<'_, S, F> {
    pub(super) fn dictionary_hit(&mut self, hit: Hit, frame: &Frame) -> Change {
        match hit {
            Hit::Ignore => Change::None,
            Hit::Key(key) => self.command(key, frame),
            Hit::Cycle => self.shortcut(Shortcut::Dictionary, frame),
            Hit::Source(choice) => {
                let Some(chain) = &mut self.dictionary else {
                    return Change::None;
                };
                if choice == chain.choice
                    || choice.is_some_and(|i| i >= chain.paths.len())
                    || !self.overlay.reselect()
                {
                    return Change::None;
                }
                self.lookup.cancel();
                chain.choice = choice;
                self.command(Command::Select, frame)
            }
        }
    }

    pub(super) fn paint_dictionary(
        &self,
        pixels: &mut [u32],
        width: usize,
        paper: u32,
        ink: u32,
        viewport: crate::window::Viewport,
    ) -> crate::window::InputSpace {
        use crate::window::InputSpace;
        let scale = f32::from(self.screen.scale_percent()) / 100.;
        self.lookup.layout.replace(None);
        if width == 0
            || (width as f32) < 660. * scale
            || ((pixels.len() / width) as f32) < 460. * scale
        {
            return InputSpace::Page;
        }
        let mut c = Canvas::overlay(pixels, width, scale, paper, ink);
        let (w, h) = (c.w, c.h);
        let mut layout = Layout {
            scale,
            viewport,
            bounds: Rect(0, 0, w, h),
            hits: Vec::new(),
            pager: None,
        };
        let word = self.overlay.selected(self.screen.reader());
        let chain = self.dictionary.as_ref().filter(|_| word.is_some());
        let close = Hit::Key(Command::Back);
        if self.overlay.definition().is_none() {
            let Some(word) = word else {
                return InputSpace::Page;
            };
            // Leave the passage clickable and keep the controls off the query.
            let width = (w - 40).min(760);
            let x = (w - width) / 2;
            let y = if (viewport.window_y(word.bottom) as f32 / scale) as i32 > h - 162 {
                20
            } else {
                h - 154
            };
            layout.bounds = Rect(x, y, width, 134);
            c.rect(layout.bounds, 12, c.ink);
            c.rect(Rect(x + 2, y + 2, width - 4, 130), 11, c.paper);
            c.text(
                Rect(x + 20, y + 10, width - 170, 46),
                word.text,
                30,
                Face::Serif,
                ink,
                false,
            );
            layout.button(
                &mut c,
                Rect(x + width - 112, y + 16, 92, 34),
                "Close",
                false,
                close,
            );
            if self.lookup.pending() {
                c.label(
                    Rect(x + 20, y + 66, width - 40, 42),
                    "Looking up…",
                    17,
                    c.muted,
                );
            } else {
                let row = y + 70;
                if word.previous {
                    layout.button(
                        &mut c,
                        Rect(x + 20, row, 88, 42),
                        "Previous",
                        false,
                        Hit::Key(Command::Left),
                    );
                }
                if word.next {
                    layout.button(
                        &mut c,
                        Rect(x + 116, row, 72, 42),
                        "Next",
                        false,
                        Hit::Key(Command::Right),
                    );
                }
                if let Some(chain) = chain {
                    let name = chain
                        .choice
                        .map_or_else(|| "Automatic".into(), |i| chain.label(i));
                    layout.button(
                        &mut c,
                        Rect(x + 200, row, width - 360, 42),
                        &format!("D  ·  {name}"),
                        false,
                        Hit::Cycle,
                    );
                }
                layout.button(
                    &mut c,
                    Rect(x + width - 148, row, 128, 42),
                    "Look up",
                    true,
                    Hit::Key(Command::Select),
                );
            }
        } else {
            c.rect(layout.bounds, 0, paper);
            let x = 28.max((w - 1050) / 2);
            let right = w - x;
            let rail = ((right - x) / 3).min(270);
            let start = if chain.is_some() { x + rail + 38 } else { x };
            let body_width = right - start;
            c.text(
                Rect(x, 18, right - x - 142, 50),
                "Dictionary",
                32,
                Face::Serif,
                ink,
                false,
            );
            layout.button(
                &mut c,
                Rect(right - 132, 25, 132, 36),
                "Back to book",
                false,
                close,
            );
            c.rect(Rect(x, 79, right - x, 1), 0, c.line);
            if let Some(chain) = chain {
                c.text(
                    Rect(x, 95, rail, 30),
                    "SOURCES",
                    13,
                    Face::Strong,
                    c.muted,
                    false,
                );
                let step = ((h - 145) / (chain.paths.len() as i32 + 1)).min(51);
                for n in 0..=chain.paths.len() {
                    let index = n.checked_sub(1);
                    let selected = index == chain.choice;
                    let rect = Rect(x, 133 + n as i32 * step, rail, step - 5);
                    let label = index.map_or_else(|| "Automatic".into(), |i| chain.label(i));
                    layout.hits.push((rect, Hit::Source(index)));
                    c.rect(rect, 7, if selected { c.accent } else { c.fill });
                    c.text(
                        Rect(x + 13, rect.1, rail - 26, rect.3),
                        &label,
                        14,
                        Face::Strong,
                        if selected { paper } else { ink },
                        false,
                    );
                }
            }
            let source = match chain {
                Some(chain) => match chain.status {
                    LookupStatus::Definition(Some(i)) => chain.label(i),
                    _ => chain
                        .choice
                        .map_or_else(|| "All dictionaries".into(), |i| chain.label(i)),
                },
                None => "Offline lookup".into(),
            };
            c.text(
                Rect(start, 95, body_width, 30),
                &source,
                14,
                Face::Strong,
                c.accent,
                false,
            );
            c.text(
                Rect(start, 130, body_width, 57),
                word.as_ref().map_or("Word lookup", |w| w.text),
                42,
                Face::Serif,
                ink,
                false,
            );
            let mut top = 201;
            if let Some(word) = word
                && word.context != word.text
            {
                c.rect(Rect(start, 201, 3, 28), 1, c.accent);
                c.label(
                    Rect(start + 15, 201, body_width - 15, 28),
                    word.context,
                    16,
                    c.muted,
                );
                top += 46;
            }
            let size = if body_width > 530 { 22 } else { 19 };
            let step = size + 9;
            let rows = ((h - 96 - top) / step).max(1) as usize;
            let fit = c.line_fitter(body_width, size, Face::Serif);
            let page = self
                .overlay
                .definition_page(rows, body_width as usize, &fit, |n, text| {
                    c.text(
                        Rect(start, top + n as i32 * step, body_width, step),
                        text,
                        size,
                        Face::Serif,
                        ink,
                        false,
                    );
                });
            c.rect(Rect(start, h - 81, body_width, 1), 0, c.line);
            if self.overlay.can_change_word() {
                layout.button(
                    &mut c,
                    Rect(start, h - 60, 128, 38),
                    "Change word",
                    false,
                    Hit::Key(Command::Select),
                );
            }
            layout.pager = Some(Pager {
                rows,
                width: body_width as usize,
                fit: Box::new(fit),
            });
            if let Some(page) = page
                && (page.more || page.number() > 1)
            {
                if page.number() > 1 {
                    layout.button(
                        &mut c,
                        Rect(right - 232, h - 60, 88, 38),
                        "Previous",
                        false,
                        Hit::Key(Command::Up),
                    );
                }
                c.text(
                    Rect(right - 143, h - 60, 72, 38),
                    &format!("Page {}", page.number()),
                    14,
                    Face::Body,
                    c.muted,
                    true,
                );
                if page.more {
                    layout.button(
                        &mut c,
                        Rect(right - 70, h - 60, 70, 38),
                        "Next",
                        true,
                        Hit::Key(Command::Down),
                    );
                }
            }
        }
        self.lookup.layout.replace(Some(layout));
        InputSpace::window(pixels, width)
    }
}
