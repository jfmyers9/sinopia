//! The Paperwhite shelf. The host owns routing and cache lifetime. Book
//! discovery, actions, covers, annotations and activity use filesystem services.
mod calendar;
pub(crate) mod canvas;
mod views;
use super::*;
use alloc::string::String;
use calendar::Calendar;
use canvas::{Canvas, Rect};
use sinopia_core::{
    Publication,
    controls::{ReaderScreen, book_percent},
    touch::TapZones,
};
use sinopia_device::{activity, artwork::Raster, overview::OverviewScan};
use sinopia_storage::{FileReader, library::Book};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Home,
    Library,
    Activity,
    Settings,
}
const TABS: [(Tab, &str); 4] = [
    (Tab::Home, "Home"),
    (Tab::Library, "Library"),
    (Tab::Activity, "Activity"),
    (Tab::Settings, "Settings"),
];
const EXIT: Rect = Rect(966, 34, 174, 88);
const HERO: Rect = Rect(56, 185, 1088, 524);
const MORE: Rect = Rect(962, 562, 144, 106);
const GRID: Rect = Rect(745, 192, 192, 88);
const LIST: Rect = Rect(940, 192, 196, 88);
const NEXT: Rect = Rect(858, 1308, 278, 96);
const PREV: Rect = Rect(64, 1308, 278, 96);
const CONTINUE: Rect = Rect(64, 1150, 1072, 108);
pub(crate) const INSET: u16 = 120;
const THUMB_BYTES: usize = 336 * 480;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Preferences {
    pub zones: TapZones,
    pub justified: bool,
    grid: bool,
    hide_footer: bool,
}
impl Preferences {
    fn decode(s: &str) -> Option<Self> {
        let [
            b'1',
            zone @ b'0'..=b'2',
            j @ b'0'..=b'1',
            g @ b'0'..=b'1',
            h @ b'0'..=b'1',
        ] = *s.as_bytes()
        else {
            return None;
        };
        Some(Self {
            zones: [TapZones::Normal, TapZones::Reversed, TapZones::BothForward]
                [usize::from(zone - b'0')],
            justified: j == b'1',
            grid: g == b'1',
            hide_footer: h == b'1',
        })
    }
    fn encode(self) -> String {
        format!(
            "1{}{}{}{}",
            self.zones as u8, self.justified as u8, self.grid as u8, self.hide_footer as u8
        )
    }
    pub fn inset(self) -> u16 {
        if self.hide_footer { 0 } else { INSET }
    }
}

fn snapshot(text: &str) -> Option<(BookId, ReadingPosition, u16)> {
    let mut parts = text.split(' ');
    let id = BookId::from_key(parts.next()?)?;
    let chapter = Some(parts.next()?.parse().ok()?);
    let byte_offset = parts.next()?.parse().ok()?;
    let p = parts.next()?.parse().ok()?;
    (parts.next().is_none() && p <= 1000).then_some((
        id,
        ReadingPosition {
            chapter,
            byte_offset,
        },
        p,
    ))
}

pub(super) struct Ui {
    pub(super) connected: bool,
    tab: Tab,
    pub prefs: Preferences,
    dirty: bool,
    pub(super) cache: [Option<alloc::rc::Rc<Frame>>; 5],
    positions: [Option<ReadingPosition>; 5],
    overview: Option<OverviewScan>,
    complete: bool,
    calendar: Option<Calendar>,
    pub status: Option<fn() -> String>,
    last: Option<(BookId, ReadingPosition, u16)>,
    featured: (usize, usize),
    featured_path: Option<PathBuf>,
    pub(super) views: views::Views,
}
impl Ui {
    pub fn new(root: &Path, shelf: &EpubShelf<5>) -> Self {
        Self {
            connected: false,
            tab: Tab::Home,
            prefs: fat::load(&root.join("touch.txt"), Preferences::decode)
                .ok()
                .flatten()
                .unwrap_or_default(),
            dirty: false,
            cache: Default::default(),
            positions: [None; 5],
            overview: None,
            complete: false,
            calendar: None,
            status: None,
            last: fat::load(&root.join("home.txt"), snapshot).ok().flatten(),
            featured: (shelf.page_number(), shelf.focus()),
            featured_path: shelf.selected().and_then(|b| b.locations.first()).cloned(),
            views: views::Views::new(shelf),
        }
    }
    pub fn acknowledge(&mut self, root: &Path) -> io::Result<()> {
        if self.dirty {
            fs::create_dir_all(root)?;
            fat::save(
                &root.join("touch.txt"),
                &self.prefs.encode(),
                Preferences::decode,
            )?;
            self.dirty = false;
        }
        Ok(())
    }
    #[cfg(feature = "bookorbit")]
    pub(super) fn downloaded(&mut self, shelf: &EpubShelf<5>) {
        self.views = views::Views::new(shelf);
        self.featured = (shelf.page_number(), shelf.focus());
        self.featured_path = shelf.selected().and_then(|b| b.locations.first()).cloned();
        self.tab = Tab::Library;
        self.calendar = None;
        self.overview = None;
    }

