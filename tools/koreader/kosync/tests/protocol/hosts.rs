//! Run the same reviewed transaction against both real filesystem adapters.
//! Only the server, evidence and display hardware are simulated.
use super::{BOOK, FONT, Fake, REMOTE, TARGET, book_id, record, simulated_capture};
use sinopia_core::{
    Display, Frame, Input, ProgressStore, Publication, ReadingPosition, TextReader, TextStyle,
    controls::{Change, Command, ReaderScreen},
};
use sinopia_esp32::{
    sdcard::Session,
    waveshare::{self, Button},
};
use sinopia_kindle::{
    Profile,
    filesystem::{FileHost, Library},
};
use sinopia_kosync::{Error, RestoreError, Service};
use sinopia_reader::Limits;
use sinopia_storage::{
    FileProgressStore,
    record::{decode, encode},
};
use std::{fs, io, path::PathBuf, rc::Rc};

const PROFILE: Profile = Profile {
    width: 800,
    height: 480,
    font_size: 24,
};
const ORIGINAL: ReadingPosition = ReadingPosition {
    chapter: Some(1),
    byte_offset: 439,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Host {
    Kindle,
    Waveshare,
}

#[derive(Clone, Copy)]
enum Step {
    Open,
    Larger,
    Next,
}

struct Device {
    host: Host,
    root: PathBuf,
    state: PathBuf,
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

// Keep only the most recent presentation. The old record must still be
// visible during acknowledgement, even for the frame that turns the page.
struct Panel {
    record: PathBuf,
    prior: String,
    pixels: Vec<u8>,
}

impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        assert_eq!(frame.pixels().len(), 48_000);
        assert_eq!(fs::read_to_string(&self.record)?, self.prior);
        self.pixels.clear();
        self.pixels.extend_from_slice(frame.pixels());
        Ok(())
    }
}

