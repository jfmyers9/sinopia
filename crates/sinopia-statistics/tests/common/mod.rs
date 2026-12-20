use sinopia_core::{Publication, ReadingPosition};
use sinopia_statistics::{Cause, Event};

pub const IDLE_MS: u64 = 30_000;

#[derive(Default)]
struct FakeClock(u64);

impl FakeClock {
    fn advance(&mut self, seconds: u64) -> u64 {
        self.0 += seconds * 1000;
        self.0
    }
}

/// Shared A/D trace. The first column is the delay since the preceding event.
pub fn trace() -> impl Iterator<Item = Event> {
    use Cause::*;
    let sample = include_bytes!("../../../sinopia-core/tests/fixtures/the-tide-clock.epub");
    let book = Publication::open(&sample[..]).unwrap().book_id();
    let mut clock = FakeClock::default();
    [
        (0, Open, 0, 0),
        (10, Turn, 0, 100),
        (5, Hidden, 0, 100),
        (20, Reflow, 0, 100),
        (40, Shown, 0, 100),
        (8, FailedTurn, 0, 100),
        (7, Jump, 1, 0),
        (120, Turn, 0, 100), // Previous after a long idle
        (4, Suspend, 0, 100),
        (3600, Resume, 0, 100),
        (6, Close, 0, 100),
    ]
    .into_iter()
    .map(move |(delay, cause, chapter, byte_offset)| Event {
        book,
        position: ReadingPosition {
            chapter: Some(chapter),
            byte_offset,
        },
        elapsed_ms: clock.advance(delay),
        day: None,
        cause,
    })
}
