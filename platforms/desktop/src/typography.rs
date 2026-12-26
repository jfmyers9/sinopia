//! Desktop fonts and global or per-book reading preferences. Keep one Typography
//! alive across book opens. Readers borrow its font bytes, never a file handle.
use crate::{DEFAULT_FONT, Result};
use sinopia_core::{
    BookId, Frame, TextReader, TextStyle,
    controls::{TypeCatalog, TypeSettings, scale_style},
};
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::BTreeMap,
    env,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const FILE: &str = "typography-v1";
const MAX_SETTINGS: usize = 8192;

struct Builtin {
    key: &'static str,
    name: &'static str,
    bytes: &'static [u8],
}

const BUILTINS: &[Builtin] = &[
    Builtin {
        key: "builtin:serif",
        name: "Liberation Serif",
        bytes: DEFAULT_FONT,
    },
    Builtin {
        key: "builtin:sans",
        name: "Liberation Sans",
        bytes: sinopia_fonts::SANS,
    },
];

#[derive(Debug, PartialEq, Eq)]
enum Face {
    Builtin(usize),
    File(PathBuf),
}

pub fn settings_dir() -> Option<PathBuf> {
    if let Some(path) = env::var_os("SINOPIA_SETTINGS_DIR").filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    if let Some(root) = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return Some(root.join("sinopia"));
    }
    Some(env::home_dir()?.join(if cfg!(target_os = "macos") {
        "Library/Application Support/Sinopia"
    } else {
        ".config/sinopia"
    }))
}

#[derive(Default)]
pub struct Overrides {
    /// Save Aa changes under the current BookId and leave global defaults alone.
    pub per_book: bool,
    pub layout: sinopia_core::LayoutOptions,
    pub justify: bool,
    /// Bundled face selected by --typeface (0 Serif, 1 Sans).
    pub builtin: Option<usize>,
    pub font: Option<PathBuf>,
    pub size: Option<u16>,
    pub margin: Option<u16>,
    pub line_gap: Option<u16>,
}

impl Overrides {
    pub fn any(&self) -> bool {
        self.per_book
            || self.justify
            || self.layout != sinopia_core::LayoutOptions::default()
            || self.builtin.is_some()
            || self.font.is_some()
            || self.size.is_some()
            || self.margin.is_some()
            || self.line_gap.is_some()
    }

    fn apply_to(&self, base: TextStyle) -> TextStyle {
        TextStyle {
            font_size: self.size.unwrap_or(base.font_size),
            margin: self.margin.unwrap_or(base.margin),
            line_gap: self.line_gap.unwrap_or(base.line_gap),
        }
    }
}

// One line of decimal pixel values followed by a stable face key or absolute path.
// The path is the entire remainder, including any spaces or newlines.
fn read_settings(dir: &Path) -> Option<(TextStyle, Face)> {
    let mut record = String::new();
    File::open(dir.join(FILE))
        .ok()?
        .take(MAX_SETTINGS as u64 + 1)
        .read_to_string(&mut record)
        .ok()?;
    if record.len() > MAX_SETTINGS {
        return None;
    }
    let (values, font) = record.split_once('\n')?;
    let mut values = values.split_whitespace();
    let style = TextStyle {
        font_size: values.next()?.parse().ok()?,
        margin: values.next()?.parse().ok()?,
        line_gap: values.next()?.parse().ok()?,
    };
    if style.font_size == 0 || values.next().is_some() {
        return None;
    }
    let face = if font.is_empty() {
        // Legacy v1 records used an empty path for Liberation Serif.
        Face::Builtin(0)
    } else if font.starts_with("builtin:") {
        // Retain size and spacing even if a newer build saved an unknown face.
        Face::Builtin(
            BUILTINS
                .iter()
                .position(|face| face.key == font)
                .unwrap_or(0),
        )
    } else if Path::new(font).is_absolute() {
        Face::File(font.into())
    } else {
        return None;
    };
    Some((style, face))
}

