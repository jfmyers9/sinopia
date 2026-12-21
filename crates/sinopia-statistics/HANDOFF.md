# Reading statistics

Run the [shared trace](tests/common/mod.rs) from the workspace root.

```sh
cargo run --locked -p sinopia-statistics --example replay
cargo test --locked -p sinopia-statistics --all-features
cargo check --locked -p sinopia-statistics --target thumbv7em-none-eabi
```

With the example’s 30-second idle cap the suspend checkpoint has 49 seconds.
Close brings the same session to 55 seconds and two turns. All time in this
trace is undated. The [example](examples/replay.rs) uses no UI or files.

## Desktop

Run the interactive reader with a private test directory. Press **S** to
see this book’s sessions, page turns, all-time active and undated time,
and the last seven days of reading.
Press **S**, **Enter** or **Escape** to return to the same passage.

`History::last_seven_days(today)` reads the existing session checkpoints.
The first row is today, followed by six earlier local dates. Missing days
show zero. The seven-day sum excludes undated time. Without a local date
the overlay keeps the all-time totals and marks today unavailable.
For durations of an hour or more the panel shows hours and minutes.
The window title includes full dates and durations down to seconds.

```sh
state=$(mktemp -d)
SINOPIA_STATISTICS_DIR="$state/statistics" SINOPIA_PROGRESS_DIR="$state/progress" SINOPIA_CACHE_DIR="" cargo run --locked -p sinopia -- --pixel-format mono1 platforms/desktop/tests/fixtures/the-tide-clock.epub
cargo test --locked -p sinopia --bin sinopia progress::
cargo test --locked -p sinopia --test statistics
```

By default, history lives under `statistics` in Sinopia’s local state
directory, independent of progress and the EPUB cache. Set
`SINOPIA_STATISTICS_DIR` to an empty string for memory only. An unavailable
directory or another writer for the same book leaves this opening in
memory. A later write failure is retried on the next cumulative checkpoint.
The summary flags unsaved data. Exports and calibration cards bypass the sink.

## Integration with B, A and E

- **Book switch.** Construct a fresh [ReadingView](../../platforms/desktop/src/progress.rs)
  with `progress::statistics::Statistics::local()` as the final argument.
  After restoring the passage and showing the book, send
  `view.lifecycle(Cause::Open)`. Forward occlusion, suspend and resume.
  Send `Cause::Close` before returning to the catalog or replacing a book,
  even with a menu open. Close flushes and releases the per-book lock.
  One sink consumes one opening. Repeated open and close deliveries are safe.
- **Dispatch.** Forward `WindowView::toggle_statistics` to the active
  reader for S. Check `statistics_title()` before the Aa title. Route
  Escape and Enter to the open summary before handling library navigation.
  `menu_open()` covers both Aa and statistics. The summary consumes page
  gestures and leaves the progress anchor alone.
- **Visibility.** Keep the existing hidden/visible pair around Aa and
  reflow. Covering the page for dictionary lookup must also pause timing.
  Combine any external overlay with window occlusion so the last cover
  disappearing produces one `Shown`. Redraw emits no event.
- **Accounting.** The [sink](../../platforms/desktop/src/progress/statistics.rs)
  caps inactivity at five minutes. A successful visible turn or return
  to visible reading renews that budget. Turns, hiding, suspend and close
  checkpoint the session. The summary includes the current checkpoint.
  Time uses monotonic milliseconds. Local calendar samples label intervals
  and split an ordinary midnight crossing. A missing date leaves time
  undated. Clock corrections never add elapsed time.

## Recovery

Each `<book>/<id>.session` holds one cumulative, checksummed record of at
most 4096 bytes. A save syncs a sibling temporary file and renames it into
place. Loading ignores temporary files and reserves ids of damaged records.
A restart retains the last saved totals and starts no timer. Use a new id
for a fresh open. To replay an existing trace, reuse its id from the start
and send the same ordered events. Older revisions and retries cannot add a
second session or replace a closed one. The store keeps no event log.
Loading a book reads its session history into memory.
