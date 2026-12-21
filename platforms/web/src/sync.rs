//! Web host bridge for the KOReader wire identity and portable EPUB review.
//! Do not copy the entire archive for a digest or a pointer conversion.
use crate::EpubBook;
use sinopia_core::{ReadAt, ReadingPosition, location, xpointer};
use sinopia_reader::sync::{Decision, Evidence, Relation, Remote, Review};
use sinopia_storage::{MemoryReader, record};
use std::rc::Rc;
use wasm_bindgen::prelude::*;

pub(super) struct Archive(pub Rc<MemoryReader>);

impl ReadAt for Archive {
    type Error = &'static str;
    fn size(&self) -> Result<u64, Self::Error> {
        self.0.size()
    }
    fn read_exact_at(&self, at: u64, buf: &mut [u8]) -> Result<(), Self::Error> {
        self.0.read_exact_at(at, buf)
    }
}

/// KOReader sends this reusable secret only in X-Auth-Key.
#[wasm_bindgen]
pub fn sync_key(password: &str) -> String {
    format!("{:x}", md5::compute(password))
}

#[wasm_bindgen]
pub struct SyncReview {
    local: ReadingPosition,
    target: Option<ReadingPosition>,
    present: bool,
    approximate: bool,
    excerpt: Option<String>,
    fraction: Option<f64>,
    outgoing: Option<String>,
}

#[wasm_bindgen]
impl EpubBook {
    /// KOReader partial MD5. At most twelve 1 KiB samples, stopping on
    /// the first short read, matching kosync::Document::fingerprint.
    #[wasm_bindgen(getter)]
    pub fn sync_document(&self) -> String {
        let bytes = &self.archive.0;
        let mut digest = md5::Context::new();
        for offset in std::iter::once(0).chain((0..=10).map(|i| 1024_usize << (2 * i))) {
            let Some(tail) = bytes.get(offset..) else {
                break;
            };
            digest.consume(&tail[..tail.len().min(1024)]);
            if tail.len() < 1024 {
                break;
            }
        }
        format!("{:x}", digest.finalize())
    }

    /// Only the empty server object has no percentage. A failed mapping
    /// never changes an existing remote record into an empty one.
    pub fn sync_review(
        &self,
        anchor: &str,
        progress: Option<String>,
        percentage: Option<f64>,
    ) -> Option<SyncReview> {
        let local = record::decode(anchor)?;
        if record::encode(local) != anchor || local.chapter? as usize >= self.book.spine().len() {
            return None;
        }
        if percentage.is_some_and(|f| !(0.0..=1.0).contains(&f))
            || (progress.is_some() && percentage.is_none())
        {
            return None;
        }
        let bytes = &self.archive.0;
        let exact = progress
            .as_deref()
            .and_then(|p| xpointer::resolve(bytes, p));
        let target = exact.or_else(|| location::approximate(&self.book, percentage?));
        let excerpt = target.and_then(|at| location::excerpt(&self.book, at, 160));
        let fraction = location::fraction(&self.book, local).filter(|n| (0.0..=1.0).contains(n));
        let outgoing = xpointer::encode(bytes, local)
            .filter(|pointer| xpointer::resolve(bytes, pointer) == Some(local));
        Some(SyncReview {
            local,
            target: target.filter(|_| excerpt.is_some()),
            present: percentage.is_some(),
            approximate: exact.is_none() && target.is_some(),
            excerpt,
            fraction,
            outgoing,
        })
    }
}

impl SyncReview {
    fn review(&self) -> Review<'_> {
        let remote = match self.target {
            Some(position) => Remote::Mapped {
                position,
                modified: None,
                evidence: if self.approximate {
                    Evidence::Approximate
                } else {
                    Evidence::EpubDerived
                },
            },
            None if self.present => Remote::Unmapped,
            None => Remote::Empty,
        };
        Review {
            position: self.local,
            modified: 0, // This host never chooses a winner by timestamp.
            remote,
            outgoing: if self.approximate || self.fraction.is_none() {
                None
            } else {
                self.outgoing.as_deref()
            },
        }
    }
}

#[wasm_bindgen]
impl SyncReview {
    #[wasm_bindgen(getter)]
    pub fn same(&self) -> bool {
        self.review().relation() == Relation::Same
    }

    #[wasm_bindgen(getter)]
    pub fn approximate(&self) -> bool {
        self.approximate
    }

    #[wasm_bindgen(getter)]
    pub fn excerpt(&self) -> Option<String> {
        self.excerpt.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn target(&self) -> Option<Vec<u32>> {
        let pos = self.target?;
        Some(vec![pos.chapter?, u32::try_from(pos.byte_offset).ok()?])
    }

    #[wasm_bindgen(getter)]
    pub fn fraction(&self) -> Option<f64> {
        self.fraction
    }

    #[wasm_bindgen(getter)]
    pub fn outgoing(&self) -> Option<String> {
        let review = self.review();
        if matches!(review.relation(), Relation::Same | Relation::Unmapped) {
            return None;
        }
        review.outgoing.map(String::from)
    }

    /// Host checks source identity and the saved local record separately.
    /// Compare the complete wire response again, including its revision.
    pub fn confirm(&self, push: bool, anchor: &str, before: &str, fresh: &str) -> bool {
        let decision = if push {
            Decision::PushLocal
        } else {
            Decision::UseRemote
        };
        self.review()
            .decide(decision, record::encode(self.local).as_str(), anchor)
            .is_ok_and(|pending| pending.is_some_and(|p| p.confirm(before, fresh).is_ok()))
    }
}
