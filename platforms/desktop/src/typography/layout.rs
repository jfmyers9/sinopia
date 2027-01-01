//! Advanced records are independent of legacy --book-settings files. A book
//! override stores its basic Aa snapshot in the same atomic record so opting
//! in never changes the defaults or exposes a partially applied override.
use super::*;
use sinopia_core::LayoutOptions;

pub(super) const RECORD: &str = "layout-v1";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Layout {
    pub values: LayoutOptions,
    pub justified: bool,
}

impl Layout {
    pub fn scaled(self, scale: u16) -> LayoutOptions {
        let scale = if scale == 0 { 100 } else { u32::from(scale) };
        let px = |v: u16| u16::try_from((u32::from(v) * scale + 50) / 100).unwrap_or(u16::MAX);
        let v = self.values;
        LayoutOptions {
            left: v.left.map(px),
            right: v.right.map(px),
            top: v.top.map(px),
            bottom: v.bottom.map(px),
            paragraph_gap: px(v.paragraph_gap),
            indent: px(v.indent),
            ..v
        }
    }

    /// Merge individual command-line choices. An explicit common margin clears
    /// inherited individual sides before applying any explicit side flags.
    pub fn with_flags(mut self, flags: &Overrides) -> Self {
        let cli = flags.layout;
        let side = |value: Option<u16>, old| {
            if flags.margin.is_some() {
                value
            } else {
                value.or(old)
            }
        };
        let v = &mut self.values;
        v.left = side(cli.left, v.left);
        v.right = side(cli.right, v.right);
        v.top = side(cli.top, v.top);
        v.bottom = side(cli.bottom, v.bottom);
        if flags.paragraph_gap_set || cli.paragraph_gap != 0 {
            v.paragraph_gap = cli.paragraph_gap;
        }
        if flags.indent_set || cli.indent != 0 {
            v.indent = cli.indent;
        }
        v.bold |= cli.bold;
        v.hyphenate |= cli.hyphenate;
        self.justified |= flags.justify;
        self
    }

    pub fn save(self, dir: &Path, basic: Option<String>) -> io::Result<()> {
        let side = |v: Option<u16>| v.map_or_else(|| "-".to_owned(), |v| v.to_string());
        let v = self.values;
        let mut record = format!(
            "{} {} {} {} {} {} {} {} {}",
            side(v.left),
            side(v.right),
            side(v.top),
            side(v.bottom),
            v.paragraph_gap,
            v.indent,
            v.bold,
            v.hyphenate,
            self.justified
        );
        if let Some(basic) = basic {
            record.push('\n');
            record.push_str(&basic);
        }
        save_record(dir, RECORD, &record)
    }

    pub fn load(dir: &Path) -> Option<(Self, Option<(TextStyle, Face)>)> {
        let record = read_record(dir, RECORD)?;
        let (row, basic) = match record.split_once('\n') {
            Some((row, body)) => (row, Some(parse_settings(body)?)),
            None => (record.as_str(), None),
        };
        let side = |value: &str| {
            if value == "-" {
                Some(None)
            } else {
                value.parse().ok().map(Some)
            }
        };
        let mut fields = row.split_ascii_whitespace();
        let values = LayoutOptions {
            left: side(fields.next()?)?,
            right: side(fields.next()?)?,
            top: side(fields.next()?)?,
            bottom: side(fields.next()?)?,
            paragraph_gap: fields.next()?.parse().ok()?,
            indent: fields.next()?.parse().ok()?,
            bold: fields.next()?.parse().ok()?,
            hyphenate: fields.next()?.parse().ok()?,
            ..Default::default()
        };
        let justified = fields.next()?.parse().ok()?;
        fields
            .next()
            .is_none()
            .then_some((Self { values, justified }, basic))
    }
}

impl Typography {
    pub(super) fn advanced_for(&self, book: BookId) -> Layout {
        self.overrides
            .borrow()
            .get(&book)
            .copied()
            .unwrap_or_else(|| self.defaults.get())
    }

    pub(super) fn save_book(
        &self,
        book: BookId,
        layout: Layout,
        settings: TypeSettings,
    ) -> io::Result<()> {
        if let Some(dir) = &self.directory {
            let font = self
                .font_key(settings.font)
                .ok_or(io::ErrorKind::InvalidData)?;
            layout.save(
                &book_dir(dir, book),
                Some(settings_record(settings.style, font)),
            )?;
        }
        self.overrides.borrow_mut().insert(book, layout);
        self.books.applied.borrow_mut().insert(book, settings);
        Ok(())
    }

    pub(super) fn clear_book(&self, book: BookId) -> io::Result<()> {
        if let Some(dir) = &self.directory {
            match fs::remove_file(book_dir(dir, book).join(RECORD)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        self.overrides.borrow_mut().remove(&book);
        self.books.applied.borrow_mut().remove(&book);
        Ok(())
    }
}
