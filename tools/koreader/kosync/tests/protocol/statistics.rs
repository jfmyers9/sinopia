//! Only the two acknowledged page turns should earn reading statistics.
use super::super::library::{Mark, toggle_mark};
use super::{
    Device, Fake, FileHost, FileProgressStore, Host, PROFILE, REMOTE, Step, TARGET, book_id,
    record, simulated_capture,
};
use sinopia_core::{ProgressStore, Publication, ReadingPosition};
use sinopia_device::overview::OverviewScan;
use sinopia_kosync::{Error, RestoreError, Service, whole_book_fraction};
use sinopia_storage::library::{
    EpubShelf,
    marks::{self, Marks},
};
use std::{fs, io, path::Path};

// Each Step::Next recreates the host and ends its session. Check those
// counts explicitly and retain the measured time rather than assuming a
// duration for a simulated turn. Drop the scanner before the next action.
#[derive(Debug, PartialEq)]
struct Saved {
    turns: u64,
    active_ms: u64,
    primary: Option<Vec<u8>>,
    backup: Option<Vec<u8>>,
}

impl Saved {
    fn read(device: &Device, turns: u64) -> Self {
        let mut scan = OverviewScan::open(&device.state).unwrap();
        while !scan.advance(1).unwrap() {}
        assert_eq!(scan.skipped(), 0);
        let summary = scan.overview();
        assert_eq!(summary.books, u64::from(turns != 0));
        assert_eq!(summary.last_seven_days(), None);
        let totals = &summary.totals;
        assert_eq!(totals.sessions, turns);
        assert_eq!(totals.turns, turns);
        assert_eq!(totals.active_ms, totals.undated_ms);
        assert_eq!(totals.today_ms, None);

        let path = device
            .state
            .join("statistics")
            .join(format!("{}.txt", book_id()));
        let read = |p: &Path| p.try_exists().unwrap().then(|| fs::read(p).unwrap());
        assert!(!path.with_extension("new").try_exists().unwrap());
        let primary = read(&path);
        assert_eq!(primary.is_some(), turns != 0);
        Self {
            turns,
            active_ms: totals.active_ms,
            primary,
            backup: read(&path.with_extension("bak")),
        }
    }

    fn unchanged(&self, device: &Device, position: ReadingPosition) {
        device.check_saved(position);
        assert_eq!(Self::read(device, self.turns), *self);
    }
}

fn trace<P: ProgressStore<Error = io::Error>>(device: &Device, service: Service, mut store: P) {
    let (mut local, map) = simulated_capture();
    let bytes = fs::read(device.root.join("Books/clock.epub")).unwrap();
    let book = Publication::open(bytes.as_slice()).unwrap();
    let id = book.book_id();
    store.save(id, local.position).unwrap();
    let mut shelf = EpubShelf::open(&device.root.join("Books"), None).unwrap();
    assert_eq!(shelf.selected().unwrap().id, Some(id));

    let empty = Saved::read(device, 0);
    assert_eq!(empty.active_ms, 0);
    assert!(empty.backup.is_none());
    toggle_mark(&device.state, &mut shelf, Mark::Favourite);
    empty.unchanged(device, local.position);
    let mut fake = Fake::default();
    let mut client = fake.client(service, (0..6).map(|_| record(REMOTE, 110)));
    let pending = client.pull(&local, &map).unwrap();
    empty.unchanged(device, local.position);

    // Keep the pending snapshot deliberately stale. The on-disk turn alone
    // must prevent the queued restore from overwriting new progress.
    let first = device.run(Step::Next, PROFILE.font_size);
    assert_ne!(first, local.position);
    let after_turn = Saved::read(device, 1);
    assert!(matches!(
        pending.apply_remote(&local, id, &bytes, &mut store),
        Err(RestoreError::Review(Error::Changed))
    ));
    after_turn.unchanged(device, first);

    local.position = first;
    local.whole_book_fraction = whole_book_fraction(&book, first).unwrap();
    local.modified += 1;
    let mut accept = |store: &mut P| {
        assert_eq!(book.saved_position(store).unwrap(), Some(local.position));
        let preview = client.pull(&local, &map).unwrap();
        assert_eq!(preview.incoming().unwrap().position, TARGET);
        let undo = preview
            .apply_remote(&local, id, &bytes, store)
            .unwrap()
            .unwrap();
        after_turn.unchanged(device, TARGET);
        undo
    };
    let undo = accept(&mut store);
    toggle_mark(&device.state, &mut shelf, Mark::Finished);
    assert_eq!(
        marks::load(&device.state, id).unwrap(),
        Marks {
            favourite: true,
            finished: true
        }
    );
    after_turn.unchanged(device, TARGET);

    // Read back the reviewed anchor without starting a visible reading session.
    let restored = book.saved_position(&mut store).unwrap().unwrap();
    assert_eq!(restored, TARGET);
    undo.undo(restored, &bytes, &mut store).unwrap();
    after_turn.unchanged(device, first);
    toggle_mark(&device.state, &mut shelf, Mark::Favourite);
    after_turn.unchanged(device, first);
    toggle_mark(&device.state, &mut shelf, Mark::Finished);
    assert_eq!(marks::load(&device.state, id).unwrap(), Marks::default());
    after_turn.unchanged(device, first);

    let undo = accept(&mut store);
    let second = device.run(Step::Next, PROFILE.font_size);
    assert_ne!(second, TARGET);
    let after_second = Saved::read(device, 2);
    assert!(after_second.active_ms >= after_turn.active_ms);
    assert!(matches!(
        undo.undo(TARGET, &bytes, &mut store),
        Err(RestoreError::Review(Error::Changed))
    ));
    after_second.unchanged(device, second);
    assert_eq!(fake.methods(), ["GET"; 6]);
}

#[test]
fn kindle_counts_only_visible_turns_during_reviews_and_shelf_changes() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let device = Device::new(Host::Kindle, "statistics");
        trace(&device, service, FileHost::new(&device.state));
    }
}

#[test]
fn waveshare_counts_only_visible_turns_during_reviews_and_shelf_changes() {
    for service in [Service::KoSync, Service::BookOrbit] {
        let device = Device::new(Host::Waveshare, "statistics");
        trace(&device, service, FileProgressStore::on_fat(&device.state));
    }
}
