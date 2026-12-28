use super::super::{Check, Outcome, Reviewer};
use super::*;
use sinopia_core::ReadingPosition;
use std::{fs, path::Path};

#[derive(Default)]
struct Station {
    pending: Option<Box<connect::Form>>,
    sample: bool,
    nested: bool,
    starts: usize,
    cancels: usize,
}

impl Host for Station {
    fn has_catalog(&self) -> bool {
        true
    }
    fn reviewer(&mut self) -> Option<&mut dyn Reviewer> {
        Some(self)
    }
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}

impl Reviewer for Station {
    fn begin(
        &mut self,
        _: Check,
        _: Box<connect::Form>,
        _: &Path,
        _: ReadingPosition,
    ) -> core::result::Result<(), Outcome> {
        panic!("unexpected sync")
    }
    fn poll(&mut self) -> Option<Outcome> {
        panic!("unexpected sync")
    }
    fn start_catalog(
        &mut self,
        form: Box<connect::Form>,
        path: String,
        epub: bool,
        _: &Path,
    ) -> core::result::Result<(), Outcome> {
        if self.nested && self.starts == 1 {
            assert_eq!(path, std::format!("{ROOT}/6"));
        } else {
            assert_eq!(path, ROOT);
        }
        assert!(form.catalog && !epub && self.pending.is_none());
        self.starts += 1;
        self.pending = Some(form);
        Ok(())
    }
    fn poll_catalog(&mut self) -> Option<Reply> {
        let mut form = self.pending.take().unwrap();
        let mut entries = Vec::new();
        if self.nested && self.starts != 2 {
            for number in 0..7 {
                entries.push(Entry {
                    title: std::format!("Section {number}"),
                    author: String::new(),
                    path: std::format!("{ROOT}/{number}"),
                    epub: false,
                });
            }
        }
        if self.sample {
            assert!(form.restore("demo", "https://reader.example", "fixture", true));
            for number in [9, 8] {
                entries.push(Entry {
                    title: "Same title".into(),
                    author: "Mara Vale".into(),
                    path: std::format!("{ROOT}/{number}/download"),
                    epub: true,
                });
            }
        }
        Some(Reply::Feed(form, entries))
    }
    fn cancel(&mut self) {
        self.cancels += 1;
        self.pending = None;
    }
}

#[derive(Default)]
struct Panel {
    reject: bool,
    image: u32,
}
impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        if core::mem::take(&mut self.reject) {
            return Err(io::Error::other("panel rejected refresh"));
        }
        self.image = crc32fast::hash(frame.pixels());
        Ok(())
    }
}

