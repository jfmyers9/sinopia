//! Shared rendering and platform contracts. No OS handles, threads or clocks.
#![no_std]

extern crate alloc;

mod cache;
mod calibration;
pub mod controls;
pub mod dictionary;
mod epub;
mod frame;
mod hyphenation;
#[cfg(feature = "sync")]
pub use epub::xpointer;
#[cfg(feature = "sync")]
pub mod location;
mod position;
pub mod selection;
/// How to indent EPUB prose when the stored pixel indent is zero.
/// A positive pixel indent always takes precedence.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum IndentMode {
    /// Honor the publisher's indent where specified.
    #[default]
    Publisher,
    /// Also indent ordinary paragraphs without a rule by one em.
    Auto,
    /// Use the reader's pixel choice, including a flush left edge.
    Fixed,
}

/// Optional refinements to the base text style, in panel pixels. Unset
/// margins inherit the style.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LayoutOptions {
    pub left: Option<u16>,
    pub right: Option<u16>,
    pub top: Option<u16>,
    pub bottom: Option<u16>,
    /// Extra pixels between paragraphs, beyond normal line spacing.
    pub paragraph_gap: u16,
    pub indent: u16,
    pub indent_mode: IndentMode,
    /// Ignore CSS block spacing and indentation. Structural breaks remain.
    pub ignore_publisher_spacing: bool,
    pub bold: bool,
    pub hyphenate: bool,
}

mod text;
pub mod toc;
pub mod touch;

pub use cache::{CacheKey, MAX_CACHE_RECORD, ReaderCache};
pub use calibration::Card;
#[cfg(feature = "illustrations")]
pub use epub::Figure;
pub use epub::{Chapter, Epub, EpubError, EpubLimits, Publication, Section, SpineItem};
#[cfg(feature = "references")]
pub use epub::{ContentsEntry, Reference, ReferenceKind, ReferencePreview};
pub use frame::{Frame, FrameError, PixelFormat};
pub use position::{BookId, ProgressStore, ReadingPosition};
pub use text::{
    FontFamily, Jump, ReadingProgress, Search, SearchError, SearchHit, TextError, TextReader,
    TextStyle,
};
/// Random-access book input. Byte slices already implement this contract.
pub use tinyzip::Reader as ReadAt;

/// Logical input after the platform has decoded buttons, keys or touch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Input {
    Previous,
    Next,
}

/// Platforms push input into a view and schedule rendering only on change.
pub trait View {
    /// True if the visible content changed.
    fn handle(&mut self, input: Input) -> bool;
    fn render(&self, frame: &mut Frame);

    fn chapter_title(&self) -> Option<&str> {
        None
    }

    /// One-based page for host UI, when the view is paginated.
    fn page_number(&self) -> Option<usize> {
        None
    }
}

/// A platform owns pixel conversion, transfer and physical refresh policy.
/// After return, the caller may immediately reuse the frame.
pub trait Display {
    type Error;
    fn present(&mut self, frame: &Frame) -> Result<(), Self::Error>;
    /// Optional standby image. The host retains the last acknowledged frame.
    fn suspend(&mut self, _cover: Option<&Frame>) -> Result<(), Self::Error> {
        Ok(())
    }

    /// A slow display may call `prepare` once while refreshing. Work must
    /// be safe to abandon on error. Only Ok acknowledges the frame.
    fn present_with_work(
        &mut self,
        frame: &Frame,
        _prepare: &mut dyn FnMut(),
    ) -> Result<(), Self::Error> {
        self.present(frame)
    }
}