    pub fn refresh(&mut self, shelf: &EpubShelf<5>, host: &FileHost, limits: &Limits) {
        self.cache = Default::default();
        for (i, book) in shelf.books().iter().enumerate() {
            self.cache[i] = thumbnail(book, limits, THUMB_BYTES).map(alloc::rc::Rc::new);
            self.positions[i] = book.id.and_then(|id| host.load(id).ok().flatten());
        }
    }
    pub fn returned(
        &mut self,
        shelf: &EpubShelf<5>,
        host: &FileHost,
        root: &Path,
        last: Option<(BookId, ReadingPosition, u16)>,
    ) {
        self.featured = (shelf.page_number(), shelf.focus());
        self.featured_path = shelf.selected().and_then(|b| b.locations.first()).cloned();
        if let Some(id) = shelf.selected().and_then(|b| b.id) {
            let saved = host.load(id).ok().flatten();
            for (i, book) in shelf.books().iter().enumerate() {
                if book.id == Some(id) {
                    self.positions[i] = saved;
                }
            }
        }
        if self.last != last
            && let Some((id, anchor, percent)) = last
            && let Some(ch) = anchor.chapter
            && self.positions[shelf.focus()] == Some(anchor)
        {
            // Optional one-book display cache. Never use it to open or restore.
            let data = format!("{id} {ch} {} {percent}", anchor.byte_offset);
            let _ = fat::save(&root.join("home.txt"), &data, snapshot);
        }
        self.last = last;
    }
    fn statistics(&mut self, root: &Path, restart: bool) {
        if restart {
            self.overview = OverviewScan::open(root).ok();
        }
        if let Some(scan) = &mut self.overview {
            match scan.advance(32) {
                Ok(done) => self.complete = done,
                Err(_) => self.overview = None,
            }
        }
    }
    fn switch(&mut self, tab: Tab, shelf: &mut EpubShelf<5>, root: &Path) -> io::Result<()> {
        self.calendar = None;
        if tab == Tab::Activity {
            self.statistics(root, true);
        } else {
            self.overview = None;
        }
        if tab == Tab::Home {
            if self.views.restore_home {
                self.views.home(shelf, self.featured_path.as_deref())?;
                self.featured = (shelf.page_number(), shelf.focus());
            } else {
                let (page, row) = self.featured;
                shelf.revisit(page, row)?;
            }
        }
        self.tab = tab;
        Ok(())
    }
    fn setting(&mut self, i: usize) {
        use TapZones::*;
        let p = &mut self.prefs;
        match i {
            0 => {
                p.zones = match p.zones {
                    Normal => Reversed,
                    Reversed => BothForward,
                    BothForward => Normal,
                }
            }
            1 => p.justified = !p.justified,
            2 => p.hide_footer = !p.hide_footer,
            _ => p.grid = !p.grid,
        }
        self.dirty = true;
    }
    pub fn input(
        &mut self,
        event: Event,
        frame: &Frame,
        shelf: &mut EpubShelf<5>,
        root: &Path,
        host: &FileHost,
        current: Option<BookId>,
    ) -> io::Result<Press> {
        use Press::*;
        if self.views.modal() {
            return Ok(self.views.input(event, frame, shelf, host, root, current));
        }
        let g = match event {
            Event::Command(Command::Back) if self.calendar.take().is_some() => return Ok(Paint),
            Event::Command(Command::Back) if self.tab != Tab::Home => {
                self.switch(Tab::Home, shelf, root)?;
                return Ok(Paint);
            }
            Event::Command(k) => return Ok(Key(k)),
            Event::Touch(g) => g,
            _ => return Ok(Miss),
        };
        if let Gesture::Swipe(dir) = g {
            return Ok(
                if self.tab == Tab::Library
                    && turn(shelf, matches!(dir, Direction::Left | Direction::Up))?
                {
                    Paint
                } else {
                    Miss
                },
            );
        }
        let (Gesture::Tap(x, y) | Gesture::Hold(x, y)) = g else {
            return Ok(Miss);
        };
        let (x, y) = (
            usize::from(x) * 1200 / frame.width(),
            usize::from(y) * 1600 / frame.height(),
        );
        if x >= 1200 || y >= 1600 {
            return Ok(Miss);
        }
        let tap = matches!(g, Gesture::Tap(..));
        let hit = |r: Rect| tap && r.contains(x, y);
        if hit(EXIT) {
            return Ok(Key(Command::Back));
        }
        if y >= 1450 && tap {
            self.switch(TABS[x / 300].0, shelf, root)?;
            return Ok(Paint);
        }
        let book = |more| {
            Key(if more || !tap {
                Command::Menu
            } else {
                Command::Select
            })
        };
        match self.tab {
            Tab::Home if !shelf.books().is_empty() && HERO.contains(x, y) => {
                return Ok(book(hit(MORE)));
            }
            Tab::Home if !shelf.books().is_empty() && (775..1400).contains(&y) => {
                let len = shelf.books().len();
                if len > 1 && y >= 900 {
                    if let Some(i) = (0..len)
                        .filter(|&i| i != shelf.focus())
                        .take(3)
                        .nth(x / 400)
                    {
                        shelf.focus_row(i);
                        return Ok(book(false));
                    }
                    return Ok(Miss);
                }
                if !tap {
                    return Ok(Miss);
                }
                self.switch(
                    if y < 900 {
                        Tab::Library
                    } else if y < 1148 {
                        Tab::Activity
                    } else {
                        Tab::Settings
                    },
                    shelf,
                    root,
                )?;
            }
            Tab::Library => {
                if shelf.books().is_empty() && !self.views.custom() {
                    return Ok(Miss);
                }
                if tap && self.views.toolbar(x, y, shelf.books().is_empty()) {
                    return Ok(Paint);
                }
                if hit(GRID) || hit(LIST) {
                    if self.prefs.grid == hit(GRID) {
                        return Ok(Miss);
                    }
                    self.setting(3);
                } else if hit(PREV) || hit(NEXT) {
                    if !turn(shelf, hit(NEXT))? {
                        return Ok(Miss);
                    }
                } else {
                    for i in 0..shelf.books().len() {
                        let r = slot(i, self.prefs.grid);
                        if r.contains(x, y) {
                            shelf.focus_row(i);
                            if (!tap
                                || (x >= r.0 + r.2 - 112 && (!self.prefs.grid || y < r.1 + 106)))
                                && shelf.selected().is_some_and(|b| b.id.is_some())
                            {
                                self.views.open_book();
                                return Ok(Paint);
                            }
                            return Ok(book(false));
                        }
                    }
                    return Ok(Miss);
                }
            }
            Tab::Settings if tap && (320..1000).contains(&y) => self.setting((y - 320) / 170),
            Tab::Activity if hit(GRID) => self.calendar = None,
            Tab::Activity if hit(LIST) => self.calendar = Some(Calendar::new(root, 0)),
            Tab::Activity if self.calendar.is_some() => {
                let cal = self.calendar.as_mut().unwrap();
                if !tap || !cal.tap(root, x, y) {
                    return Ok(Miss);
                }
            }
            Tab::Activity if hit(CONTINUE) && !self.complete && self.overview.is_some() => {
                self.statistics(root, false)
            }
            _ => return Ok(Miss),
        }
        Ok(Paint)
    }
}
pub(super) enum Press {
    Toggle(sinopia_device::shelf::Flag),
    Key(Command),
    Paint,
    Miss,
}
fn turn(shelf: &mut EpubShelf<5>, forward: bool) -> io::Result<bool> {
    shelf.turn_page(if forward {
        Input::Next
    } else {
        Input::Previous
    })
}
fn slot(i: usize, grid: bool) -> Rect {
    if grid {
        Rect(48 + (i % 3) * 370, 311 + i / 3 * 489, 364, 485)
    } else {
        Rect(54, 310 + i * 192, 1092, 192)
    }
}
fn thumbnail(book: &Book<PathBuf>, limits: &Limits, budget: usize) -> Option<Frame> {
    let path = book.locations.first()?;
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let publication =
        Publication::with_limits(FileReader::from(fs::File::open(path).ok()?), limits.epub).ok()?;
    if publication.book_id() != book.id? {
        return None;
    }
    let data = publication.cover_image(2 << 20).ok()?;
    drop(publication);
    let image = Raster::decode_when(&data, |w, h| w * h <= 3 << 20)?;
    drop(data);
    let (w, h) = image.fitted_size(336, 480);
    let mut frame = Frame::new(w as u16, h as u16, budget.min(THUMB_BYTES)).ok()?;
    for (y, row) in frame.rows_mut().enumerate() {
        for (x, p) in row.iter_mut().enumerate() {
            *p = image.gray(x, y, w, h);
        }
    }
    Some(frame)
}