fn save_settings(dir: &Path, style: TextStyle, font: &str) -> io::Result<()> {
    let record = format!(
        "{} {} {}\n{font}",
        style.font_size, style.margin, style.line_gap
    );
    if record.len() > MAX_SETTINGS {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    fs::create_dir_all(dir)?;
    let staged = dir.join(format!(".{FILE}-{}.tmp", std::process::id()));
    let mut file = File::create_new(&staged)?;
    let result = (|| {
        file.write_all(record.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&staged, dir.join(FILE))
    })();
    if result.is_err() {
        let _ = fs::remove_file(staged);
    }
    result
}

struct FontFile {
    path: PathBuf,
    bytes: OnceCell<Vec<u8>>,
}

impl FontFile {
    fn load(&self) -> io::Result<&[u8]> {
        if let Some(bytes) = self.bytes.get() {
            return Ok(bytes);
        }
        if !self.path.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let bytes = fs::read(&self.path)?;
        Ok(self.bytes.get_or_init(|| bytes))
    }
}

// Files outside fonts/ may be known only when a specific book opens.
// Append without moving or replacing bytes borrowed by already-open readers.
struct ExtraFont {
    file: FontFile,
    next: OnceCell<Box<ExtraFont>>,
}

struct BookSettings {
    #[cfg(feature = "window")]
    options: Overrides,
    // Session changes supersede startup flags even when persistence fails.
    applied: RefCell<BTreeMap<BookId, TypeSettings>>,
    extra: OnceCell<Box<ExtraFont>>,
}

fn book_dir(dir: &Path, id: BookId) -> PathBuf {
    dir.join("books").join(id.to_string())
}

pub struct Typography {
    directory: Option<PathBuf>,
    #[cfg(feature = "window")]
    default_size: u16,
    // File indices follow the fixed set of bundled faces.
    files: Vec<FontFile>,
    global: Cell<TypeSettings>,
    layout: sinopia_core::LayoutOptions,
    justify: bool,
    books: Option<BookSettings>,
}

impl Typography {
    /// Pass no directory for headless output. Explicit flags take precedence
    /// over individual saved fields and are only persisted by an Aa apply.
    pub fn load(
        frame: &Frame,
        default_size: u16,
        options: Overrides,
        directory: Option<PathBuf>,
    ) -> Result<Self> {
        if options.builtin.is_some() && options.font.is_some() {
            return Err("--typeface and --font cannot be combined".into());
        }
        if options.builtin.is_some_and(|i| i >= BUILTINS.len()) {
            return Err("unknown bundled typeface".into());
        }
        let directory = directory.map(std::path::absolute).transpose()?;
        let saved = directory.as_deref().and_then(read_settings);
        let (saved_style, saved_font) = saved.unzip();
        let mut paths = Vec::new();
        if let Some(dir) = &directory
            && let Ok(entries) = fs::read_dir(dir.join("fonts"))
        {
            for path in entries.flatten().map(|entry| entry.path()) {
                if path.extension().is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("ttf") || ext.eq_ignore_ascii_case("otf")
                }) && path.is_file()
                {
                    paths.push(path);
                }
            }
        }
        let (builtin, saved_path) = match saved_font {
            Some(Face::Builtin(index)) => (index, None),
            Some(Face::File(path)) if path.is_file() => (0, Some(path)),
            _ => (0, None),
        };
        let builtin = options.builtin.unwrap_or(builtin);
        let explicit = options.font.as_ref().map(std::path::absolute).transpose()?;
        paths.extend(saved_path.iter().cloned());
        paths.extend(explicit.iter().cloned());
        paths.sort();
        paths.dedup();

        let selected = if options.builtin.is_some() {
            None
        } else {
            explicit.as_ref().or(saved_path.as_ref())
        };
        let files: Vec<_> = paths
            .into_iter()
            .map(|path| FontFile {
                path,
                bytes: OnceCell::new(),
            })
            .collect();
        // Validate with the selected face. A layout from a larger profile
        // must not prevent opening the book, even after a font disappears.
        let defaults = TextStyle::new(options.size.unwrap_or(default_size));
        let resolve = |bytes: &[u8]| -> Result<TextStyle> {
            let style = options.apply_to(saved_style.unwrap_or(defaults));
            match TextReader::new("", bytes, frame, style) {
                Ok(_) => Ok(style),
                Err(sinopia_core::TextError::PageTooSmall) if saved_style.is_some() => {
                    let fallback = options.apply_to(defaults);
                    TextReader::new("", bytes, frame, fallback)?;
                    Ok(fallback)
                }
                Err(error) => Err(error.into()),
            }
        };
        let mut current = None;
        if let Some((index, file)) = files
            .iter()
            .enumerate()
            .find(|(_, f)| Some(&f.path) == selected)
        {
            match file.load().map_err(Into::into).and_then(resolve) {
                Ok(style) => {
                    current = Some(TypeSettings {
                        font: BUILTINS.len() + index,
                        style,
                    })
                }
                Err(error) if explicit.is_some() => {
                    return Err(format!("{}: {error}", file.path.display()).into());
                }
                Err(error) => eprintln!(
                    "sinopia: using Liberation Serif: {}: {error}",
                    file.path.display()
                ),
            }
        }
        let current = match current {
            Some(settings) => settings,
            None => TypeSettings {
                font: builtin,
                style: resolve(BUILTINS[builtin].bytes)?,
            },
        };
        Ok(Self {
            directory,
            #[cfg(feature = "window")]
            default_size: default_size.max(1),
            files,
            global: Cell::new(current),
            layout: options.layout,
            justify: options.justify,
            books: options.per_book.then(|| BookSettings {
                #[cfg(feature = "window")]
                options,
                applied: RefCell::default(),
                extra: OnceCell::new(),
            }),
        })
    }

    #[cfg(feature = "window")]
    pub fn default_size(&self) -> u16 {
        self.default_size
    }

    /// Advanced command-line options live for one invocation, including
    /// subsequent library selections. The saved Aa record stays compatible.
    pub fn configure<'a>(&self, reader: TextReader<'a>) -> Result<TextReader<'a>> {
        let mut reader = reader.with_layout(self.layout)?;
        reader.set_justified(self.justify);
        Ok(reader)
    }

    fn fonts(&self) -> impl Iterator<Item = &FontFile> {
        let first = self.books.as_ref().and_then(|books| books.extra.get());
        let extra = std::iter::successors(first, |entry| entry.next.get()).map(|entry| &entry.file);
        self.files.iter().chain(extra)
    }

    fn font_file(&self, index: usize) -> Option<&FontFile> {
        self.fonts().nth(index.checked_sub(BUILTINS.len())?)
    }

    /// Initial layout before the book identity is known. Never inherits a
    /// previous book's size, spacing or font.
    pub fn layout(&self) -> (&[u8], TextStyle) {
        self.layout_scaled(100)
    }

    #[cfg(feature = "window")]
    pub fn layout_scaled(&self, scale_percent: u16) -> (&[u8], TextStyle) {
        let current = self.global.get();
        // Both startup and Apply load and validate before committing a font.
        (
            self.font_bytes(current.font)
                .expect("active font is loaded"),
            scale_style(current.style, scale_percent),
        )
    }

    #[cfg(not(feature = "window"))]
    fn layout_scaled(&self, scale_percent: u16) -> (&[u8], TextStyle) {
        let current = self.global.get();
        (
            self.font_bytes(current.font)
                .expect("active font is loaded"),
            scale_style(current.style, scale_percent),
        )
    }

    /// Apply book settings before looking up a page number or restoring a
    /// source position. For ordinary opens, screen() handles this directly.
    #[cfg(feature = "window")]
    #[must_use]
    pub fn prepare<'a>(&'a self, reader: &mut TextReader<'a>) -> TypeSettings {
        self.prepare_scaled(reader, 100)
    }

    #[cfg(feature = "window")]
    #[must_use]
    pub fn prepare_scaled<'a>(
        &'a self,
        reader: &mut TextReader<'a>,
        scale_percent: u16,
    ) -> TypeSettings {
        use sinopia_core::{EpubError, TextError};
        let global = self.global.get();
        let Some(books) = &self.books else {
            return global;
        };
        let id = reader.book_id();
        let mut settings = if let Some(applied) = books.applied.borrow().get(&id) {
            *applied
        } else {
            let Some((style, face)) = self
                .directory
                .as_ref()
                .and_then(|dir| read_settings(&book_dir(dir, id)))
            else {
                return global;
            };
            let font = if books.options.font.is_some() || books.options.builtin.is_some() {
                global.font
            } else {
                match face {
                    Face::Builtin(index) => index,
                    Face::File(path) if path.is_file() => self.book_font(books, path),
                    Face::File(_) => 0,
                }
            };
            TypeSettings {
                font,
                style: books.options.apply_to(style),
            }
        };
        if settings == global {
            return global;
        }
        let restyle = |reader: &mut TextReader<'a>, settings: TypeSettings| {
            let bytes = self
                .font_bytes(settings.font)
                .ok_or(EpubError::Layout(TextError::InvalidFont))?;
            reader.try_restyle(bytes, scale_style(settings.style, scale_percent))
        };
        let mut result = restyle(reader, settings);
        if matches!(result, Err(EpubError::Layout(TextError::InvalidFont))) {
            settings.font = 0;
            result = restyle(reader, settings);
        }
        match result {
            Ok(true) => settings,
            Ok(false) => global,
            Err(error) => {
                eprintln!("sinopia: ignoring book typography: {error}");
                global
            }
        }
    }

    #[cfg(feature = "window")]
    fn book_font(&self, books: &BookSettings, path: PathBuf) -> usize {
        if let Some(index) = self.files.iter().position(|file| file.path == path) {
            return BUILTINS.len() + index;
        }
        let mut index = BUILTINS.len() + self.files.len();
        let mut slot = &books.extra;
        while let Some(entry) = slot.get() {
            if entry.file.path == path {
                return index;
            }
            index += 1;
            slot = &entry.next;
        }
        slot.get_or_init(|| {
            Box::new(ExtraFont {
                file: FontFile {
                    path,
                    bytes: OnceCell::new(),
                },
                next: OnceCell::new(),
            })
        });
        index
    }

    #[cfg(feature = "window")]
    pub fn screen<'a>(
        &'a self,
        reader: TextReader<'a>,
    ) -> sinopia_core::controls::ReaderScreen<'a> {
        self.screen_scaled(reader, 100)
    }

    #[cfg(feature = "window")]
    pub fn screen_scaled<'a>(
        &'a self,
        mut reader: TextReader<'a>,
        scale_percent: u16,
    ) -> sinopia_core::controls::ReaderScreen<'a> {
        let settings = self.prepare_scaled(&mut reader, scale_percent);
        sinopia_core::controls::ReaderScreen::with_typography_scaled(
            reader,
            self,
            settings,
            scale_percent,
        )
    }

    fn save(&self, dir: &Path, settings: TypeSettings) {
        let Some(font) = BUILTINS
            .get(settings.font)
            .map(|face| face.key)
            .or_else(|| self.font_file(settings.font)?.path.to_str())
        else {
            eprintln!("sinopia: cannot save font path");
            return;
        };
        if let Err(error) = save_settings(dir, settings.style, font) {
            eprintln!("sinopia: could not save typography: {error}");
        }
    }
}

impl TypeCatalog for Typography {
    fn font_count(&self) -> usize {
        BUILTINS.len() + self.fonts().count()
    }

    fn font_name(&self, index: usize) -> &str {
        if let Some(face) = BUILTINS.get(index) {
            return face.name;
        }
        self.font_file(index)
            .and_then(|file| file.path.file_stem())
            .and_then(|name| name.to_str())
            .unwrap_or("Custom")
    }

    fn font_bytes(&self, index: usize) -> Option<&[u8]> {
        if let Some(face) = BUILTINS.get(index) {
            return Some(face.bytes);
        }
        self.font_file(index)?.load().ok()
    }

    fn applied(&self, settings: TypeSettings) {
        self.global.set(settings);
        if let Some(dir) = &self.directory {
            self.save(dir, settings);
        }
    }

    fn applied_to(&self, book: BookId, settings: TypeSettings) {
        let Some(books) = &self.books else {
            return self.applied(settings);
        };
        books.applied.borrow_mut().insert(book, settings);
        if let Some(dir) = &self.directory {
            self.save(&book_dir(dir, book), settings);
        }
    }
}

#[cfg(all(test, feature = "window"))]
mod tests;
