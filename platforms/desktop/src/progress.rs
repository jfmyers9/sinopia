//! Policy for interactive desktop reading. Exports bypass this view entirely.
pub mod statistics;
mod summary;
use summary::Summary;

use crate::{
    DEFAULT_FONT,
    window::{Shortcut, WindowView},
};
use sinopia_core::dictionary::{DictionaryOverlay, LookupError, StarDict};
use sinopia_core::{
    BookId, Frame, ProgressStore, Publication, ReadingPosition, View,
    controls::{Cause, Change, Command, ReaderScreen, ReadingEvent},
};
use sinopia_storage::{FileProgressStore, FileReader};
use std::{
    env,
    ffi::OsStr,
    fmt::Display,
    io,
    path::{Path, PathBuf},
    time::Instant,
};

const MAX_DICTIONARIES: usize = 8;
type FileDictionary = StarDict<FileReader, FileReader>;

fn load_dictionary(path: &Path) -> Result<FileDictionary, LookupError> {
    let open = |path: &Path| {
        std::fs::File::open(path)
            .map(FileReader::from)
            .map_err(|_| LookupError::Io)
    };
    StarDict::open(
        open(path)?,
        open(&path.with_extension("idx"))?,
        open(&path.with_extension("dict"))?,
    )
}

struct DictionaryChain {
    paths: Vec<PathBuf>,
    // Keep the highest priority dictionary that opened successfully warm.
    // Other dictionaries are opened only when reached and immediately dropped.
    cached: Option<(usize, FileDictionary)>,
}

impl DictionaryChain {
    fn from_settings(list: Option<&OsStr>, legacy: Option<&OsStr>) -> Option<Self> {
        let mut paths = Vec::new();
        if let Some(list) = list {
            for path in env::split_paths(list).filter(|p| !p.as_os_str().is_empty()) {
                if !paths.contains(&path) {
                    paths.push(path);
                    if paths.len() == MAX_DICTIONARIES {
                        break;
                    }
                }
            }
        }
        if paths.is_empty() {
            paths.push(legacy.filter(|p| !p.is_empty())?.into());
        }
        Some(Self {
            paths,
            cached: None,
        })
    }

    fn lookup(&mut self, word: &str) -> Result<Option<String>, LookupError> {
        let mut first_error = None;
        for (index, path) in self.paths.iter().enumerate() {
            let result = match &self.cached {
                Some((cached, dictionary)) if *cached == index => dictionary.lookup(word),
                _ => load_dictionary(path).and_then(|dictionary| {
                    let result = dictionary.lookup(word);
                    if self
                        .cached
                        .as_ref()
                        .is_none_or(|(cached, _)| index < *cached)
                    {
                        self.cached = Some((index, dictionary));
                    }
                    result
                }),
            };
            match result {
                Ok(Some(definition)) => return Ok(Some(definition)),
                Ok(None) => {}
                Err(error) => {
                    eprintln!("sinopia: {}: {error}", path.display());
                    first_error.get_or_insert(error);
                }
            }
        }
        first_error.map_or(Ok(None), Err)
    }
}

#[cfg(test)]
fn open_dictionary(path: &Path) -> Result<DictionaryChain, LookupError> {
    Ok(DictionaryChain {
        paths: vec![path.to_owned()],
        cached: Some((0, load_dictionary(path)?)),
    })
}

pub struct LocalProgress {
    current: FileProgressStore,
    previous: Option<FileProgressStore>,
}

impl ProgressStore for LocalProgress {
    type Error = io::Error;

    fn has_legacy_epub(&self) -> io::Result<bool> {
        if self.current.has_legacy_epub()? {
            return Ok(true);
        }
        self.previous
            .as_ref()
            .map_or(Ok(false), FileProgressStore::has_legacy_epub)
    }

    fn load(&self, book: BookId) -> io::Result<Option<ReadingPosition>> {
        match (self.current.load(book)?, &self.previous) {
            (None, Some(previous)) => previous.load(book),
            (position, _) => Ok(position),
        }
    }

    fn save(&mut self, book: BookId, position: ReadingPosition) -> io::Result<()> {
        self.current.save(book, position)
    }
}

