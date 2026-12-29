//! Fluid-window presentation. Reuse the service state machine's action order,
//! including its masked editor, keyboard focus and accessibility indices.
use super::*;
use crate::library::shelf::{
    Rect,
    canvas::{Canvas, Face, mix},
};

#[derive(Clone, Copy)]
enum Hit {
    Command(Command),
    Row(usize),
}

pub(super) struct Layout {
    scale: f32,
    screen: std::mem::Discriminant<Screen>,
    hits: Vec<(Rect, Hit)>,
}

impl ServicesPanel {
    pub(super) fn click(&mut self, x: u16, y: u16, config: &mut SessionConfig) -> Effect {
        let Some(layout) = self.layout.get_mut().as_mut() else {
            return Effect::None;
        };
        if layout.screen != std::mem::discriminant(&self.screen) {
            return Effect::None;
        }
        let x = (x as f32 / layout.scale) as i32;
        let y = (y as f32 / layout.scale) as i32;
        let Some(&(_, hit)) = layout.hits.iter().find(|(r, _)| r.contains(x, y)) else {
            return Effect::None;
        };
        let effect = match hit {
            Hit::Command(key) => self.command(key, config),
            Hit::Row(index) => {
                self.set_focus(index);
                self.activate(index, config)
            }
        };
        // A no-op does not schedule a repaint. Its controls remain active.
        if effect != Effect::None
            && let Some(layout) = self.layout.get_mut()
        {
            layout.hits.clear();
        }
        effect
    }

