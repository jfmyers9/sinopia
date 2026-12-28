//! One explicit BookOrbit upload. A receipt covers exactly one book and
//! batch. Never use the watermark alone to discard unacknowledged time.
use super::*;
use serde::de::{SeqAccess, Visitor};

pub(super) const PATH: &str = "/plugin/page-stats";
pub const MAX_PAGE_EVENTS: usize = 128;

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PageEvent {
    pub page: u16,
    pub total_pages: u16,
    pub start_time: u32,
    pub duration_seconds: u16,
}

fn valid(events: &[PageEvent]) -> bool {
    (1..=MAX_PAGE_EVENTS).contains(&events.len())
        && events.iter().all(|e| {
            e.start_time != 0
                && e.duration_seconds != 0
                && e.total_pages != 0
                && e.page <= e.total_pages
        })
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Batch<'a, E> {
    device_id: &'a str,
    device_model: &'a str,
    plugin_version: &'a str,
    #[serde(borrow)]
    books: [Book<'a, E>; 1],
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Book<'a, E> {
    hash: &'a str,
    events: E,
}

// Reject an oversized event array before allocating an input-sized vector.
struct Checked;
impl<'de> Visitor<'de> for Checked {
    type Value = Self;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a bounded page event batch")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self, A::Error> {
        let mut count = 0;
        while let Some(event) = seq.next_element::<PageEvent>()? {
            count += 1;
            if count > MAX_PAGE_EVENTS || !valid(&[event]) {
                return Err(serde::de::Error::custom("invalid page event"));
            }
        }
        if count == 0 {
            return Err(serde::de::Error::custom("empty batch"));
        }
        Ok(self)
    }
}
impl<'de> Deserialize<'de> for Checked {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_seq(Checked)
    }
}

fn device_ok(id: &str, model: &str) -> bool {
    (1..=100).contains(&id.len())
        && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        && model.len() <= 100
        && valid_field(model)
}

/// Validate a history batch and return the fingerprint to match against the reviewed book.
pub fn page_stats_request(request: &Request) -> Option<&str> {
    let ((name, value), headers) = request.headers.split_last()?;
    if request.method != "POST"
        || name != "content-type"
        || value != "application/json"
        || service_route(&request.url, headers)? != (Service::BookOrbit, PATH)
        || request.body.len() > BODY_LIMIT
        || request.body.first() != Some(&b'{')
    {
        return None;
    }
    let batch: Batch<'_, Checked> = serde_json::from_slice(&request.body).ok()?;
    let hash = batch.books[0].hash;
    (digest(hash)
        && device_ok(batch.device_id, batch.device_model)
        && batch.plugin_version == env!("CARGO_PKG_VERSION"))
    .then_some(hash)
}

#[derive(Deserialize)]
struct Receipt<'a> {
    #[serde(borrow)]
    results: [ResultRow<'a>; 1],
    unmatched: [(); 0],
}

#[derive(Deserialize)]
struct Unmatched<'a> {
    results: [(); 0],
    #[serde(borrow)]
    unmatched: [&'a str; 1],
}

#[derive(Deserialize)]
struct ResultRow<'a> {
    hash: &'a str,
    accepted: u32,
    duplicates: u32,
    watermark: u32,
}

impl<S: Sender> Client<S> {
    pub fn upload_page_stats(
        &mut self,
        document: &Document,
        events: &[PageEvent],
    ) -> Result<(), Error> {
        let identity = &self.identity;
        if identity.service != Service::BookOrbit
            || !valid(events)
            || !device_ok(&identity.device_id, &identity.device)
        {
            return Err(Error::InvalidLocal);
        }
        let batch = Batch {
            device_id: &identity.device_id,
            device_model: &identity.device,
            plugin_version: env!("CARGO_PKG_VERSION"),
            books: [Book {
                hash: document.digest(),
                events,
            }],
        };
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(1024 + events.len() * 96)
            .map_err(|_| Error::TooLarge)?;
        serde_json::to_writer(&mut bytes, &batch).map_err(|_| Error::InvalidLocal)?;
        let body = self.request(PATH, Some(bytes))?;
        if let Ok(Unmatched {
            results: [],
            unmatched: [hash],
        }) = serde_json::from_slice(&body)
            && hash == document.digest()
        {
            return Err(Error::WrongDocument);
        }
        let Receipt {
            results: [row],
            unmatched: [],
        } = serde_json::from_slice(&body).map_err(|_| Error::InvalidResponse)?;
        if row.hash != document.digest() {
            return Err(Error::WrongDocument);
        }
        if row.accepted.checked_add(row.duplicates) != Some(events.len() as u32)
            || Some(row.watermark) != events.iter().map(|e| e.start_time).max()
        {
            return Err(Error::InvalidResponse);
        }
        Ok(())
    }
}
