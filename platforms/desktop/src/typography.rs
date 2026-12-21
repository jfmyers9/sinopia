//! Desktop font ownership and global reading preferences. Keep one Typography
//! alive across book opens. Readers borrow its font bytes, never a file handle.
use crate::{DEFAULT_FONT, Result};
use sinopia_core::{
    Frame, TextReader, TextStyle,
    controls::{TypeCatalog, TypeSettings},
};
use std::{
    cell::{Cell, OnceCell},
    env,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const FILE: &str = "typography-v1";
const MAX_SETTINGS: usize = 8192;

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
    pub font: Option<PathBuf>,
    pub size: Option<u16>,
    pub margin: Option<u16>,
    pub line_gap: Option<u16>,
}

impl Overrides {
    pub fn any(&self) -> bool {
        self.font.is_some()
            || self.size.is_some()
            || self.margin.is_some()
            || self.line_gap.is_some()
    }

    fn style(&self, default_size: u16, saved: Option<TextStyle>) -> TextStyle {
        let base = saved.unwrap_or_else(|| TextStyle::new(self.size.unwrap_or(default_size)));
        TextStyle {
            font_size: self.size.unwrap_or(base.font_size),
            margin: self.margin.unwrap_or(base.margin),
            line_gap: self.line_gap.unwrap_or(base.line_gap),
        }
    }
}

// One line of decimal pixel values followed by an optional absolute font path.
// The path is the entire remainder, including any spaces or newlines.
fn read_settings(dir: &Path) -> Option<(TextStyle, Option<PathBuf>)> {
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
    Some((style, Path::new(font).is_absolute().then(|| font.into())))
}

fn save_settings(dir: &Path, style: TextStyle, font: Option<&Path>) -> io::Result<()> {
    let path = font
        .unwrap_or(Path::new(""))
        .to_str()
        .ok_or(io::ErrorKind::InvalidInput)?;
    let record = format!(
        "{} {} {}\n{path}",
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

pub struct Typography {
    directory: Option<PathBuf>,
    // The bundled font always has index zero. Files start at one.
    files: Vec<FontFile>,
    current: Cell<TypeSettings>,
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
        let saved_font = saved_font.flatten().filter(|path| path.is_file());
        let explicit = options.font.as_ref().map(std::path::absolute).transpose()?;
        paths.extend(saved_font.iter().cloned());
        paths.extend(explicit.iter().cloned());
        paths.sort();
        paths.dedup();

        let selected = explicit.as_ref().or(saved_font.as_ref());
        let files: Vec<_> = paths
            .into_iter()
            .map(|path| FontFile {
                path,
                bytes: OnceCell::new(),
            })
            .collect();
        // Validate with the selected face. A layout from a larger profile
        // must not prevent opening the book, even after a font disappears.
        let resolve = |bytes: &[u8]| -> Result<TextStyle> {
            let style = options.style(default_size, saved_style);
            match TextReader::new("", bytes, frame, style) {
                Ok(_) => Ok(style),
                Err(sinopia_core::TextError::PageTooSmall) if saved_style.is_some() => {
                    let fallback = options.style(default_size, None);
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
                        font: index + 1,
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
                font: 0,
                style: resolve(DEFAULT_FONT)?,
            },
        };
        Ok(Self {
            directory,
            files,
            current: Cell::new(current),
        })
    }

    pub fn layout(&self) -> (&[u8], TextStyle) {
        let current = self.current.get();
        // Both startup and Apply load and validate before committing a font.
        (
            self.font_bytes(current.font)
                .expect("active font is loaded"),
            current.style,
        )
    }

    #[cfg(feature = "window")]
    pub fn screen<'a>(
        &'a self,
        reader: TextReader<'a>,
    ) -> sinopia_core::controls::ReaderScreen<'a> {
        sinopia_core::controls::ReaderScreen::with_typography(reader, self, self.current.get())
    }
}

impl TypeCatalog for Typography {
    fn font_count(&self) -> usize {
        self.files.len() + 1
    }

    fn font_name(&self, index: usize) -> &str {
        if index == 0 {
            return "Liberation Serif";
        }
        self.files[index - 1]
            .path
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("Custom")
    }

    fn font_bytes(&self, index: usize) -> Option<&[u8]> {
        if index == 0 {
            return Some(DEFAULT_FONT);
        }
        self.files.get(index - 1)?.load().ok()
    }

    fn applied(&self, settings: TypeSettings) {
        self.current.set(settings);
        let font = settings
            .font
            .checked_sub(1)
            .map(|i| self.files[i].path.as_path());
        if let Some(dir) = &self.directory
            && let Err(error) = save_settings(dir, settings.style, font)
        {
            eprintln!("sinopia: could not save typography: {error}");
        }
    }
}

#[cfg(all(test, feature = "window"))]
mod tests;