    pub(crate) fn paint(
        &self,
        config: &SessionConfig,
        pixels: &mut [u32],
        width: usize,
        scale_percent: u16,
        paper: u32,
        ink: u32,
    ) -> crate::window::InputSpace {
        use crate::window::InputSpace;
        let scale = f32::from(scale_percent.max(1)) / 100.;
        self.layout.replace(None);
        if width == 0
            || (width as f32) < 680. * scale
            || ((pixels.len() / width) as f32) < 500. * scale
        {
            return InputSpace::Page; // the compact list was already drawn into the host frame
        }
        let mut c = Canvas::new(pixels, width, scale, paper, ink);
        let (w, h) = (c.w, c.h);
        let mut view = self.build_view(config);
        let mut items = self
            .catalog
            .iter()
            .flat_map(|s| s.items())
            .skip(view.page_start);
        let mut hits = Vec::new();
        let margin = 28.max((w - 1150) / 2);
        let span = w - margin * 2;
        let top = 100;
        let height = (h - top - 78).min(610);
        let catalog = matches!(
            self.screen,
            Screen::Catalog { .. } | Screen::SyncPickBook { .. }
        );
        let confirm = matches!(self.screen, Screen::SyncConfirmPush { .. });
        // A second click on an EPUB or upload choice must miss confirmation.
        let left = catalog
            || confirm
            || matches!(
                self.screen,
                Screen::OpdsUrlConfirm { .. }
                    | Screen::SyncServerConfirm { .. }
                    | Screen::AuthConfirm { .. }
                    | Screen::BookOrbitPresetConfirm { .. }
                    | Screen::SyncEnable { .. }
            );
        let list_w = if catalog {
            span * 55 / 100
        } else {
            (span * 38 / 100).min(380)
        };
        let list_x = if left { margin } else { w - margin - list_w };
        let mut detail = Rect(
            if left { margin + list_w + 24 } else { margin },
            top,
            span - list_w - 24,
            height,
        );
        let section = match self.entry {
            ServiceEntry::Opds
                if config
                    .opds_url
                    .as_deref()
                    .is_some_and(|s| s.ends_with(config::BOOKORBIT_OPDS_PATH)) =>
            {
                "BOOKORBIT   /   CATALOG"
            }
            ServiceEntry::Sync if config.sync_service == Service::BookOrbit => {
                "BOOKORBIT   /   SYNC"
            }
            ServiceEntry::Opds => "OPDS   /   CATALOG",
            ServiceEntry::Sync => "READING PROGRESS",
        };
        c.text(
            Rect(margin, 12, span - 122, 22),
            section,
            13,
            Face::Strong,
            c.accent,
            false,
        );
        let title = match &self.screen {
            Screen::SyncReview { summary, .. } => summary.book_title.as_str(),
            Screen::Catalog { .. } => self
                .catalog
                .as_ref()
                .map_or(view.title.as_str(), |s| s.title()),
            _ => &view.title,
        };
        c.text(
            Rect(margin, 33, span - 122, 45),
            title,
            31,
            Face::Serif,
            ink,
            false,
        );
        let back = Rect(w - margin - 100, 28, 100, 36);
        c.rect(back, 8, c.fill);
        c.text(
            back,
            if matches!(self.screen, Screen::Busy { .. }) {
                "Cancel"
            } else {
                "Back"
            },
            15,
            Face::Strong,
            ink,
            true,
        );
        hits.push((back, Hit::Command(Command::Back)));
        c.rect(Rect(margin, 82, span, 1), 0, c.line);

        let step = (height / PAGE_SIZE as i32).min(if catalog { 82 } else { 60 });
        for (i, label) in view.actions.iter().enumerate() {
            let index = i + view.page_start;
            let selected = Some(index) == view.selected;
            let r = Rect(list_x, top + i as i32 * step, list_w, step - 6);
            hits.push((r, Hit::Row(index)));
            c.rect(r, 8, if selected { c.accent } else { c.fill });
            let color = if selected { paper } else { ink };
            let item = if matches!(self.screen, Screen::Catalog { .. }) {
                items.next()
            } else {
                None
            };
            if let Some(CatalogItem::Download { entry, edition, .. }) = item {
                c.text(
                    Rect(r.0 + 14, r.1 + 1, r.2 - 28, r.3 / 2),
                    &entry.title,
                    16,
                    Face::Strong,
                    color,
                    false,
                );
                let author = entry.authors.first().map_or("", String::as_str);
                let format = if entry.epubs.len() > 1 {
                    format!("EPUB {}", edition + 1)
                } else {
                    "EPUB".into()
                };
                c.label(
                    Rect(r.0 + 14, r.1 + r.3 / 2 - 1, r.2 - 28, r.3 / 2),
                    &format!("{format}   {author}"),
                    13,
                    color,
                );
            } else if let Some(CatalogItem::Subsection { label: name, .. }) = item {
                let y = r.1 + r.3 / 2;
                c.rect(Rect(r.0 + 15, y - 8, 9, 5), 1, color);
                c.rect(Rect(r.0 + 15, y - 6, 20, 13), 2, color);
                c.text(
                    Rect(r.0 + 48, r.1, r.2 - 64, r.3),
                    name,
                    16,
                    Face::Strong,
                    color,
                    false,
                );
            } else {
                c.text(
                    Rect(r.0 + 14, r.1, r.2 - 28, r.3),
                    label,
                    if list_w < 280 { 14 } else { 16 },
                    Face::Strong,
                    color,
                    false,
                );
            }
        }
        let page = ServicePage::new(
            self.paged_count().unwrap_or(view.actions.len()),
            self.current_focus(),
        );
        let bottom = top + height + 13;
        c.rect(Rect(margin, bottom - 5, span, 1), 0, c.line);
        for (start, key, label, x) in [
            (page.previous(), Command::Left, "Previous", list_x),
            (page.next(), Command::Right, "Next", list_x + list_w - 100),
        ] {
            if start.is_some() {
                let r = Rect(x, bottom + 8, 100, 35);
                c.rect(r, 7, c.fill);
                c.text(r, label, 14, Face::Strong, ink, true);
                hits.push((r, Hit::Command(key)));
            }
        }
        if page.pages > 1 {
            c.text(
                Rect(list_x + 100, bottom + 8, list_w - 200, 35),
                &format!("{} / {}", page.number, page.pages),
                14,
                Face::Body,
                c.muted,
                true,
            );
        }
        c.label(
            Rect(detail.0, bottom + 8, detail.2, 35),
            "↑ ↓  Select      Enter  Open      Esc  Back",
            14,
            c.muted,
        );
        match &self.screen {
            Screen::SyncReview { summary, .. } | Screen::SyncConfirmPush { summary, .. } => {
                comparison(&mut c, detail, summary, confirm);
            }
            _ => {
                self.info(config, &mut view);
                let book = match &self.screen {
                    Screen::DownloadPrompt { title, author, .. } => {
                        Some((title.as_str(), author.as_str()))
                    }
                    Screen::Catalog { focus } => {
                        self.catalog
                            .as_ref()
                            .and_then(|s| match s.items().nth(*focus)? {
                                CatalogItem::Download { entry, .. } => Some((
                                    entry.title.as_str(),
                                    entry.authors.first().map_or("", String::as_str),
                                )),
                                _ => None,
                            })
                    }
                    _ => None,
                };
                if let Some((title, author)) = book
                    && height >= 420
                {
                    let w = ((height - 230) * 2 / 3).min(200);
                    let rect = Rect(detail.0, top + 6, w, w * 3 / 2);
                    crate::library::shelf::printed_jacket(&mut c, rect, title, title, author);
                    detail.1 += rect.3 + 24;
                    detail.3 -= rect.3 + 24;
                }
                details(&mut c, detail, &view.info);
            }
        }
        self.layout.replace(Some(Layout {
            scale,
            hits,
            screen: std::mem::discriminant(&self.screen),
        }));
        InputSpace::window(pixels, width)
    }

