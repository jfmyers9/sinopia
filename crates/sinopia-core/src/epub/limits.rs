//! Admission limits for EPUB discovery and reading.
use super::{EpubError, Result};
use alloc::string::String;

/// Byte limits count expanded input unless specified. Compressed entries
/// may use up to 9/8 of the corresponding per-entry limit.
#[derive(Clone, Copy, Debug)]
pub struct EpubLimits {
    /// Per XHTML document, including streamed reads.
    pub chapter_bytes: usize,
    /// Additional cap on expanded input for explicit whole-section requests.
    pub collected_chapter_bytes: usize,
    /// Per metadata entry, including optional navigation.
    pub metadata_bytes: usize,
    /// Combined metadata input, including the mimetype entry.
    pub total_metadata_bytes: usize,
    pub archive_entries: usize,
    /// Combined UTF-8 byte length of central-directory names.
    pub archive_name_bytes: usize,
    pub manifest_items: usize,
    /// Linear references, including repeats.
    pub spine_items: usize,
    /// Combined package strings, including IDs, references and resolved
    /// paths. Navigation has a separate allowance of the same size.
    pub metadata_string_bytes: usize,
}

impl EpubLimits {
    /// Conservative starting point for hosts with limited RAM. The host
    /// still budgets the framebuffer, cache, font and allocator separately.
    pub const fn embedded() -> Self {
        Self {
            chapter_bytes: 8 << 20,
            collected_chapter_bytes: 64 << 10,
            metadata_bytes: 256 << 10,
            total_metadata_bytes: 512 << 10,
            archive_entries: 2048,
            archive_name_bytes: 96 << 10,
            manifest_items: 2048,
            spine_items: 512,
            metadata_string_bytes: 128 << 10,
        }
    }
}

impl Default for EpubLimits {
    fn default() -> Self {
        Self {
            chapter_bytes: 8 << 20,
            collected_chapter_bytes: usize::MAX,
            metadata_bytes: 8 << 20,
            total_metadata_bytes: 32 << 20,
            archive_entries: 16384,
            archive_name_bytes: 2 << 20,
            manifest_items: 16384,
            spine_items: 4096,
            metadata_string_bytes: 16 << 20,
        }
    }
}

/// Charge each copy, including repeated references to a long path.
pub(super) struct Budget(pub usize);

impl Budget {
    pub fn charge(&mut self, bytes: usize) -> Result<()> {
        self.0 = self.0.checked_sub(bytes).ok_or(EpubError::Limit)?;
        Ok(())
    }

    pub fn append(&mut self, dest: &mut String, text: &str) -> Result<()> {
        self.charge(text.len())?;
        dest.try_reserve_exact(text.len())
            .map_err(|_| EpubError::Limit)?;
        dest.push_str(text);
        Ok(())
    }

    pub fn copy(&mut self, text: &str) -> Result<String> {
        let mut dest = String::new();
        self.append(&mut dest, text)?;
        Ok(dest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Publication,
        epub::{Epub, xml::Fragments},
    };
    use alloc::format;

    const SAMPLE: &[u8] = include_bytes!("../../tests/fixtures/the-tide-clock.epub");

    #[test]
    fn discovery_limits_are_inclusive_and_optional_navigation_can_be_skipped() {
        let archive = tinyzip::Archive::open(SAMPLE).unwrap();
        let mut buffer = [0; 2048];
        let name_bytes = archive
            .entries()
            .map(|e| e.unwrap().read_path(&mut buffer).unwrap().len())
            .sum();
        let size = |name: &str| archive.find_file(name).unwrap().uncompressed_size() as usize;
        let package_bytes = size("OPS/package/book.opf");
        let exact = EpubLimits {
            archive_entries: 7,
            archive_name_bytes: name_bytes,
            manifest_items: 4,
            spine_items: 3,
            metadata_bytes: package_bytes,
            total_metadata_bytes: size("mimetype") + size("META-INF/container.xml") + package_bytes,
            ..EpubLimits::embedded()
        };
        let book = Publication::with_limits(SAMPLE, exact).unwrap();
        let default = Publication::open(SAMPLE).unwrap();
        assert_eq!(book.book_id(), default.book_id());
        assert_eq!(book.spine()[0].title, "Chapter 1");
        assert_eq!(default.spine()[0].title, "The Harbour Bell");
        for limits in [
            EpubLimits {
                archive_entries: 6,
                ..exact
            },
            EpubLimits {
                archive_name_bytes: name_bytes - 1,
                ..exact
            },
            EpubLimits {
                manifest_items: 3,
                ..exact
            },
            EpubLimits {
                spine_items: 2,
                ..exact
            },
            EpubLimits {
                metadata_bytes: package_bytes - 1,
                ..exact
            },
            EpubLimits {
                total_metadata_bytes: exact.total_metadata_bytes - 1,
                ..exact
            },
            EpubLimits {
                metadata_string_bytes: 10,
                ..exact
            },
        ] {
            assert!(
                matches!(
                    Publication::with_limits(SAMPLE, limits),
                    Err(EpubError::Limit)
                ),
                "{limits:?}"
            );
        }
    }

    fn parse(xml: &str, limit: usize) -> Result<()> {
        let limits = EpubLimits {
            metadata_string_bytes: limit,
            ..EpubLimits::embedded()
        };
        Epub::empty().parse_package::<false>("deep/book.opf", limits, |visit| {
            let mut fragments = Fragments::default();
            for byte in xml.as_bytes() {
                fragments.feed(core::slice::from_ref(byte), false, &mut *visit)?;
            }
            fragments.feed(&[], true, visit)
        })?;
        Ok(())
    }

    #[test]
    fn string_budget_charges_expanded_paths_and_text_across_fragments() {
        let xml = format!(
            "<package><metadata><title>🌊</title></metadata>
            <manifest><item id='x' href='a' media-type='text/html'/></manifest>
            <spine>{}</spine></package>",
            "<itemref idref='x'/>".repeat(100)
        );
        let bytes = "🌊xa".len() + 100 * ("x".len() + "deep/a".len());
        assert_eq!(parse(&xml, bytes), Ok(()));
        assert_eq!(parse(&xml, bytes - 1), Err(EpubError::Limit));
        assert_eq!(
            parse(
                "<package><metadata><creator>abcdefgh</creator></metadata></package>",
                7
            ),
            Err(EpubError::Limit)
        );
        assert_eq!(
            parse(
                "<package><metadata><meta property='rendition:layout'>pre-paginated</meta></metadata></package>",
                100
            ),
            Err(EpubError::FixedLayout)
        );
    }
}
