# Reading statistics handoff to A

Run the [shared trace](tests/common/mod.rs) from the workspace root.

```sh
cargo run --locked -p sinopia-statistics --example replay
cargo test --locked -p sinopia-statistics --all-features
cargo check --locked -p sinopia-statistics --target thumbv7em-none-eabi
```

With the example’s 30-second idle cap the suspend checkpoint has 49 seconds.
Close brings the same session to 55 seconds and two turns. All time in this
trace is undated. The [example](examples/replay.rs) uses no UI or files.

## Desktop wiring

1. Enable the crate’s `filesystem` feature. Give `FileStore::new` a dedicated
   statistics directory under local state, alongside progress. Call
   `load(book)` once for the book and report any skipped records. Keep one
   writer per book. On load error, continue reading without durable statistics.
2. After restoring the passage, start a visible session with
   `Session::start(history.next_id()?, open, idle_ms)`. Keep one monotonic
   origin for that opening. Send `Event` with the current `BookId`, resulting
   `ReadingPosition`, elapsed milliseconds, local day if known, and cause.
3. Emit `Turn` only for deliberate Next/Previous returning `Ok(true)`.
   A failed attempt may emit `FailedTurn`. Use `Jump` for remote navigation,
   `Reflow` for layout, `Hidden`/`Shown` around menus or loss of visibility,
   and `Suspend`/`Resume` for sleep. Emit nothing on redraw. Only a changed
   visible turn or returning to visible reading renews the idle cap.
4. On `Update::Flush` from suspend or close, insert `session.record()` into
   history and call `store.save(session.record())`. Keep reading on errors
   and retry the cumulative record. Extra checkpoints, e.g. after turns,
   bound loss on a crash. Close before switching books.
5. Query `history.totals(today)` per book. Dates are local days since
   1970-01-01, effective from each event forward. Use `None` without a clock.
   Send `Clock` at local midnight or when the date becomes known to split
   intervals accurately. Calendar changes never affect elapsed time.

## Recovery

Each `<book>/<id>.session` holds one cumulative, checksummed record of at
most 4096 bytes. A save syncs a sibling temporary file and renames it into
place. Loading ignores temporary files and reserves ids of damaged records.
A restart retains the last saved totals and starts no timer. Use a new id
for a fresh open. To replay an existing trace, reuse its id from the start
and send the same ordered events. Older revisions and retries cannot add a
second session or replace a closed one. The store keeps no event log.
Loading a book reads its session history into memory.