    fn info(&self, config: &SessionConfig, view: &mut RenderedList) {
        // Show the validated authority, keeping private OPDS paths and queries
        // out of the preview. Only the existing editor displays draft input.
        let origin = |url: &str| config::opds_url(url).map(|u| u.origin().ascii_serialization());
        match &self.screen {
            Screen::Catalog { focus } => {
                if let Some(item) = self.catalog.as_ref().and_then(|s| s.items().nth(*focus)) {
                    view.info = match item {
                        CatalogItem::Download { entry, .. } => vec![
                            entry.title.clone(),
                            entry.authors.join(", "),
                            "EPUB  ·  Review before downloading".into(),
                        ],
                        CatalogItem::Subsection { label, .. } => {
                            vec![label.into(), "Open this section".into()]
                        }
                        _ => vec![item.label(), "Catalog navigation".into()],
                    };
                }
            }
            Screen::SyncPickBook { books, focus } => {
                if let Some(book) = books.get(*focus) {
                    view.info = vec![
                        book.title.clone(),
                        if book.has_save {
                            "Local progress saved"
                        } else {
                            "Unopened"
                        }
                        .into(),
                    ];
                }
            }
            Screen::DownloadPrompt { title, author, .. } => {
                view.info = vec![title.clone(), author.clone(), "EPUB".into()]
            }
            Screen::Note { message, .. } => view.info = vec![message.clone()],
            Screen::OpdsUrlConfirm { url, .. } => {
                view.info[0] = origin(url).unwrap_or_else(|| url.clone())
            }
            Screen::OpdsSettings { .. }
            | Screen::AuthConfirm {
                service: AuthService::Opds,
                ..
            } => {
                if let Some(host) = config.opds_url.as_deref().and_then(origin) {
                    view.info[0] = host;
                }
            }
            Screen::SyncServerConfirm { origin, .. } => view.info[0] = origin.clone(),
            Screen::SyncSettings { .. }
            | Screen::SyncServerSettings { .. }
            | Screen::AuthConfirm {
                service: AuthService::KoReader,
                ..
            } => {
                if let Some(host) = &config.sync_origin {
                    view.info[0] = host.clone();
                }
            }
            Screen::BookOrbitPresetConfirm { origin, .. } => {
                view.info = vec![
                    origin.clone(),
                    format!("Catalog   {}", config::BOOKORBIT_OPDS_PATH),
                    "KOReader sync   ·   BookOrbit".into(),
                    "Save only the addresses".into(),
                ]
            }
            _ => {}
        }
    }
}

fn paragraph(c: &mut Canvas<'_>, r: Rect, text: &str, size: i32, face: Face) -> i32 {
    let mut rest = text;
    let mut y = r.1;
    let step = size + 8;
    while !rest.is_empty() && y + step <= r.1 + r.3 {
        let n = if y + 2 * step > r.1 + r.3 {
            rest.len()
        } else {
            c.line_end(rest, r.2, size, face)
        };
        c.text(
            Rect(r.0, y, r.2, step),
            rest[..n].trim_end(),
            size,
            face,
            c.ink,
            false,
        );
        rest = rest[n..].trim_start();
        y += step;
    }
    y
}

fn details(c: &mut Canvas<'_>, r: Rect, lines: &[String]) {
    let mut y = r.1 + 8;
    for (i, line) in lines.iter().enumerate() {
        let (face, size) = if i == 0 && line.len() < 90 {
            (Face::Serif, 24)
        } else {
            (Face::Body, 16)
        };
        y = paragraph(c, Rect(r.0, y, r.2, r.1 + r.3 - y), line, size, face) + 12;
    }
}