impl Device {
    fn new(host: Host, case: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "sinopia-sync-{host:?}-{case}-{}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        let state = root.join(match host {
            Host::Kindle => "state",
            Host::Waveshare => "Sinopia",
        });
        let device = Self { host, root, state };
        fs::create_dir(device.root.join("Books")).unwrap();
        fs::write(device.root.join("Books/clock.epub"), BOOK).unwrap();
        device
    }

    fn record(&self) -> PathBuf {
        self.state.join(format!("{}.position", book_id()))
    }

    fn check_saved(&self, expected: ReadingPosition) {
        assert_eq!(fs::read_to_string(self.record()).unwrap(), encode(expected));
        assert!(!self.record().with_extension("new").exists());
    }

    // Every call discards the adapter after the action. A restart must recover
    // the anchor and size from the host's own files.
    fn run(&self, step: Step, size: u16) -> ReadingPosition {
        let mut panel = Panel {
            record: self.record(),
            prior: fs::read_to_string(self.record()).unwrap(),
            pixels: Vec::new(),
        };
        let anchor = match self.host {
            Host::Kindle => {
                use Command::{Menu, Right, Select};
                let mut library = Library::open(&self.root.join("Books"), &self.state).unwrap();
                assert_eq!(library.shelf().selected().unwrap().id, Some(book_id()));
                let commands: &[Command] = match step {
                    Step::Open => &[Select],
                    Step::Larger => &[Select, Menu, Right, Select],
                    Step::Next => &[Select, Right],
                };
                library
                    .run(
                        PROFILE,
                        FONT,
                        &Limits::embedded(),
                        &mut panel,
                        commands.iter().copied(),
                    )
                    .unwrap()
                    .unwrap()
            }
            Host::Waveshare => {
                let mut frame = waveshare::framebuffer().unwrap();
                let mut session = Session::open(Some(&self.root), &frame, |_| {}).unwrap();
                // Never accept the flash fallback, which has the same book ID.
                assert_eq!(session.path().unwrap(), self.root.join("Books/clock.epub"));
                waveshare::render_screen(session.screen(), &mut frame).unwrap();
                panel.present(&frame).unwrap();
                session.presented();
                let next = Button::Page(Input::Next);
                let buttons: &[(Button, Change)] = match step {
                    Step::Open => &[],
                    Step::Larger => &[
                        (Button::Middle, Change::Opened),
                        (next, Change::Redraw),
                        (Button::Middle, Change::Reflow),
                    ],
                    Step::Next => &[(next, Change::Turned)],
                };
                for &(button, change) in buttons {
                    assert_eq!(
                        session.press(&mut frame, &mut panel, button).unwrap(),
                        change
                    );
                }
                assert_eq!(session.screen().size(), size);
                session.screen().anchor()
            }
        };
        self.check_saved(anchor);
        self.check_page(&panel, step, anchor, size);
        anchor
    }

    // Start from the record observed before the host ran. Reproduce the
    // requested page independently, without comparing shelf or Aa pixels.
    fn check_page(&self, panel: &Panel, step: Step, anchor: ReadingPosition, size: u16) {
        let mut frame = Limits::embedded()
            .frame(PROFILE.width, PROFILE.height)
            .unwrap();
        let book = Publication::open(BOOK).unwrap();
        let reader =
            TextReader::from_publication(Rc::new(book), 0, FONT, &frame, TextStyle::new(size))
                .unwrap();
        let mut screen = ReaderScreen::new(reader, FONT, size);
        assert!(screen.restore(decode(&panel.prior).unwrap()).unwrap());
        if matches!(step, Step::Next) {
            assert_eq!(
                screen.handle(Command::Turn(Input::Next), &frame).unwrap(),
                Change::Turned
            );
        }
        assert_eq!(screen.anchor(), anchor);
        let reader = screen.reader();
        let byte = anchor.byte_offset as usize;
        assert!(reader.page_range().contains(&byte));
        let passage = &reader.page_text()[byte - reader.page_range().start..];
        if anchor == TARGET {
            assert!(passage.starts_with("sea went missing"));
        } else if anchor == ORIGINAL {
            assert!(passage.starts_with("need the other key"));
        }
        screen.render(&mut frame, FONT).unwrap();
        assert!(
            panel.pixels == frame.pixels(),
            "wrong reading page on {:?}",
            self.host
        );
    }

    fn trace<P: ProgressStore<Error = io::Error>>(&self, service: Service, mut store: P) {
        let (local, map) = simulated_capture();
        assert_eq!(local.position, ORIGINAL);
        let id = book_id();
        let bytes = fs::read(self.root.join("Books/clock.epub")).unwrap();
        let apply = |store: &mut P| {
            let mut fake = Fake::default();
            let mut client = fake.client(service, [record(REMOTE, 110), record(REMOTE, 110)]);
            let preview = client.pull(&local, &map).unwrap();
            assert_eq!(preview.incoming().unwrap().position, TARGET);
            let undo = preview
                .apply_remote(&local, id, &bytes, store)
                .unwrap()
                .unwrap();
            assert_eq!(fake.methods(), ["GET", "GET"]);
            self.check_saved(TARGET);
            if self.host == Host::Waveshare {
                assert_eq!(
                    fs::read_to_string(self.record().with_extension("bak")).unwrap(),
                    encode(local.position)
                );
            }
            undo
        };

        let size = PROFILE.font_size;
        store.save(id, local.position).unwrap();
        assert_eq!(self.run(Step::Open, size), local.position);
        let undo = apply(&mut store);
        assert_eq!(self.run(Step::Open, size), TARGET);
        let larger = size + 1;
        assert_eq!(self.run(Step::Larger, larger), TARGET);
        let size_file = self.state.join("sizes").join(format!("{id}.txt"));
        assert_eq!(fs::read_to_string(size_file).unwrap(), larger.to_string());
        let resumed = self.run(Step::Open, larger);
        assert_eq!(resumed, TARGET);
        undo.undo(resumed, &bytes, &mut store).unwrap();
        self.check_saved(local.position);
        assert_eq!(self.run(Step::Open, larger), local.position);

        let undo = apply(&mut store);
        let cached = self.run(Step::Open, larger);
        assert_eq!(cached, TARGET);
        let turned = self.run(Step::Next, larger);
        assert_ne!(turned, TARGET);
        // Exercise both stale guards. In the queued case only the persisted
        // position reveals the turn because the screen snapshot is old.
        let supplied = match service {
            Service::KoSync => turned,
            Service::BookOrbit => cached,
        };
        assert!(matches!(
            undo.undo(supplied, &bytes, &mut store),
            Err(RestoreError::Review(Error::Changed))
        ));
        self.check_saved(turned);
        assert_eq!(self.run(Step::Open, larger), turned);
    }
}

#[test]
fn kindle_library_review_reflow_restart_undo_and_turn() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let device = Device::new(Host::Kindle, "reflow");
        device.trace(service, FileHost::new(&device.state));
    }
}

#[test]
fn waveshare_sd_review_reflow_restart_undo_and_turn() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let device = Device::new(Host::Waveshare, "reflow");
        device.trace(service, FileProgressStore::on_fat(&device.state));
    }
}

#[path = "recovery.rs"]
mod recovery;

#[path = "statistics.rs"]
mod statistics;