impl Ui {
    pub fn draw(
        &self,
        frame: &mut Frame,
        serif: &[u8],
        shelf: &EpubShelf<5>,
        actions: &Actions,
        statuses: &[&'static str; 5],
        message: Option<&str>,
    ) -> Result<(), TextError> {
        frame.clear();
        let mut c = Canvas::new(frame, serif)?;
        if self.views.modal() {
            let i = shelf.focus();
            self.views.draw(
                &mut c,
                shelf,
                actions,
                self.cache[i].as_deref(),
                &self.progress_label(shelf, i),
                self.positions[i].is_some(),
            );
            return Ok(());
        }
        sinopia_core::controls::bookshelf::book_icon(c.frame, 64, 48, 2);
        c.title(
            79,
            if self.tab == Tab::Library {
                "Library"
            } else {
                "Sinopia"
            },
            183..500,
            75,
            false,
        );
        if let Some(status) = self.status {
            if self.connected {
                c.label(
                    28,
                    &status().replace("Battery ", "").replace("    ·    ", "  "),
                    745..955,
                    78,
                    true,
                );
            } else {
                c.label(34, &status(), 535..941, 78, true);
            }
        }
        #[cfg(feature = "bookorbit")]
        if self.connected {
            c.button(crate::bookorbit::BUTTON, "BookOrbit", false);
        }
        c.button(EXIT, "Exit", false);
        c.fill(Rect(60, 149, 1080, 4), 0);
        if shelf.books().is_empty()
            && !self.views.custom()
            && matches!(self.tab, Tab::Home | Tab::Library)
        {
            c.tab_icon(1, 600, 545);
            c.title(74, "Your library is empty", 50..1150, 674, true);
            c.label(
                38,
                "Copy DRM-free EPUBs to the books folder.",
                50..1150,
                796,
                true,
            );
            c.label(38, "Reopen Sinopia to see them here.", 50..1150, 852, true);
        } else {
            match self.tab {
                Tab::Home => self.home(&mut c, shelf, actions, statuses),
                Tab::Library => self.library(&mut c, shelf, actions, statuses),
                Tab::Activity => self.activity(&mut c),
                Tab::Settings => self.settings(&mut c),
            }
        }
        if let Some(msg) = message {
            c.fill(Rect(0, 1300, 1200, 146), 255);
            c.label(38, msg, 60..1140, 1370, true);
        }
        c.fill(Rect(0, 1450, 1200, 3), 0);
        for (i, (tab, label)) in TABS.into_iter().enumerate() {
            let x = i * 300;
            c.tab_icon(i, x + 150, 1511);
            c.label(34, label, x..x + 300, 1570, true);
            if self.tab == tab {
                c.fill(Rect(x + 46, 1450, 208, 11), 0);
            }
        }
        if actions.active() {
            actions.draw(c.frame, typography::SANS)?;
        }
        Ok(())
    }
    fn home(
        &self,
        c: &mut Canvas,
        shelf: &EpubShelf<5>,
        actions: &Actions,
        statuses: &[&'static str; 5],
    ) {
        let i = shelf.focus();
        let book = &shelf.books()[i];
        let pos = self.positions[i];
        let last = self
            .last
            .filter(|(id, anchor, _)| Some(*id) == book.id && Some(*anchor) == pos);
        let started = last.is_some() || pos.is_some();
        c.cover(
            self.cache[i].as_deref(),
            Rect(64, 216, 325, 469),
            &book.title,
        );
        c.label(
            30,
            if started {
                "NOW READING"
            } else {
                "FROM YOUR LIBRARY"
            },
            450..932,
            238,
            false,
        );
        let status = actions.status(i, "");
        c.label(28, status, 935..1140, 238, true);
        c.lines(65, &book.title, 450..1140, 348);
        c.label(41, &book.author, 450..1140, 462, false);
        if let Some((_, anchor, p)) = last {
            c.label(
                30,
                &format!(
                    "Chapter {}    ·    {}%",
                    anchor.chapter.unwrap_or(0).saturating_add(1),
                    book_percent(p)
                ),
                450..840,
                523,
                false,
            );
            c.fill(Rect(841, 521, 261, 5), 193);
            c.fill(Rect(841, 519, 261 * usize::from(p) / 1000, 9), 0);
        } else if let Some(anchor) = pos {
            c.label(
                32,
                &format!("Chapter {}", anchor.chapter.unwrap_or(0).saturating_add(1)),
                450..1140,
                523,
                false,
            );
        }
        c.button(
            Rect(450, 562, 486, 106),
            if started {
                "Continue reading"
            } else {
                "Open book"
            },
            true,
        );
        c.button(MORE, "", false);
        c.dots(1034, 615);
        c.fill(Rect(60, 754, 1080, 3), 0);
        c.title(
            58,
            if shelf.books().len() > 1 {
                "On your shelf"
            } else {
                "Your library"
            },
            60..737,
            839,
            false,
        );
        c.label(34, "Browse all   →", 836..1140, 839, true);
        if shelf.books().len() > 1 {
            for (k, (j, b)) in shelf
                .books()
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .take(3)
                .enumerate()
            {
                let x = 400 * k;
                c.cover(
                    self.cache[j].as_deref(),
                    Rect(x + 82, 933, 236, 337),
                    &b.title,
                );
                c.title(39, &b.title, x + 30..x + 370, 1334, true);
                let status = actions.status(j, statuses[j]);
                c.label(
                    29,
                    if status.is_empty() { &b.author } else { status },
                    x + 30..x + 370,
                    1386,
                    true,
                );
            }
        } else {
            for (j, (title, detail)) in [
                ("Reading activity", "Time, sessions and page turns"),
                ("Reading preferences", "Tap zones, alignment and progress"),
            ]
            .iter()
            .enumerate()
            {
                let y = 1020 + j * 246;
                c.fill(Rect(60, y - 121, 1080, 2), 167);
                c.tab_icon(j + 2, 122, y);
                c.title(51, title, 214..1030, y - 38, false);
                c.label(35, detail, 214..1060, y + 33, false);
                c.label(50, "→", 1030..1140, y, true);
            }
        }
    }
    fn progress_label(&self, shelf: &EpubShelf<5>, i: usize) -> String {
        let Some(id) = shelf.books().get(i).and_then(|b| b.id) else {
            return "Unavailable".into();
        };
        let pos = self.positions[i];
        if let Some((_, _, p)) = self
            .last
            .filter(|(book, anchor, _)| *book == id && Some(*anchor) == pos)
        {
            return format!("{}% read", book_percent(p));
        }
        pos.and_then(|p| p.chapter).map_or_else(
            || "Not started".into(),
            |n| format!("Chapter {}", n.saturating_add(1)),
        )
    }

    fn library(
        &self,
        c: &mut Canvas,
        shelf: &EpubShelf<5>,
        actions: &Actions,
        statuses: &[&'static str; 5],
    ) {
        let grid = self.prefs.grid;
        self.views.header(c, shelf.books().is_empty());
        c.button(GRID, "Covers", grid);
        c.button(LIST, "List", !grid);
        for (i, b) in shelf.books().iter().enumerate() {
            let Rect(x, y, w, h) = slot(i, grid);
            let status = actions.status(i, "");
            let detail = shelf.copy_label(i).unwrap_or(&b.author);
            let reading = self.progress_label(shelf, i);
            if i == shelf.focus() {
                if grid {
                    c.fill(Rect(x + 52, y + 2, 224, 7), 0);
                } else {
                    c.fill(Rect(x, y + 17, 7, 155), 0);
                }
            }
            if grid {
                c.cover(
                    self.cache[i].as_deref(),
                    Rect(x + 52, y + 18, 224, 325),
                    &b.title,
                );
                c.title(39, &b.title, x + 12..x + w - 12, y + 391, true);
                c.label(
                    30,
                    if status.is_empty() {
                        if statuses[i] == "Saved" || detail.is_empty() {
                            &reading
                        } else {
                            detail
                        }
                    } else {
                        status
                    },
                    x + 12..x + w - 12,
                    y + 444,
                    true,
                );
                c.dots(x + w - 44, y + 51);
            } else {
                c.fill(Rect(x, y, w, 2), 164);
                c.cover(
                    self.cache[i].as_deref(),
                    Rect(x + 22, y + 18, 104, 150),
                    &b.title,
                );
                c.title(44, &b.title, x + 160..x + w - 113, y + 45, false);
                c.label(34, detail, x + 160..x + w - 115, y + 95, false);
                c.label(30, &reading, x + 160..x + 521, y + 146, false);
                c.label(30, status, x + 525..x + w - 120, y + 146, false);
                c.dots(x + w - 58, y + h / 2);
            }
        }
        if shelf.books().is_empty() {
            return;
        }
        if shelf.page_number() > 1 {
            c.button(PREV, "←  Previous", false);
        }
        if shelf.has_next_page() {
            c.button(NEXT, "Next  →", false);
        }
        let page = shelf.page_number();
        let page_label = match shelf.page_count() {
            Some(n) => format!("Page {page} of {n}"),
            None => format!("Page {page}"),
        };
        c.label(34, &page_label, 355..845, 1356, true);
    }
    fn settings(&self, c: &mut Canvas) {
        c.title(64, "Settings", 60..1140, 236, false);
        let p = self.prefs;
        let zones = match p.zones {
            TapZones::Normal => "Left back, right forward",
            TapZones::Reversed => "Left forward, right back",
            TapZones::BothForward => "Both edges forward",
        };
        for (i, (name, value)) in [
            ("Edge taps", zones),
            (
                "Default alignment",
                if p.justified {
                    "Justified"
                } else {
                    "Left aligned"
                },
            ),
            (
                "Reading toolbar",
                if p.hide_footer { "Hidden" } else { "Visible" },
            ),
            ("Library view", if p.grid { "Covers" } else { "List" }),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 320 + i * 170;
            c.fill(Rect(60, y, 1080, 2), 158);
            c.title(46, name, 60..520, y + 85, false);
            c.label(36, value, 536..1055, y + 85, true);
            c.label(50, "›", 1060..1140, y + 85, true);
        }
        c.fill(Rect(60, 1000, 1080, 3), 0);
        c.title(49, "While reading", 60..1140, 1080, false);
        for (i, s) in [
            "Tap the center for type, top center for tools.",
            "Hold a word to look it up. Swipe up for saved passages.",
            "Tap bottom center for the shelf. Swipe from the top to go back.",
        ]
        .iter()
        .enumerate()
        {
            c.label(35, s, 60..1140, 1170 + i * 77, false);
        }
    }
    fn activity(&self, c: &mut Canvas) {
        c.title(64, "Reading activity", 60..711, 236, false);
        c.button(GRID, "Totals", self.calendar.is_none());
        c.button(LIST, "Month", self.calendar.is_some());
        if let Some(cal) = &self.calendar {
            return cal.draw(c);
        }
        let Some(scan) = &self.overview else {
            c.label(40, "Cannot read saved activity.", 60..1140, 510, false);
            return;
        };
        let o = scan.overview();
        let t = &o.totals;
        c.label(
            32,
            if self.complete {
                "SAVED ON THIS DEVICE"
            } else {
                "PARTIAL TOTALS"
            },
            60..1140,
            363,
            false,
        );
        c.title(110, &activity::duration(t.active_ms), 60..1140, 506, false);
        c.label(36, "Active reading time", 60..1140, 625, false);
        c.fill(Rect(60, 708, 1080, 3), 0);
        for (i, (name, value)) in [
            ("Books", o.books.to_string()),
            ("Page turns", t.turns.to_string()),
            ("Sessions", t.sessions.to_string()),
            (
                "Average session",
                t.average_session_ms()
                    .map_or_else(|| "—".into(), activity::duration),
            ),
        ]
        .iter()
        .enumerate()
        {
            let x = 60 + i % 2 * 552;
            let y = 800 + i / 2 * 182;
            c.label(34, name, x..x + 506, y, false);
            c.title(60, value, x..x + 506, y + 70, false);
        }
        if !self.complete {
            c.button(CONTINUE, "Load more activity", false);
        }
        if scan.skipped() != 0 {
            c.label(
                34,
                &format!("Skipped {} unreadable records", scan.skipped()),
                60..1140,
                1320,
                false,
            );
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Button {
    Contents,
    Type,
    Saved,
    Highlight,
    Tools,
}
const BAR: [(Button, &str, usize, usize); 5] = [
    (Button::Contents, "Contents", 0, 218),
    (Button::Type, "Aa", 218, 352),
    (Button::Saved, "Saved", 762, 907),
    (Button::Highlight, "Highlight", 907, 1090),
    (Button::Tools, "•••", 1090, 1200),
];
impl Preferences {
    pub fn button(self, frame: &Frame, x: u16, y: u16) -> Option<Button> {
        if self.hide_footer
            || usize::from(y) < frame.height() - usize::from(INSET)
            || usize::from(y) >= frame.height()
        {
            return None;
        }
        let x = usize::from(x) * 1200 / frame.width();
        BAR.iter()
            .find(|(_, _, a, b)| (*a..*b).contains(&x))
            .map(|v| v.0)
            .or_else(|| (352..762).contains(&x).then_some(Button::Contents))
    }
    pub fn footer(
        self,
        frame: &mut Frame,
        screen: &ReaderScreen<'_>,
        marked: bool,
    ) -> Result<(), TextError> {
        if self.hide_footer {
            return Ok(());
        }
        let reader = screen.reader();
        let p = reader.progress();
        let top = frame.height() - usize::from(INSET);
        let w = frame.width();
        let labels = sinopia_core::controls::bookshelf::Labels::new(typography::SANS)?;
        for row in frame.rows_mut().skip(top + 5).take(7) {
            row.fill(201);
            row[..w * usize::from(p.book_permille) / 1000].fill(0);
        }
        for (key, label, a, b) in BAR {
            let x = a * w / 1200;
            if a > 0 {
                for row in frame.rows_mut().skip(top + 39).take(56) {
                    row[x..x + 2].fill(161);
                }
            }
            let label = if matches!(key, Button::Saved) && marked {
                "Saved •"
            } else {
                label
            };
            labels.line(
                frame,
                if matches!(key, Button::Type) {
                    49.
                } else {
                    33.
                },
                label,
                x + 4..b * w / 1200,
                top + 66,
                true,
            );
        }
        let page = match p.chapter_pages {
            Some(n) => format!("{} / {n}", p.page),
            None => format!("p. {}", p.page),
        };
        let ch = reader.chapter_index().unwrap_or(0);
        let chapter = reader.chapter_label(ch).unwrap_or("");
        let chapter = if chapter.is_empty() {
            format!("Chapter {}", ch + 1)
        } else {
            chapter.into()
        };
        let region = 365 * w / 1200..750 * w / 1200;
        labels.line(frame, 29., &chapter, region.clone(), top + 43, true);
        labels.line(
            frame,
            33.,
            &format!("{page}    ·    {}%", book_percent(p.book_permille)),
            region,
            top + 86,
            true,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_codec_respects_gray_thumbnail_budget() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../esp32/tests/support");
        let shelf = EpubShelf::<5>::open(&root, None).unwrap();
        let book = shelf
            .books()
            .iter()
            .find(|b| b.locations[0].ends_with("cover.epub"))
            .unwrap();
        let limits = Limits::embedded();
        let frame = thumbnail(book, &limits, THUMB_BYTES).unwrap();
        let bytes = frame.pixels().len();
        assert!(bytes <= THUMB_BYTES && bytes > 1);
        assert!(frame.pixels().iter().any(|&p| p < 100));
        assert!(thumbnail(book, &limits, bytes - 1).is_none());
        assert!(thumbnail(book, &limits, bytes).is_some());
    }

    #[test]
    fn preferences_and_progress_reject_unsupported_or_torn_records() {
        assert!(Preferences::decode("10201").is_none());
        assert!(Preferences::decode("1101").is_none());
        assert!(snapshot("1234567890abcdef 1 3 1001").is_none());
        for zones in [TapZones::Normal, TapZones::Reversed, TapZones::BothForward] {
            let p = Preferences {
                zones,
                justified: true,
                hide_footer: false,
                grid: true,
            };
            assert_eq!(Preferences::decode(&p.encode()), Some(p));
        }
    }
}
