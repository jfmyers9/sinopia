//! Policy for interactive desktop reading. Exports bypass this view entirely.
use sinopia_core::{
    BookId, Frame, Input, ProgressStore, Publication, ReadingPosition, TextReader, View,
};
use sinopia_storage::FileProgressStore;
use std::{env, fmt::Display, io, path::PathBuf};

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

pub fn local_store() -> Option<LocalProgress> {
    let configured = |name| {
        env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) =
        configured("SINOPIA_PROGRESS_DIR").or_else(|| configured("RUSTLE_PROGRESS_DIR"))
    {
        return Some(LocalProgress {
            current: FileProgressStore::new(dir),
            previous: None,
        });
    }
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
    Some(LocalProgress {
        current: FileProgressStore::new(root.join(name).join("progress")),
        previous: Some(FileProgressStore::new(root.join(previous).join("progress"))),
    })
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

pub struct ReadingView<'a, S> {
    reader: TextReader<'a>,
    store: S,
}

impl<'a, S: ProgressStore<Error: Display>> ReadingView<'a, S> {
    pub fn new(reader: TextReader<'a>, store: S, explicit_start: bool) -> Self {
        let mut view = Self { reader, store };
        if explicit_start {
            view.save();
        } else if !view.reader.is_chapter_layout() {
            match view.store.load(view.reader.book_id()) {
                Ok(Some(position)) => {
                    view.reader.restore_position(position);
                }
                Ok(None) => {}
                Err(e) => eprintln!("sinopia: could not read local progress: {e}"),
            }
        }
        view
    }

    fn save(&mut self) {
        if let Err(e) = self
            .store
            .save(self.reader.book_id(), self.reader.position())
        {
            eprintln!("sinopia: could not save local progress: {e}");
        }
    }
}

impl<S: ProgressStore<Error: Display>> View for ReadingView<'_, S> {
    fn handle(&mut self, input: Input) -> bool {
        let changed = self.reader.try_turn(input).unwrap_or_else(|error| {
            eprintln!("sinopia: could not turn page: {error}");
            false
        });
        if changed {
            self.save();
        }
        changed
    }

    fn render(&self, frame: &mut Frame) {
        self.reader.render(frame);
    }

    fn page_number(&self) -> Option<usize> {
        self.reader.page_number()
    }

    fn chapter_title(&self) -> Option<&str> {
        self.reader.chapter_title()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_core::TextStyle;
    use sinopia_storage::MemoryProgressStore;

    #[test]
    fn reopen_file_backed_epub_with_larger_font() {
        use sinopia_storage::FileReader;
        use std::{fs, time::SystemTime};
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("sinopia-reopen-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let open = |size| {
            let path = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../examples/the-tide-clock.epub"
            );
            let font = include_bytes!("../../../assets/fonts/LiberationSerif-Regular.ttf");
            let frame = Frame::new(480, 800, 384000).unwrap();
            let epub = Publication::open(FileReader::from(fs::File::open(path).unwrap())).unwrap();
            let mut store = LocalProgress {
                current: FileProgressStore::new(dir.join("sinopia")),
                previous: Some(FileProgressStore::new(dir.join("previous"))),
            };
            let saved = resume_epub(&epub, &mut store);
            let chapter = saved.and_then(|p| p.chapter).unwrap_or(0);
            let mut reader = TextReader::from_publication(
                epub.into(),
                chapter as usize,
                font,
                &frame,
                TextStyle::new(size),
            )
            .unwrap();
            if let Some(pos) = saved {
                assert!(reader.try_restore_position(pos).unwrap());
            }
            ReadingView::new(reader, store, false)
        };
        let old = dir.join("previous/8ba99b939a7053a0.position");
        fs::create_dir(dir.join("previous")).unwrap();
        fs::write(&old, "1:1:0").unwrap();
        let saved = {
            let mut first = open(24);
            assert_eq!(first.chapter_title(), Some("The Green Buoy"));
            assert!(first.handle(Input::Previous));
            assert_eq!(first.page_number(), Some(1));
            assert!(first.handle(Input::Next));
            assert!(first.handle(Input::Next));
            assert_eq!(first.chapter_title(), Some("The Green Buoy"));
            first.reader.page_range().start
        };
        let next = open(32);
        assert_eq!(next.chapter_title(), Some("The Green Buoy"));
        assert!(next.reader.page_range().contains(&saved));
        assert_eq!(open(24).page_number(), Some(2));
        assert!(
            dir.join(format!("sinopia/{}.position", next.reader.book_id()))
                .is_file()
        );
        assert_eq!(fs::read_to_string(old).unwrap(), "1:1:0");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn page_turns_resume_across_layouts_and_explicit_starts_override() {
        let text = include_str!("../../../examples/the-tide-clock.txt");
        let font = include_bytes!("../../../assets/fonts/LiberationSerif-Regular.ttf");
        let panel = Frame::new(480, 800, 384000).unwrap();
        let open = |size| TextReader::new(text, font, &panel, TextStyle::new(size)).unwrap();
        let mut first = ReadingView::new(open(24), MemoryProgressStore::default(), false);
        assert!(first.handle(Input::Next));
        let saved = first.reader.page_range().start;
        let resumed = ReadingView::new(open(32), first.store, false);
        assert!(resumed.reader.page_range().contains(&saved));
        // Reopening without a turn must not drift to an earlier page.
        let same = ReadingView::new(open(24), resumed.store, false);
        assert_eq!(same.reader.page_range().start, saved);
        let reset = ReadingView::new(open(24), same.store, true);
        assert_eq!(reset.page_number(), Some(1));
        assert_eq!(
            ReadingView::new(open(24), reset.store, false).page_number(),
            Some(1)
        );
    }
}