fn comparison(c: &mut Canvas<'_>, r: Rect, s: &ReviewSummary, confirm: bool) {
    let status = if confirm {
        "Replace remote progress with local?"
    } else {
        &s.status_line
    };
    c.text(
        Rect(r.0, r.1, r.2, 32),
        status,
        if r.2 < 450 { 14 } else { 18 },
        Face::Strong,
        c.accent,
        false,
    );
    let note = if confirm {
        Some(s.book_title.as_str())
    } else {
        s.note.as_deref()
    };
    let step = (r.3 - 40 - if note.is_some() { 60 } else { 0 }) / 2;
    for (i, (label, excerpt)) in [
        (&s.local_line, &s.local_excerpt),
        (&s.remote_line, &s.remote_excerpt),
    ]
    .into_iter()
    .enumerate()
    {
        let y = r.1 + 40 + i as i32 * step;
        c.rect(
            Rect(r.0, y, r.2, step - 12),
            10,
            mix(c.paper, c.accent, 0.055),
        );
        c.rect(Rect(r.0, y + 12, 3, step - 36), 1, c.accent);
        c.text(
            Rect(r.0 + 18, y + 9, r.2 - 36, 26),
            label,
            15,
            Face::Strong,
            c.accent,
            false,
        );
        if let Some(text) = excerpt {
            paragraph(
                c,
                Rect(r.0 + 18, y + 40, r.2 - 36, step - 60),
                text,
                if step > 185 { 21 } else { 17 },
                Face::Serif,
            );
        }
    }
    if let Some(text) = note {
        paragraph(c, Rect(r.0, r.1 + r.3 - 60, r.2, 60), text, 14, Face::Body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review() -> Screen {
        Screen::SyncReview {
            summary: ReviewSummary {
                book_title: "The Tide Clock".into(),
                local_line: "Local   38.12%  ·  Ch 4".into(),
                remote_line: "Remote   46.80%  ·  Ch 5".into(),
                status_line: "The remote position is newer.".into(),
                local_excerpt: Some(
                    concat!(
                        "On the first morning of the crossing, Mara found the clock ",
                        "tucked behind the tide tables. Its single hand pointed out to sea."
                    )
                    .into(),
                ),
                remote_excerpt: Some(
                    concat!(
                        "When the water fell away, the old stone causeway appeared again. ",
                        "A lantern was moving slowly along it."
                    )
                    .into(),
                ),
                choices: vec![Choice::KeepLocal, Choice::UseRemote, Choice::SetNow],
                note: Some(
                    "Set remote to local now replaces server progress after confirmation.".into(),
                ),
            },
            focus: 0,
        }
    }

    #[test]
    fn fluid_review_keeps_clicks_and_confirmation_separate_at_both_scales() {
        let mut config = SessionConfig::default();
        config.sync_service = Service::BookOrbit;
        let mut panel = ServicesPanel::open_sync(HostContext::default(), &config);
        for scale in [1, 2] {
            let mut pixels = vec![0; 1024 * 720 * scale * scale];
            let frame = Frame::new(760 * scale as u16, 684 * scale as u16, pixels.len()).unwrap();
            panel.screen = review();
            let paint = |p: &ServicesPanel, config: &SessionConfig, pixels: &mut [u32]| {
                p.paint(
                    config,
                    pixels,
                    1024 * scale,
                    100 * scale as u16,
                    0xfaf9f7,
                    0x22242a,
                )
            };
            paint(&panel, &config, &mut pixels);
            let tap = Gesture::Tap(800 * scale as u16, 240 * scale as u16);
            assert_eq!(panel.touch(tap, &frame, &mut config), Effect::Redraw);
            assert!(matches!(
                panel.screen,
                Screen::SyncConfirmPush { focus: 0, .. }
            ));
            assert_eq!(panel.touch(tap, &frame, &mut config), Effect::None);
            paint(&panel, &config, &mut pixels);
            assert_eq!(panel.touch(tap, &frame, &mut config), Effect::None);
            assert!(matches!(
                panel.screen,
                Screen::SyncConfirmPush { focus: 0, .. }
            ));
        }
        let mut pixels = vec![123; 480 * 800];
        panel.paint(&config, &mut pixels, 480, 100, 0, 1);
        assert!(panel.layout.borrow().is_none() && pixels.iter().all(|&p| p == 123));
    }
}