#[test]
fn failed_catalog_refresh_retires_controls_and_keeps_empty_home_reachable() {
    let root =
        std::env::temp_dir().join(std::format!("sinopia-opds-repaint-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let mut host = Station::default();
    let mut panel = Panel::default();
    let mut reader = Reader::open(&root, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    let home = panel.image;
    let choose = Event::Button(Button::Middle);
    for (index, reject) in [true, false].into_iter().enumerate() {
        reader.open_setup(&mut panel, &mut host, true).unwrap();
        reader.browse(&mut panel, &mut host, choose).unwrap();
        assert!(reader.loading());
        panel.reject = reject;
        let result = reader.step(&mut panel, Input::Reader(Event::Poll), &mut host);
        assert_eq!(result.is_err(), reject);
        assert!(!reader.loading() && host.pending.is_none());
        assert_eq!(host.cancels, 1);
        // After failure, an old Select can only return Home. A second
        // attempt can then show and dismiss the new feed normally.
        reader
            .step(&mut panel, Input::Reader(choose), &mut host)
            .unwrap();
        assert_eq!(panel.image, home);
        assert_eq!(host.starts, index + 1);
    }
    drop(reader);
    fs::remove_dir(root).unwrap();
}

const CHOOSE: Event = Event::Button(Button::Middle);
const NEXT: Event = Event::Button(Button::Page(Key::Next));

fn tap(x: u16, y: u16) -> Event {
    Event::Touch(Gesture::Tap(x, y))
}

#[test]
fn five_rows_share_touch_and_focus_geometry_without_confirming_repeated_taps() {
    let entries = [
        ("Authors", ""),
        ("The Tide Clock", "Mara Vale"),
        ("Night Atlas", "Theo North"),
        ("The Long Way to the Northern Sea", "Lila Moss"),
        ("Paper Moons", "Kai Rowan"),
        ("Last book", "An author"),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (title, author))| Entry {
        title: title.into(),
        path: std::format!("{ROOT}/{i}/download"),
        epub: i != 0,
        author: author.into(),
    })
    .collect();
    let mut catalog = Browser {
        mode: Mode::List,
        form: None,
        entries,
        history: Trail::default(),
        local: [None; ROWS],
        acquisition: None,
        top: 0,
        focus: 0,
        presented: false,
    };
    catalog.local[1] = Some(BookId::from_key("1234567890abcdef").unwrap());
    let mut frame = sinopia_reader::Limits::embedded().frame(480, 800).unwrap();
    let mut panel = Panel::default();
    catalog.present(&mut frame, &mut panel).unwrap();
    // Only the unowned book has a boxed Add action. Both include an
    // author line and a jacket within their own row.
    for (cy, gray) in [(267, 255), (389, 0)] {
        assert_eq!(frame.gray_at(346, cy), gray);
        assert_eq!(frame.gray_at(26, cy), 0);
        assert!((cy + 10..cy + 25).any(|y| (96..328).any(|x| frame.gray_at(x, y) == 0)));
    }
    let mut step = |catalog: &mut Browser, event| {
        catalog.present(&mut frame, &mut panel).unwrap();
        catalog.input(event)
    };
    assert_eq!(catalog.count(), 5);
    let swipe = |d| Event::Touch(Gesture::Swipe(d));
    assert!(matches!(
        step(&mut catalog, swipe(Direction::Left)),
        Action::Redraw
    ));
    assert_eq!(catalog.top, 5);
    assert!(matches!(
        step(&mut catalog, swipe(Direction::Left)),
        Action::Idle
    ));
    assert!(matches!(
        step(&mut catalog, swipe(Direction::Right)),
        Action::Redraw
    ));
    assert_eq!(catalog.top, 0);
    // The last visible book is entirely above both download controls.
    let choose = tap(393, 633);
    assert!(matches!(step(&mut catalog, choose), Action::Redraw));
    assert!(matches!(catalog.mode, Mode::Confirm(4)));
    assert!(matches!(step(&mut catalog, choose), Action::Idle));
    assert!(matches!(step(&mut catalog, tap(80, 42)), Action::Redraw));
    assert_eq!(catalog.focus, 4);
    assert!(matches!(step(&mut catalog, NEXT), Action::Redraw));
    assert!(matches!(step(&mut catalog, CHOOSE), Action::Redraw));
    assert_eq!((catalog.top, catalog.count()), (5, 1));
    assert!(matches!(step(&mut catalog, tap(400, 745)), Action::Idle));
    assert!(matches!(step(&mut catalog, tap(90, 745)), Action::Redraw));
    assert_eq!((catalog.top, catalog.count()), (0, 5));
    assert!(matches!(step(&mut catalog, tap(400, 745)), Action::Redraw));
    assert!(matches!(step(&mut catalog, CHOOSE), Action::Redraw));
    assert!(
        matches!(step(&mut catalog, tap(240, 744)), Action::Get(path, true) if path.ends_with("/5/download"))
    );
}

fn feed(reader: &mut Reader<'_>, panel: &mut Panel, host: &mut Station) {
    reader.open_setup(panel, host, true).unwrap();
    reader.browse(panel, host, CHOOSE).unwrap();
    reader
        .step(panel, Input::Reader(Event::Poll), host)
        .unwrap();
}

fn known_copy(root: &Path) -> std::path::PathBuf {
    use crate::sdcard::import::Download;
    let mut form = connect::Form::default();
    assert!(form.restore("demo", "https://reader.example", "fixture", true));
    let key = Acquisition::new(&form, "/api/v1/opds/8/download").unwrap();
    let mut staging = Download::start(root).unwrap();
    staging
        .append(include_bytes!(
            "../../../../../../examples/the-tide-clock.epub"
        ))
        .unwrap();
    staging.finish_catalog(Some(key), || false).unwrap()
}

fn browser<'a>(reader: &'a Reader<'_>) -> &'a Browser {
    let View::Catalog(browser) = &reader.overlay.as_ref().unwrap().view else {
        panic!()
    };
    browser
}

#[test]
fn on_device_opens_without_download_preserves_focus_and_resumes_after_restart() {
    let root = std::env::temp_dir().join(std::format!("sinopia-opds-open-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let path = known_copy(&root);
    let mut host = Station {
        sample: true,
        ..Station::default()
    };
    let mut panel = Panel::default();
    let mut reader = Reader::open(&root, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    feed(&mut reader, &mut panel, &mut host);
    let state = browser(&reader);
    assert!(state.local[0].is_none()); // Identical title, distinct acquisition.
    let id = state.local[1].unwrap();
    for event in [NEXT, CHOOSE, Event::Button(Button::HoldMiddle)] {
        reader
            .step(&mut panel, Input::Reader(event), &mut host)
            .unwrap();
    }
    assert_eq!(browser(&reader).focus, 1);
    for event in [CHOOSE, CHOOSE, NEXT] {
        reader
            .step(&mut panel, Input::Reader(event), &mut host)
            .unwrap();
    }
    assert_eq!(host.starts, 1);
    assert!(reader.reading());
    assert_eq!(reader.app().session().path(), Some(path.as_path()));
    let passage = reader.app().session().displayed().unwrap();
    let saved = root.join(std::format!("Sinopia/{id}.position"));
    let bytes = fs::read(&saved).unwrap();
    let turns = reader.app().session().tools().totals().turns;
    drop(reader);
    let mut reader = Reader::open(&root, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    assert_eq!(reader.app().session().displayed(), Some(passage));
    feed(&mut reader, &mut panel, &mut host);
    for (x, y) in [(240, 230), (105, 744)] {
        reader
            .step(
                &mut panel,
                Input::Reader(Event::Touch(Gesture::Tap(x, y))),
                &mut host,
            )
            .unwrap();
    }
    assert!(reader.reading());
    assert_eq!(host.starts, 2);
    assert_eq!(reader.app().session().displayed(), Some(passage));
    assert_eq!(reader.app().session().tools().totals().turns, turns);
    assert_eq!(fs::read(&saved).unwrap(), bytes);
    drop(reader);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn deleted_after_confirmation_cannot_open_or_trigger_download_on_repeated_tap() {
    let root =
        std::env::temp_dir().join(std::format!("sinopia-opds-delete-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let path = known_copy(&root);
    let mut host = Station {
        sample: true,
        ..Station::default()
    };
    let mut panel = Panel::default();
    let mut reader = Reader::open(&root, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    feed(&mut reader, &mut panel, &mut host);
    for event in [NEXT, CHOOSE] {
        reader
            .step(&mut panel, Input::Reader(event), &mut host)
            .unwrap();
    }
    assert!(browser(&reader).local[1].is_some());
    let before = reader.app().session().displayed();
    fs::remove_file(path).unwrap();
    for _ in 0..2 {
        reader
            .step(
                &mut panel,
                Input::Reader(Event::Touch(Gesture::Tap(105, 744))),
                &mut host,
            )
            .unwrap();
    }
    assert_eq!(host.starts, 1);
    assert_eq!(reader.app().session().displayed(), before);
    assert!(matches!(browser(&reader).mode, Mode::Missing(1)));
    reader
        .step(&mut panel, Input::Reader(CHOOSE), &mut host)
        .unwrap();
    assert_eq!(browser(&reader).focus, 1);
    assert_eq!(browser(&reader).local[1], None);
    drop(reader);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn local_swipe_then_section_back_reloads_parent_and_restores_button_focus() {
    let root = std::env::temp_dir().join(std::format!("sinopia-opds-back-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let mut host = Station {
        nested: true,
        ..Station::default()
    };
    let mut panel = Panel::default();
    let mut reader = Reader::open(&root, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    feed(&mut reader, &mut panel, &mut host);
    for event in [
        Event::Touch(Gesture::Swipe(Direction::Left)),
        NEXT,
        CHOOSE,
        Event::Poll,
        Event::Button(Button::HoldMiddle),
        Event::Poll,
    ] {
        reader
            .step(&mut panel, Input::Reader(event), &mut host)
            .unwrap();
    }
    let state = browser(&reader);
    assert_eq!((state.top, state.focus, host.starts), (5, 1, 3));
    drop(reader);
    fs::remove_dir_all(root).unwrap();
}