fn configured(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn local_store() -> Option<LocalProgress> {
    if let Some(dir) =
        configured("SINOPIA_PROGRESS_DIR").or_else(|| configured("RUSTLE_PROGRESS_DIR"))
    {
        return Some(LocalProgress {
            current: FileProgressStore::new(dir),
            previous: None,
        });
    }
    let (current, previous) = state_dirs()?;
    Some(LocalProgress {
        current: FileProgressStore::new(current.join("progress")),
        previous: Some(FileProgressStore::new(previous.join("progress"))),
    })
}

fn state_dirs() -> Option<(PathBuf, PathBuf)> {
    let (root, name, previous) =
        if let Some(dir) = configured("XDG_STATE_HOME").filter(|p| p.is_absolute()) {
            (dir, "sinopia", "rustle")
        } else {
            let home = env::home_dir()?;
            if cfg!(target_os = "macos") {
                (
                    home.join("Library/Application Support"),
                    "Sinopia",
                    "Rustle",
                )
            } else {
                (home.join(".local/state"), "sinopia", "rustle")
            }
        };
    Some((root.join(name), root.join(previous)))
}

pub fn resume_epub<S: ProgressStore<Error: Display>>(
    book: &Publication<'_>,
    store: &mut S,
) -> Option<ReadingPosition> {
    match book.saved_position(store) {
        Ok(Some(pos))
            if pos
                .chapter
                .is_some_and(|i| (i as usize) < book.spine().len()) =>
        {
            Some(pos)
        }
        Err(e) => {
            eprintln!("sinopia: could not read local progress: {e}");
            None
        }
        _ => None,
    }
}

pub trait EventSink {
    fn receive(&mut self, event: ReadingEvent);
    fn summary(&self) -> Option<Summary> {
        None
    }
}

impl<F: FnMut(ReadingEvent)> EventSink for F {
    fn receive(&mut self, event: ReadingEvent) {
        self(event);
    }
}

pub struct ReadingView<'a, S, F> {
    screen: ReaderScreen<'a>,
    store: Option<S>,
    events: F,
    started: Option<Instant>,
    now: Box<dyn Fn() -> Instant + 'a>,
    occluded: bool,
    summary: Option<Summary>,
    dictionary: Option<DictionaryChain>,
    overlay: DictionaryOverlay,
}

impl<'a, S: ProgressStore<Error: Display>, F: EventSink> ReadingView<'a, S, F> {
    pub fn new(
        mut screen: ReaderScreen<'a>,
        store: Option<S>,
        explicit_start: bool,
        epub_resume: Option<ReadingPosition>,
        events: F,
    ) -> Result<Self, sinopia_core::EpubError> {
        if !explicit_start && let Some(store) = &store {
            let saved = if screen.reader().is_chapter_layout() {
                epub_resume.filter(|pos| screen.anchor().chapter == pos.chapter)
            } else {
                store.load(screen.reader().book_id()).unwrap_or_else(|e| {
                    eprintln!("sinopia: could not read local progress: {e}");
                    None
                })
            };
            if let Some(position) = saved {
                screen.restore(position)?;
            }
        }
        let mut view = Self {
            screen,
            store,
            events,
            started: None,
            now: Box::new(Instant::now),
            occluded: false,
            summary: None,
            dictionary: None,
            overlay: DictionaryOverlay::default(),
        };
        if explicit_start {
            view.save();
        }
        Ok(view)
    }

    fn save(&mut self) {
        if let Some(store) = &mut self.store
            && let Err(e) = store.save(self.screen.reader().book_id(), self.screen.anchor())
        {
            eprintln!("sinopia: could not save local progress: {e}");
        }
    }

    fn emit(&mut self, cause: Cause) {
        let now = (self.now)();
        if cause == Cause::Open && self.started.is_none() {
            self.started = Some(now);
        }
        let Some(started) = self.started else { return };
        self.events.receive(ReadingEvent {
            book: self.screen.reader().book_id(),
            position: self.screen.anchor(),
            elapsed: now.duration_since(started),
            cause,
        });
    }
}

