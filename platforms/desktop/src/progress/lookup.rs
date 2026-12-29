//! Desktop owns file I/O and cancellation. The shared overlay still owns
//! selection, definition presentation and navigation.
use super::*;
use sinopia_core::TextReader;
use std::ops::Range;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
};

pub(super) fn load_dictionary(
    path: &Path,
    cancelled: &dyn Fn() -> bool,
) -> Result<FileDictionary, LookupError> {
    let open = |path: &Path| {
        if cancelled() {
            return Err(LookupError::Io);
        }
        let mut options = std::fs::File::options();
        options.read(true);
        #[cfg(unix)]
        {
            // A misconfigured FIFO must not strand the worker on open.
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(nix::libc::O_NONBLOCK);
        }
        let file = options.open(path).map_err(|_| LookupError::Io)?;
        if !file.metadata().is_ok_and(|meta| meta.is_file()) {
            return Err(LookupError::Io);
        }
        Ok(FileReader::from(file))
    };
    let file = |ext| path.with_extension(ext);
    let data = if file("dict").try_exists().map_err(|_| LookupError::Io)? {
        "dict"
    } else {
        "dict.dz"
    };
    let mut index = StarDict::begin_open(
        open(path)?,
        open(&path.with_extension("idx"))?,
        open(&file(data))?,
        64 * 1024,
    )?;
    if file("syn").try_exists().map_err(|_| LookupError::Io)? {
        index = index.with_synonyms(open(&file("syn"))?)?;
    }
    while !cancelled() {
        if index.step(128)? {
            return index.finish();
        }
    }
    Err(LookupError::Io)
}

impl DictionaryChain {
    #[cfg(test)]
    pub(super) fn lookup(&mut self, word: &str) -> Result<Option<String>, LookupError> {
        self.search(word, &|| false)
    }

    fn search(
        &mut self,
        word: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<String>, LookupError> {
        let mut first_error = None;
        for (index, path) in self.paths.iter().enumerate() {
            if self.choice.is_some_and(|selected| selected != index) {
                continue;
            }
            if cancelled() {
                return Err(LookupError::Io);
            }
            let result = match &self.cached {
                Some((cached, dictionary)) if *cached == index => dictionary.lookup(word),
                _ => load_dictionary(path, cancelled).and_then(|dictionary| {
                    if cancelled() {
                        return Err(LookupError::Io);
                    }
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
                Ok(Some(definition)) => {
                    self.status = LookupStatus::Definition(Some(index));
                    return Ok(Some(definition));
                }
                Ok(None) => {}
                Err(_) if cancelled() => return Err(LookupError::Io),
                Err(error) => {
                    eprintln!("sinopia: {}: {error}", path.display());
                    first_error.get_or_insert(error);
                }
            }
        }
        self.status = LookupStatus::Definition(None);
        first_error.map_or(Ok(None), Err)
    }
}

struct Reply {
    chain: DictionaryChain,
    result: Result<Option<String>, LookupError>,
}

struct Worker {
    cancel: Arc<AtomicBool>,
    reply: Receiver<Reply>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Worker {
    fn start(chain: &mut DictionaryChain, word: &str) -> Result<Self, LookupError> {
        let mut query = String::new();
        query
            .try_reserve_exact(word.len())
            .map_err(|_| LookupError::Limit)?;
        query.push_str(word);
        let mut sources = DictionaryChain {
            paths: Arc::clone(&chain.paths),
            choice: chain.choice,
            cached: chain.cached.take(),
            ..Default::default()
        };
        let (send, reply) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        std::thread::Builder::new()
            .name("sinopia-dictionary".into())
            .spawn(move || {
                let cancelled = || flag.load(Ordering::Relaxed);
                let result = sources.search(&query, &cancelled);
                if !cancelled() {
                    let _ = send.send(Reply {
                        chain: sources,
                        result,
                    });
                }
            })
            .map_err(|_| LookupError::Io)?;
        Ok(Self { reply, cancel })
    }
}

// One worker per open book. Cancelling never waits for an OS read. If the
// user picks another word before that read returns, only the latest request
// is retained, and a cancelled worker can never publish a definition.
#[derive(Default)]
pub(super) struct Lookup {
    pub(super) layout: std::cell::RefCell<Option<dictionary::Layout>>,
    requested: Option<Range<usize>>,
    worker: Option<Worker>,
}

impl Lookup {
    pub(super) fn pending(&self) -> bool {
        self.requested.is_some()
    }

    pub(super) fn request(&mut self, selection: Range<usize>) {
        if self.requested.as_ref() != Some(&selection) {
            self.cancel();
            self.requested = Some(selection);
        }
    }

    pub(super) fn cancel(&mut self) {
        self.layout.take();
        self.requested = None;
        if let Some(worker) = &self.worker {
            worker.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn advance(
        &mut self,
        chain: &mut DictionaryChain,
        overlay: &mut DictionaryOverlay,
        reader: &TextReader<'_>,
    ) -> bool {
        if self.requested != overlay.selected_range(reader) {
            self.cancel();
            return true;
        }
        if let Some(worker) = &self.worker {
            let reply = worker.reply.try_recv();
            if matches!(reply, Err(TryRecvError::Empty)) {
                return false;
            }
            let cancelled = worker.cancel.load(Ordering::Relaxed);
            self.worker = None;
            if !cancelled {
                self.requested = None;
                let result = match reply {
                    Ok(reply) => {
                        if !Arc::ptr_eq(&chain.paths, &reply.chain.paths)
                            || chain.choice != reply.chain.choice
                        {
                            return true;
                        }
                        chain.cached = reply.chain.cached;
                        chain.status = reply.chain.status;
                        reply.result
                    }
                    Err(_) => {
                        chain.status = LookupStatus::Definition(None);
                        Err(LookupError::Io)
                    }
                };
                overlay.lookup_selected(reader, |_| result);
                return true;
            }
        }
        let Some(word) = overlay.selected_word(reader) else {
            self.cancel();
            return true;
        };
        // StarDict treats queries over 255 UTF-8 bytes as misses. Never
        // copy a page-sized token just to send it to the worker.
        let result = if word.len() > 255 {
            Ok(None)
        } else {
            match Worker::start(chain, word) {
                Ok(worker) => {
                    self.worker = Some(worker);
                    return false;
                }
                Err(error) => Err(error),
            }
        };
        self.requested = None;
        chain.status = LookupStatus::Definition(None);
        overlay.lookup_selected(reader, |_| result);
        true
    }
}