impl<S: ProgressStore<Error: Display>, F: EventSink> WindowView for ReadingView<'_, S, F> {
    fn content(&self) -> &dyn View {
        self.screen.reader()
    }

    fn dictionary_open(&self) -> bool {
        self.overlay.is_open()
    }

    fn shortcut(&mut self, key: Shortcut, _: &Frame) -> Change {
        match key {
            Shortcut::Statistics if !self.dictionary_open() => self.toggle_statistics(),
            Shortcut::Dictionary if !self.menu_open() && !self.occluded => {
                self.emit(Cause::Hidden);
                if self.dictionary.is_none() {
                    let Some(chain) = DictionaryChain::from_settings(
                        env::var_os("SINOPIA_DICTIONARIES").as_deref(),
                        env::var_os("SINOPIA_DICTIONARY").as_deref(),
                    ) else {
                        return self.overlay.message(
                            "Set SINOPIA_DICTIONARIES to a path list or SINOPIA_DICTIONARY to one StarDict .ifo file, then restart Sinopia.",
                        );
                    };
                    self.dictionary = Some(chain);
                }
                self.overlay.open(self.screen.reader())
            }
            _ => Change::None,
        }
    }

    fn toggle_statistics(&mut self) -> Change {
        if self.summary.take().is_some() {
            if !self.occluded {
                self.emit(Cause::Shown);
            }
            return Change::Closed;
        }
        if self.screen.menu_open() || self.occluded || self.started.is_none() {
            return Change::None;
        }
        // Settle the visible interval before taking the snapshot.
        self.emit(Cause::Hidden);
        self.summary = self.events.summary();
        if self.summary.is_none() {
            self.emit(Cause::Shown);
            return Change::None;
        }
        Change::Opened
    }

    fn statistics_title(&self) -> Option<String> {
        self.summary.as_ref().map(Summary::title)
    }

    fn menu_open(&self) -> bool {
        self.summary.is_some() || self.screen.menu_open() || self.dictionary_open()
    }

    fn command(&mut self, command: Command, frame: &Frame) -> Change {
        if self.summary.is_some() {
            return match command {
                Command::Select | Command::Back => self.toggle_statistics(),
                _ => Change::None,
            };
        }
        let change = if let Some(change) =
            self.overlay
                .command(command, self.screen.reader(), frame, DEFAULT_FONT, |word| {
                    self.dictionary
                        .as_mut()
                        .ok_or(LookupError::Io)?
                        .lookup(word)
                }) {
            change
        } else {
            self.screen.handle(command, frame).unwrap_or_else(|error| {
                eprintln!("sinopia: could not update page: {error}");
                Change::None
            })
        };
        match change {
            Change::Turned => {
                self.emit(Cause::Turn);
                self.save();
            }
            Change::Opened if !self.occluded => self.emit(Cause::Hidden),
            Change::Closed | Change::Reflow => {
                if change == Change::Reflow {
                    self.emit(Cause::Reflow);
                }
                if !self.occluded {
                    self.emit(Cause::Shown);
                }
            }
            _ => {}
        }
        change
    }

    fn lifecycle(&mut self, cause: Cause) {
        if matches!(cause, Cause::Hidden | Cause::Shown) {
            let hidden = cause == Cause::Hidden;
            if hidden == self.occluded {
                return;
            }
            self.occluded = hidden;
            if self.menu_open() {
                return;
            }
        }
        self.emit(cause);
    }

    fn draw(&self, frame: &mut Frame) {
        match self.overlay.draw(self.screen.reader(), frame, DEFAULT_FONT) {
            Ok(true) => return,
            Ok(false) => {}
            Err(error) => eprintln!("sinopia: could not draw dictionary: {error}"),
        }
        if let Err(error) = self.screen.render(frame, DEFAULT_FONT) {
            eprintln!("sinopia: could not draw menu: {error}");
        }
        if let Some(summary) = &self.summary
            && let Err(error) = summary.draw(frame)
        {
            eprintln!("sinopia: could not draw statistics: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::{Input, TextReader, TextStyle};
    use sinopia_storage::MemoryProgressStore;

    #[test]
    fn reopen_file_backed_epub_with_larger_font() {
        use sinopia_storage::{FileCache, FileReader};
        use std::{fs, time::SystemTime};
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("sinopia-reopen-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let frame = Frame::new(480, 800, 384000).unwrap();
        let open = |size| {
            let path = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/the-tide-clock.epub"
            );
            let font = DEFAULT_FONT;

            let epub = Publication::open(FileReader::from(fs::File::open(path).unwrap()))
                .unwrap()
                .with_cache(FileCache::open(dir.join("cache")).unwrap());
            let mut store = LocalProgress {
                current: FileProgressStore::new(dir.join("sinopia")),
                previous: Some(FileProgressStore::new(dir.join("previous"))),
            };
            let saved = resume_epub(&epub, &mut store);
            let chapter = saved.and_then(|p| p.chapter).unwrap_or(0);
            let reader = TextReader::from_publication(
                epub.into(),
                chapter as usize,
                font,
                &frame,
                TextStyle::new(size),
            )
            .unwrap();
            ReadingView::new(
                ReaderScreen::new(reader, font, size),
                Some(store),
                false,
                saved,
                |_| {},
            )
            .unwrap()
        };
        let old = dir.join("previous/8ba99b939a7053a0.position");
        fs::create_dir(dir.join("previous")).unwrap();
        fs::write(&old, "1:1:0").unwrap();
        let saved = {
            let mut first = open(24);
            assert_eq!(first.content().chapter_title(), Some("The Green Buoy"));
            assert_eq!(first.command(Command::Left, &frame), Change::Turned);
            assert_eq!(first.content().page_number(), Some(1));
            assert_eq!(first.command(Command::Right, &frame), Change::Turned);
            assert_eq!(first.command(Command::Right, &frame), Change::Turned);
            assert_eq!(first.content().chapter_title(), Some("The Green Buoy"));
            first.screen.reader().page_range().start
        };
        let mut next = open(32);
        assert_eq!(next.content().chapter_title(), Some("The Green Buoy"));
        assert!(next.screen.reader().page_range().contains(&saved));
        let anchor = next.screen.anchor();
        assert_eq!(anchor.chapter, Some(1));
        assert_eq!(anchor.byte_offset as usize, saved);
        for direction in [Command::Right, Command::Left, Command::Left, Command::Right] {
            next.command(Command::Menu, &frame);
            next.command(direction, &frame);
            next.command(Command::Down, &frame);
            assert_eq!(next.command(Command::Select, &frame), Change::Reflow);
            assert_eq!(next.screen.anchor(), anchor);
            assert_eq!(next.screen.reader().chapter_index(), Some(1));
            assert!(next.screen.reader().page_range().contains(&saved));
        }
        assert_eq!(open(24).content().page_number(), Some(2));
        let before = next.screen.reader().page_range();
        assert_eq!(next.command(Command::Right, &frame), Change::Turned);
        assert_eq!(next.command(Command::Left, &frame), Change::Turned);
        assert_eq!(next.screen.reader().page_range(), before);
        assert_eq!(open(32).screen.anchor(), next.screen.reader().position());
        assert!(
            dir.join(format!(
                "sinopia/{}.position",
                next.screen.reader().book_id()
            ))
            .is_file()
        );
        assert_eq!(fs::read_to_string(old).unwrap(), "1:1:0");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn page_turns_resume_across_layouts_and_explicit_starts_override() {
        let text = include_str!("../tests/fixtures/the-tide-clock.txt");
        let font = DEFAULT_FONT;
        let panel = Frame::new(480, 800, 384000).unwrap();
        let open = |size, store, explicit| {
            let reader = TextReader::new(text, font, &panel, TextStyle::new(size)).unwrap();
            ReadingView::new(
                ReaderScreen::new(reader, font, size),
                store,
                explicit,
                None,
                |_| {},
            )
            .unwrap()
        };
        let mut first = open(24, Some(MemoryProgressStore::default()), false);
        assert_eq!(
            first.command(Command::Turn(Input::Next), &panel),
            Change::Turned
        );
        let saved = first.screen.reader().page_range().start;
        let mut resumed = open(32, first.store, false);
        assert!(resumed.screen.reader().page_range().contains(&saved));
        for direction in [Command::Right, Command::Right, Command::Left] {
            resumed.command(Command::Select, &panel);
            resumed.command(direction, &panel);
            assert_eq!(resumed.command(Command::Select, &panel), Change::Reflow);
            assert_eq!(resumed.screen.anchor().byte_offset as usize, saved);
            assert!(resumed.screen.reader().page_range().contains(&saved));
        }
        // Reopening without a turn must not drift to an earlier page.
        let same = open(24, resumed.store, false);
        assert_eq!(same.screen.reader().page_range().start, saved);
        let reset = open(24, same.store, true);
        assert_eq!(reset.content().page_number(), Some(1));
        assert_eq!(
            open(24, reset.store, false).content().page_number(),
            Some(1)
        );
    }

    #[test]
    fn failed_turn_preserves_an_interior_anchor_without_a_store() {
        let panel = Frame::with_format(800, 480, sinopia_core::PixelFormat::Mono1, 48000).unwrap();
        let text = include_str!("../tests/fixtures/the-tide-clock.txt");
        let reader = TextReader::new(text, DEFAULT_FONT, &panel, TextStyle::new(24)).unwrap();
        let mut screen = ReaderScreen::new(reader, DEFAULT_FONT, 24);
        let anchor = ReadingPosition {
            chapter: None,
            byte_offset: 12,
        };
        assert!(screen.restore(anchor).unwrap());
        let mut view =
            ReadingView::new(screen, None::<MemoryProgressStore>, false, None, |_| {}).unwrap();
        assert_eq!(view.command(Command::Left, &panel), Change::None);
        view.command(Command::Menu, &panel);
        view.command(Command::Left, &panel);
        assert_eq!(view.command(Command::Select, &panel), Change::Reflow);
        assert_eq!(view.screen.size(), 23);
        assert_eq!(view.screen.anchor(), anchor);
        assert_eq!(view.command(Command::Right, &panel), Change::Turned);
        assert_eq!(view.screen.anchor(), view.screen.reader().position());
        assert_ne!(view.screen.anchor(), anchor);
    }

    #[derive(Default)]
    struct Writes(Vec<ReadingPosition>);

    impl ProgressStore for Writes {
        type Error = std::convert::Infallible;

        fn load(&self, _: BookId) -> Result<Option<ReadingPosition>, Self::Error> {
            Ok(self.0.last().copied())
        }

        fn save(&mut self, _: BookId, position: ReadingPosition) -> Result<(), Self::Error> {
            self.0.push(position);
            Ok(())
        }
    }

    #[test]
    fn redraw_cancel_and_reflow_never_save_or_count_as_turns() {
        use Command::*;
        let mut panel = Frame::new(480, 800, 384000).unwrap();
        let text = include_str!("../tests/fixtures/the-tide-clock.txt");
        let reader = TextReader::new(text, DEFAULT_FONT, &panel, TextStyle::new(24)).unwrap();
        let book = reader.book_id();
        let mut trace = Vec::new();
        let mut view = ReadingView::new(
            ReaderScreen::new(reader, DEFAULT_FONT, 24),
            Some(Writes::default()),
            false,
            None,
            |event| trace.push(event),
        )
        .unwrap();

        view.lifecycle(Cause::Open);
        assert_eq!(view.command(Left, &panel), Change::None);
        assert_eq!(view.command(Right, &panel), Change::Turned);
        let anchor = view.screen.anchor();
        view.draw(&mut panel);
        let original = panel.pixels().to_vec();
        for command in [Menu, Right, Back] {
            view.command(command, &panel);
            view.draw(&mut panel);
        }
        assert_eq!(panel.pixels(), original);
        view.command(Menu, &panel);
        view.lifecycle(Cause::Hidden);
        view.lifecycle(Cause::Shown);
        view.command(Right, &panel);
        assert_eq!(view.command(Select, &panel), Change::Reflow);
        view.draw(&mut panel);
        let changed = panel.pixels().to_vec();
        assert_ne!(changed, original);
        view.draw(&mut panel);
        assert_eq!(panel.pixels(), changed);
        view.lifecycle(Cause::Suspend);
        view.lifecycle(Cause::Resume);
        view.lifecycle(Cause::Close);
        assert_eq!(view.store.unwrap().0, [anchor]);
        assert!(
            trace
                .windows(2)
                .all(|pair| pair[0].elapsed <= pair[1].elapsed)
        );
        assert!(trace[0].elapsed.is_zero());
        assert!(trace.iter().all(|event| event.book == book));
        assert!(trace[1..].iter().all(|event| event.position == anchor));
        assert_eq!(
            trace.iter().map(|event| event.cause).collect::<Vec<_>>(),
            [
                Cause::Open,
                Cause::Turn,
                Cause::Hidden,
                Cause::Shown,
                Cause::Hidden,
                Cause::Reflow,
                Cause::Shown,
                Cause::Suspend,
                Cause::Resume,
                Cause::Close
            ]
        );
    }

    struct DictionaryFixture(PathBuf);

    impl DictionaryFixture {
        fn new() -> Self {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = env::temp_dir().join(format!(
                "sinopia-dictionaries-{}-{stamp}",
                std::process::id()
            ));
            std::fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn write(&self, name: &str, entries: &[(&str, &[u8])]) -> PathBuf {
            let path = self.0.join(name).with_extension("ifo");
            let mut index = Vec::new();
            let mut data = Vec::new();
            for (word, body) in entries {
                index.extend_from_slice(word.as_bytes());
                index.push(0);
                index.extend_from_slice(&(data.len() as u32).to_be_bytes());
                index.extend_from_slice(&(body.len() as u32).to_be_bytes());
                data.extend_from_slice(body);
            }
            std::fs::write(
                &path,
                format!(
                    "StarDict's dict ifo file\nversion=3.0.0\nbookname={name}\nwordcount={}\nidxfilesize={}\nsametypesequence=m\n",
                    entries.len(),
                    index.len(),
                ),
            ).unwrap();
            std::fs::write(path.with_extension("idx"), index).unwrap();
            std::fs::write(path.with_extension("dict"), data).unwrap();
            path
        }
    }

    impl Drop for DictionaryFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn dictionary_settings_keep_native_order_and_bound_distinct_paths() {
        let paths = (0..=MAX_DICTIONARIES)
            .map(|i| PathBuf::from(format!("Dictionary {i}.ifo")))
            .collect::<Vec<_>>();
        let legacy = OsStr::new("Legacy dictionary.ifo");
        assert!(DictionaryChain::from_settings(None, None).is_none());
        for list in [None, Some(OsStr::new(""))] {
            assert_eq!(
                DictionaryChain::from_settings(list, Some(legacy))
                    .unwrap()
                    .paths,
                [PathBuf::from(legacy)]
            );
        }
        let list = env::join_paths(
            [Path::new(""), &paths[0]]
                .into_iter()
                .chain(paths.iter().map(PathBuf::as_path)),
        )
        .unwrap();
        let chain = DictionaryChain::from_settings(Some(&list), Some(legacy)).unwrap();
        assert_eq!(chain.paths, paths[..MAX_DICTIONARIES]);
        assert!(chain.cached.is_none());
    }

    #[test]
    fn dictionary_chain_respects_priority_and_skips_damaged_definitions() {
        let fixture = DictionaryFixture::new();
        let primary = fixture.write(
            "Primary dictionary",
            &[("reef", b"First"), ("tide", b"\xff")],
        );
        let fallback = fixture.write(
            "Fallback dictionary",
            &[("reef", b"Second"), ("sea", b"Ocean"), ("tide", b"Current")],
        );
        let mut legacy = DictionaryChain::from_settings(None, Some(primary.as_os_str())).unwrap();
        assert_eq!(legacy.lookup("reef"), Ok(Some("First".into())));
        assert_eq!(legacy.lookup("sea"), Ok(None));
        assert_eq!(legacy.lookup("tide"), Err(LookupError::Definition));

        let list = env::join_paths([&primary, &fallback]).unwrap();
        let mut chain = DictionaryChain::from_settings(Some(&list), None).unwrap();
        assert_eq!(chain.lookup("reef"), Ok(Some("First".into())));
        assert_eq!(chain.lookup("sea"), Ok(Some("Ocean".into())));
        assert_eq!(chain.lookup("tide"), Ok(Some("Current".into())));
        assert_eq!(chain.lookup("absent"), Ok(None));
        assert_eq!(chain.cached.as_ref().unwrap().0, 0);

        // A healthy primary can still answer after the fallback is removed.
        std::fs::remove_file(fallback).unwrap();
        assert_eq!(chain.lookup("reef"), Ok(Some("First".into())));
        assert_eq!(chain.lookup("sea"), Err(LookupError::Io));
    }

    #[test]
    fn dictionary_fallback_modal_excludes_time_and_restores_the_passage() {
        use sinopia_core::PixelFormat;
        use sinopia_statistics::FileStore;
        use std::{cell::Cell, time::Duration};

        let fixture = DictionaryFixture::new();
        let primary = fixture.write("Primary", &[("sea", b"Wrong definition")]);
        std::fs::write(primary.with_extension("idx"), b"damaged index").unwrap();
        let fallback = fixture.write("Fallback", &[("sea", b"Ocean")]);
        let list = env::join_paths([&primary, &fallback]).unwrap();
        let mut chain = DictionaryChain::from_settings(Some(&list), None).unwrap();
        assert_eq!(chain.lookup("missing"), Err(LookupError::Index));

        let mut frame = Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap();
        let source = "Sea salt lies on the rocks.\n".repeat(60);
        let reader = TextReader::new(source, DEFAULT_FONT, &frame, TextStyle::new(24)).unwrap();
        let book = reader.book_id();
        let mut screen = ReaderScreen::new(reader, DEFAULT_FONT, 24);
        let anchor = ReadingPosition {
            chapter: None,
            byte_offset: 4,
        };
        assert!(screen.restore(anchor).unwrap());
        let directory = fixture.0.join("statistics");
        let stats = statistics::Statistics::new(Some(directory.clone()));
        let seconds = Cell::new(0);
        let start = Instant::now();
        let mut view =
            ReadingView::new(screen, Some(Writes::default()), false, None, stats).unwrap();
        view.now = Box::new(|| start + Duration::from_secs(seconds.get()));
        view.dictionary = DictionaryChain::from_settings(Some(&list), None);

        view.lifecycle(Cause::Open);
        view.draw(&mut frame);
        let original = frame.pixels().to_vec();
        seconds.set(5);
        assert_eq!(view.shortcut(Shortcut::Dictionary, &frame), Change::Opened);
        assert!(view.dictionary.as_ref().unwrap().cached.is_none());
        seconds.set(30);
        assert_eq!(view.command(Command::Select, &frame), Change::Redraw);
        assert_eq!(
            view.dictionary.as_ref().unwrap().cached.as_ref().unwrap().0,
            1
        );
        view.draw(&mut frame);
        let mut expected = Frame::with_format(800, 480, PixelFormat::Mono1, 48_000).unwrap();
        let mut overlay = DictionaryOverlay::default();
        let reader = view.screen.reader();
        overlay.open(reader);
        overlay.command(Command::Select, reader, &expected, DEFAULT_FONT, |word| {
            assert_eq!(word, "Sea");
            Ok(Some("Ocean".into()))
        });
        overlay.draw(reader, &mut expected, DEFAULT_FONT).unwrap();
        assert!(
            frame.pixels() == expected.pixels(),
            "the overlay should render the fallback definition"
        );
        assert_eq!(
            view.command(Command::Turn(Input::Next), &frame),
            Change::None
        );
        seconds.set(45);
        assert_eq!(view.command(Command::Back, &frame), Change::Closed);
        view.draw(&mut frame);
        assert!(
            frame.pixels() == original,
            "closing should restore the original page"
        );
        assert_eq!(view.screen.anchor(), anchor);
        assert!(view.store.as_ref().unwrap().0.is_empty());
        seconds.set(47);
        view.lifecycle(Cause::Close);
        let (history, skipped) = FileStore::new(directory).load(book).unwrap();
        assert_eq!(skipped, 0);
        let totals = history.totals(None);
        assert_eq!(totals.sessions, 1);
        assert_eq!(totals.turns, 0);
        assert_eq!(totals.active_ms, 7_000);
    }
}
