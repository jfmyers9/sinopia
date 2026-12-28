# Offline KOSync protocol handoff

This Rust crate runs on a host. It has its own manifest and lockfile and
does not add dependencies to the portable reader, UI, firmware or the existing
Python probe. Hosts supply the transport and the optional progress store.
`Client::loopback` constructs only literal IPv4 loopback URLs. All examples
and tests use synthetic credentials and in-memory senders.

For normal [BookOrbit reading](../../../docs/sync.md), use
`Client::pull_epub` with the current EPUB. Supported text positions work
in both directions without a TSV. The demo below uses synthetic mappings
to exercise the separate manual review path.

## Reproduce

Use the repository toolchain and Python 3.10+ for the ZIP fixture test.
With an empty crate cache, first run `cargo fetch --locked` in this directory.

```sh
cd tools/koreader/kosync
cargo test --locked --offline
cargo clippy --locked --offline --all-targets -- -D warnings
cargo fmt --check
cargo run --locked --offline --example review -- keep
cargo run --locked --offline --example review -- use
cargo run --locked --offline --example review -- push
```

Each demo starts with the same conflict. Remote points to “sea went missing”
and local points to “need the other key.” Keeping local sends no PUT.
Using remote returns a review warning because the mapping is synthetic.
Pushing sends a second GET, then one PUT to the in-memory BookOrbit fixture.
A final pull shows the same position. No invocation persists any state.

## Read-only KOSync and BookOrbit checks

On explicit request, call
`sinopia_kosync::compare_service_at_cancellable(sender, &mut file, displayed, service, username, password, cancelled)`.
Supply the acknowledged position and a stable, seekable EPUB. The check
restores the cursor on return and takes no progress store. Existing
`compare_at_cancellable` and `compare_at` callers retain BookOrbit.
`compare_at` disables local polling.

The sender receives one empty-body GET at the literal placeholder
`http://127.0.0.1:1`. Each provider requires its own path and Accept value.

| Service | Path | Accept |
| --- | --- | --- |
| `Service::KoSync` | `/syncs/progress/<digest>` | `application/vnd.koreader.v1+json` |
| `Service::BookOrbit` | `/api/v1/koreader/syncs/progress/<digest>` | `application/json` |

Before connecting, require `progress_request(&request)` to return
`Some((selected_service, digest))` with the service equal to the user's
selection. Reject mismatches without retrying another profile. The helper
borrows the digest and checks the raw URL and exactly three ordered headers
(`accept`, `x-auth-user`, `x-auth-key`). The username must be nonblank, at most
256 UTF-8 bytes and free of control characters. The digest and key must
each be 32 lowercase hex digits. This checks their format only.
Rebuild the route on the configured trusted HTTPS origin, preserving
the corresponding media type and credentials. Never log credentials or
follow redirects. The sender owns timeouts, cancellation, response limits
and connection teardown.

- `Comparison::Missing` means the service returned an empty object.
- `Unmapped` means the record lacks a unique supported text XPointer.
- `Same`, `Ahead` and `Behind` compare the remote position to the displayed
  linear chapter and normalized UTF-8 byte, ignoring percentages and times.
- Authentication, transport, malformed replies and mismatched document
  IDs remain errors. No result authorizes a write.

The synchronous check uses 512-byte reads, embedded limits and zero
chapter collection. Before the GET and after a successful reply it validates
the displayed passage through the end of its chapter and samples up to
12 KiB for the digest per pass. Both the local book ID and the sampled
digest must agree across an interactive approval wait, even for an empty
reply. Exact lookup then reads package metadata and the remote chapter.
These checks see changes through the supplied handle. The host must still
discard results after a reader switch or path replacement that leaves
the open handle pointing at the original file.
Each chapter is limited to 8 MiB expanded. Pass a `Fn() -> bool` that
returns true to cancel. The check remembers cancellation through cleanup
and returns `Error::Transport(TransportError::Cancelled)`. It polls before
each bounded storage read, immediately before and after the sender call
and during XPointer resolution. Share a cancellation flag with the sender
to stop blocked network I/O. A pending file read must return before the
next poll.

Run `cargo test --locked --offline --test protocol -- compare:: x4::enrollment seekable::large_file --nocapture`.
The [approval tests](tests/protocol/seekable/x4/enrollment.rs) use scripted
pending steps, the real request builder and a disposable X4 FAT save.
They cover both providers, cancellation, expiry, credentials, changed files
and exact word ordering on one page. No real enrollment or network is involved.
The [comparison tests](tests/protocol/compare.rs) replay recorded crengine
positions through a synthetic sender. The large fixture below also checks
that the comparison stays under 192 KiB of additional Rust heap.

## Exact manual transfer for X4

The [manual API](src/manual.rs) is separate from the read-only check.
Only the [host fixture](tests/protocol/seekable/manual.rs) exercises this
transfer here. It installs no UI, transport or device writer.

1. On explicit request supply a configured `Client<S>`, an immutable
   `sinopia_core::ReadAt` and `manual::Anchor { book, position, modified }`
   from the acknowledged page. Use zero for an unknown event time.
   `client.manual_at(&source, anchor, cancelled)` checks the book and
   derives an exact local round trip before one GET. It rejects unsupported
   or ambiguous remote records. Show `review.local()` and `review.remote()`.
   Default to keeping local by dropping the review.
2. After separate user confirmation, reopen the file and consume the review
   with `review.confirm(choice, &source, current, cancelled)`. The `current`
   callback must reread the acknowledged anchor and return `None` on
   failure or replacement. Serialize changes during each call. Confirmation
   rechecks the local and remote passages, book ID, sampled digest, local
   fraction and complete parsed GET record. A same-position review is a no-op.
3. `Confirmation::Restore` yields a `RestoreCandidate` only. The host still
   owns rechecking the live page, presenting the target and verifying the
   persisted anchor after acknowledgement. No local progress is written here.
4. `Confirmation::Publish` uses the reading event time for BookOrbit.
   An undated save requires a distinct `SetBookOrbitNow(unix_seconds)`
   action with trusted time. A single PUT must receive a valid receipt.
   For `Published`, a final GET must match the document, exact outbound
   pointer, device ID and receipt timestamp. BookOrbit may instead yield
   `Unchanged` after a PUT when its first save is attributed to
   `web` / `bookorbit-web` or its own device timestamp was clamped down.
   This requires the exact document and pointer, the submitted time echoed
   by PUT, a GET time within 120 seconds and a matching rounded fraction
   (tolerance 0.000051). Report only that the positions agree.
   `TransferError::Rejected` precedes PUT.
   `Unverified` means the server may have accepted the change. Never replay
   it automatically. A fresh manual review can detect an already applied
   upload. No service guarantees atomicity between GET and PUT.

Use `client.manual_at_detailed(&source, anchor, cancelled)` for a
reason to show when an exact review cannot start. Existing `manual_at`
callers continue to receive `Error::ReviewOnly` for mapping failures.

| Result | Meaning |
| --- | --- |
| `ReviewError::LocalUnmapped` | The displayed position failed its round trip. No GET was sent. |
| `ReviewError::MissingPointer` | A record exists with absent, null or blank progress. |
| `ReviewError::RemoteUnmapped` | The pointer failed to identify one supported passage. |
| `ReviewError::Other(error)` | The original error, including cancellation, storage or protocol failure. |
| Successful review with `Comparison::Missing` after detaching | An empty JSON object. An explicit first upload may be offered. |

Each error ends review without a transfer. Log only a fixed reason code.
The [repeat check](tests/protocol/seekable/manual/memory.rs) measures three
identical read-only checks per case on the same EPUB with a synthetic sender.

For separate jobs, wrap a dedicated file in
`sinopia_kosync::FileSource(RefCell::new(file))`. Reads move its cursor.
Call `let pending = review.detach();` to release the borrow before dropping
the first client and file. `pending.comparison()` orders exact positions by
linear chapter and normalized byte offset. An empty server gives `Missing`.
An unmapped record fails review before detachment.

Reopen the EPUB, reconnect and call
`pending.confirm(&mut client, choice, &source, current, cancelled)`.
This consumes the noncloneable review, including on errors. It checks the
service, loopback base, username, device name and ID before I/O. The review
holds no authentication key. The host must keep the same immutable settings,
including credentials and real HTTPS destination, and discard the review on
edits. The placeholder alone cannot identify a remote server.

For a confirmed upload, match `progress_put(&request)` against the selected
service and document. The route ends at `/syncs/progress` with no digest
suffix. Use the GET profile prefix and ordered headers above plus a fourth
`content-type: application/json` header. The recognizer checks a JSON object
of at most 4 KiB, a lowercase digest, a fully indexed EPUB text pointer
(up to 1 KiB), a fraction in [0, 1] and nonblank device fields. BookOrbit
requires a positive integer timestamp. Stock KOSync omits it. This check
validates request shape only. Only a confirmed review can authorize a PUT.

Both phases use embedded limits and no chapter collection. Each makes one
streaming fraction pass over the linear spine plus selected chapter passes
for XPointer mapping and excerpts. Cancellation is polled at sector reads,
during XPointer decoding and around requests. Share the signal with the
sender for in-flight cancellation. The large fixture below also checks
the full publication path against the 192 KiB host heap threshold.

```sh
cargo test --locked --offline --test protocol -- seekable::manual seekable::large_file --nocapture
```

### Memory during confirmation

The [heap regression](tests/protocol/seekable/manual/memory.rs) uses The
Tide Clock and a scripted BookOrbit peer. The detached review retains the
complete parsed remote record for equality checks. The encoder's spare
pointer capacity is released. Confirmation checks the freshly derived
passages and drops them before the second GET. Once the entire remote
record matches, only the local upload fields and approved pointer are
needed for PUT and read-back.

| Live Rust heap on the host | Before (`b0b299b`) | After |
| --- | ---: | ---: |
| Detached review | 1,500 B | 491 B |
| Confirmation peak including EPUB scan | 58,298 B | 57,049 B |
| Fresh GET at sender entry | 3,494 B | 891 B |
| PUT at sender entry | 4,716 B | 758 B |
| Verification GET at sender entry | 3,587 B | 500 B |

The complete confirmation used 749 allocations, down from 770. Separate
runs briefly allocate 128 KiB at one sender entry so the allocator's peak
captures that request. The table subtracts those 128 KiB. Counts cover
the calling thread, including client creation and synthetic replies.
They exclude fixture setup, stack, allocator overhead, TLS, native tunnel
and device memory. These are fixture measurements. Longer remote fields
increase retained bytes up to the response limit. The test checks zero net
allocations after success, cancellation, timeout and a stale record.

## Seekable SD review

Enable the core `sync` feature. Borrow an immutable `sinopia_core::ReadAt`
and supply a cancellation check that stays true once triggered. The same
source can be reused without changing a cursor.

```rust
let limits = sinopia_core::EpubLimits::embedded();
let cancelled = || false; // Replace with the host cancellation flag.
let path = xpointer::encode_at(&source, position, limits, cancelled)?;
if let Some(path) = path {
    assert_eq!(xpointer::resolve_at(&source, &path, limits, cancelled)?, Some(position));
}
```

Both functions return `Result<Option<_>, EpubError>`. An unrepresentable
anchor or unsupported path returns `Ok(None)`. Propagate errors, including
cancelled reads. Never substitute a percentage after a failed read. The
wrapper `xpointer::bounded(&source, &cancelled)` also fits
`Publication::with_limits` for computing `location::fraction` and the
streaming book ID. These core helpers work with `no_std` plus `alloc`.

For an explicit host review, build `Local` from
`Document::fingerprint_at(&source, cancelled)?`, the saved position, the
fraction above and its actual modification time. Then use
`client.pull_epub_at(&local, &source, limits, cancelled)?`. This reads the
whole linear spine in windows to verify the fraction. An unresolved
pointer can require two more passes for an approximate preview. Each
XPointer conversion reads metadata and one selected chapter. No whole
EPUB or chapter buffer is required. Recheck the reader snapshot before
any change, serialize writers and keep storage immutable during each call.

- Keep local by dropping the preview. Send an exact position only through
  the existing explicit decision and freshness checks.
- After confirmation, call
  `preview.apply_remote_at(&current, book_id, &source, limits, cancelled, &mut store)`.
  A percentage estimate carries no XPointer and cannot authorize a PUT. Reopen at the saved position.
- For an issued undo token use
  `undo.undo_at(live_position, &source, limits, cancelled, &mut store)`.
  Both operations recheck document, book and saved position. The
  optional TSV importer supports the same seekable source. Exact raw
  prefix validation collects one mapped chapter at a time under the
  supplied collection limit. Exceeding the limit rejects the map.

Reads are capped at 512 bytes. Conversion also polls before each 4 KiB of
expanded chapter data, including when DEFLATE needs no further input.
Location scans poll through storage reads. The host must cancel its own
transport. This host client uses `std` and a supplied sender. It does not
install networking in firmware or initiate requests on ordinary opens.

Run `cargo test --locked --offline --test protocol seekable -- --nocapture`
in this directory. The file-backed test replays the [recorded crengine
paths](../interop/crengine.tsv) across both DOM versions and rejects
non-linear Contents. The constrained fixture has 1,250,000 bytes of
repeated prose plus markup and an unrelated 4 MiB ZIP member. It disables
chapter collection, limits additional Rust heap to 128 KiB for conversion
and 192 KiB for a scripted review, and checks cancellation during inflation.
The host measurement excludes fixture generation, existing inputs, stack,
allocator overhead and filesystem caches. It is fixture-specific and does
not establish a worst-case heap budget or a physical device measurement.

### On-demand response collection

A synchronous `Sender::send` can return
`Response::read_bounded(status, headers, body, decoded_length, byte_limit, cancelled)`.
Supply a framed, decoded `std::io::Read` that reports EOF at the end of
one complete message. Use `Some(n)` for a known decoded length. With
`None`, the host decoder must report premature termination as an error.
The host owns HTTP framing, bounded header parsing, TLS, timeouts and
interrupting blocked I/O. Share the same sticky cancellation flag with
the seekable review. Ordinary reading needs no sender or connection.

The helper checks at most 64 header pairs and 8 KiB of names and values.
It requests one fallible body allocation for the known size or the caller
limit, capped at 16 KiB. Reads use a 512-byte stack buffer with at most
one extra byte to detect overflow. Cancellation is checked before
collection and after every read, including EOF. Partial data is discarded.

Run `cargo test --locked --offline --test protocol -- bounded seekable::x4 --nocapture`.
The [X4 transfer fixture](tests/protocol/seekable/x4/transfer.rs) uses a
768-byte limit for both profiles. A short confirmation, timeout, overflow
or cancellation leaves all three FAT slots intact through sleep and cold
restart. Only a fresh explicit review restores the remote passage.

The [heap regression](tests/protocol/bounded.rs) sends a progress record
with an unused 8,000-element array. Direct decoding cut additional peak
Rust heap from 394,560 to 737 bytes on the development host. This measures
GET and review with a prebuilt reply and map. It excludes the input buffer,
fixture setup, stack, allocator overhead and network transport. Other
payloads and device builds can have different costs.

### Desktop and simulator manual review

Both manual hosts hold an open file for the review. FAT mode, including
the simulated X4 Pro, uses `EpubLimits::embedded()`. The other host
stores use the default parser limits. An optional TSV requires the raw
mapped chapters to fit the collection limit (64 KiB on FAT). Without a
TSV the position and excerpt scans use decoder windows. Automatic
sessions keep their separate byte snapshots.

The review compares file identity and a per-review checksum of every
byte, including the portions skipped by KOReader's sparse fingerprint.
Each full check reads at most the 64 MiB admission limit in 512-byte
requests and checks cancellation between reads. This costs repeated
sequential reads at confirmation and write boundaries. The checksum
detects ordinary edits, including on filesystems with coarse timestamps.
It does not authenticate the book or lock the file. Keep other writers
stopped through the final save or upload.

From the repository root, run
`cargo test --locked --offline -p sinopia --example simulator interactive_fat_review -- --nocapture`.
The disposable loopback test exercises the account review, local restore
and undo with and without a TSV. The EPUB includes an 8 MiB stored asset
and a chapter with a million bytes of repeated text. The test caps the
review thread's additional Rust heap at 512 KiB. This excludes fixture
generation, other threads, stack, allocator overhead, file caches, the
simulator framebuffer and physical networking.

## Import a manually verified passage map

Use [`verified_passages(input, epub)`](src/verified.rs) only with a trusted,
manually checked map for the exact EPUB being reviewed. Pass an open file
or another `std::io::Read` and the same immutable EPUB byte slice used for
local review. For a seekable book, call
`verified_passages_at(input, &source, limits, cancelled)` instead. On success, pass the returned `Passages` by reference to
`Client::pull`. On `MapError`, stop the review. Errors identify malformed
rows by one-based line number without printing their contents.

**The person creating the file attests to every row.** Follow the
[offline client procedure](../VALIDATION.md#real-client-validation-still-required)
before writing `client-verified`. Check the same sentence in both directions
and at two layouts, record the build and DOM version separately, and keep
page progress distinct from annotation starts. Omit approximate matches.
The loader cannot authenticate the author, run crengine or determine that
an XPointer resolves to the intended sentence. The bundled
[`synthetic.tsv`](../synthetic.tsv) is rejected. Never relabel predictions
as captures.

### Version 1 layout

Use literal tabs between fields. Replace the placeholders with values
from your EPUB and offline client. The first line has five fields.
The second line names the four columns in every subsequent row.

```tsv
sinopia-kosync	1	client-verified	<BookId>	<partial_md5_checksum>
chapter	byte	xpointer	excerpt
<chapter>	<byte>	<captured XPointer>	<exact text starting at byte>
```

- Use UTF-8 without a BOM, LF or CRLF, and an optional final newline.
  The complete file may contain at most 65,536 bytes and 1–256 data rows.
  Blank lines, comments, escaping and quoted field syntax are unsupported.
- Copy the 16 lowercase hex digits from `Publication::book_id()` and
  the 32 lowercase hex digits from `Document::fingerprint(...).digest()`.
  The latter must match KOReader's binary `partial_md5_checksum`. Neither
  identifier is a signature.
- Use unsigned decimal numbers without signs or extra leading zeros.
  Chapter is the zero-based linear XHTML spine index, counting empty
  items. Byte is the zero-based UTF-8 offset of a Unicode scalar in the
  normalized chapter returned by `Publication::open_chapter`. For example,
  run the following command here to inspect the sample's first chapter.
  The first output line is the BookId. Count bytes from the next line.

  ```sh
  cargo run --offline --locked --quiet --manifest-path ../Cargo.toml -- ../../../examples/the-tide-clock.epub 0
  ```

- Copy the raw progress pointer exactly, up to 1,024 bytes. It must
  start with `/` and have no empty components, whitespace or controls.
  Lookup uses the exact string. Different spellings are never resolved
  as DOM aliases. Each pointer and each chapter/byte pair may occur once.
- Include a recognizable single-line excerpt of at most 512 UTF-8 bytes
  starting at that exact offset. No controls, Unicode line or paragraph
  separators, or whitespace-only excerpts. Spaces count. The comparison
  preserves case, punctuation and combining sequences. There is no search
  for a nearby match or fallback to percentage.

The loader reads up to 65,537 bytes including an oversize probe. It checks
at most 32,640 pairs for duplicates. It groups rows by chapter and decodes
each referenced item once, retaining one collected chapter at a time under
the default EPUB limits (8 MiB expanded XHTML per item). It returns entries
in file order only after the entire map passes. Budget for the borrowed
EPUB, package metadata, decoder, normalized text, row descriptors and
owned output strings in addition to the input buffer. Loading is synchronous.
Cancel before loading or interrupt the input reader with a non-retryable
I/O error. There is no cancellation hook during chapter decoding.

Run `cargo test --locked --offline verified` here for the
[simulated imports and service checks](tests/protocol/verified.rs) and
[Unicode and empty-chapter cases](tests/progress.rs). The tests build
attestations in memory. No verified client capture ships with the project.

## Reviewed restore and undo

Run the [offline persistence tests](tests/protocol/restore.rs) from this
directory with `cargo test --locked --offline --test protocol restore::`.
The restart test uses a disposable directory and the filesystem adapter
from `sinopia-storage`, a dev dependency of this standalone crate. It
simulates a client-verified mapping in test memory only. For each of KOSync
and BookOrbit, it starts at chapter 1, byte 439, pulls once, confirms with
a second GET, and saves chapter 0, byte 54. A fresh store, publication and
reader reopen at “sea went missing” at 32 px. After undo, another fresh
reader reopens at “need the other key” at 18 px. The checks use the exact
anchor and the text at its offset within the displayed page. Neither action
sends a PUT.

For explicit acceptance, call
[`preview.apply_remote(&current, book_id, epub_bytes, &mut store)`](src/restore.rs)
instead of consuming the preview with `decide`. Pass a fresh `Local` snapshot,
the active streaming reader's `BookId` and its immutable EPUB bytes. The
method uses the same one-shot confirmation as the existing demo. It requires
a unique client-verified target, compares both file identifiers, validates
both normalized chapter/byte anchors and checks the exact passage at the
target. It re-reads the saved position immediately before writing. Missing
saves are rejected because `ProgressStore` cannot undo a new insertion.

- `Ok(None)` leaves an already matching position alone.
- `Ok(Some(undo))` means the store accepted the new position. Reopen from
  the store before continuing to read. These methods never mutate a live
  screen. Avoid flushing the old reader's anchor over the new save.
- Call `undo.undo(screen.anchor(), epub_bytes, &mut store)` explicitly.
  The book, live anchor and saved anchor must still match the restore.
  The token is consumed on every attempt. It survives re-creating the reader
  and store within the process. Only the position persists across process exit.
- On an error, surface it and reload authoritative progress before any retry.
  The test store injects read and write failures before mutation. A real
  adapter must preserve the previous record on failure. The trait provides
  neither rollback nor compare-and-swap. Serialize local writes, discard
  undo after intervening navigation, and prevent edits during confirmation.
  A move away and back to an identical stored anchor has no detectable
  revision in this format.

Apply and undo borrow the caller's archive. Each opens the package and
checks two sections sequentially with the default publication limits, keeping
at most one collected section at a time. The token retains two positions,
the local key and the digest. The host can cancel before accepting the
review or during the confirmation GET. Local validation and saving are
synchronous. The tests also cover damaged text outside the digest samples,
stale records, rejected evidence and invalid UTF-8 offsets.

## Saved reading statistics during review

Run the [statistics regressions](tests/protocol/statistics.rs) from this directory.

```sh
cargo test --locked --offline --test protocol restore::hosts::statistics
```

The Kindle filesystem library and Waveshare SD session each run both
KOSync and BookOrbit against a fake sender. Each run uses one temporary
copy of The Tide Clock, simulated verification and six GETs. The host
adapters process real reading commands and acknowledge simulated frames.

1. Save chapter 1, byte 439, favourite the book and pull a review. Saved
   history is still empty.
2. Open the book, turn once and close. The device tracker now reports one
   book, one session and one turn. The pending restore still has the old
   snapshot. It must return `Changed` and preserve the turn.
3. Review again, restore chapter 0, byte 54 and mark the book finished.
   Read back the new anchor from the progress store and undo to the first
   turn. Clear both marks. Each step must preserve the same saved history.
4. Restore again, open a second reading session and turn once. A queued
   undo carrying the pre-turn anchor must return `Changed`. The final
   history contains one book, two sessions and two turns.

Each comparison advances a fresh device `OverviewScan` one entry at a time
and checks the counters, undated active milliseconds and absence of calendar
data. The primary and backup statistics records must remain byte-for-byte
unchanged between turns, with no staged record left behind. Elapsed time
comes from the host clock and can vary between runs.

The reviews and shelf actions run with the reader closed. Reading a saved
anchor for confirmation does not start a session. A host that keeps the
reader open during review must also account for visibility transitions.
These tests cover local checkpoints and simulated displays, without live
clients, physical panels or a measurement of time spent in a review UI.

## Reviews after library changes

Run the [library regressions](tests/protocol/library.rs) in this directory.
Python's standard `zipfile` module builds two valid variants of the sample.

```sh
cargo test --locked --offline --test protocol restore::library
```

Each test uses both service profiles, a fake sender and synthetic evidence.
The tests open a temporary `Books` directory with `EpubShelf<5>`, toggle
marks through the shared shelf actions and reopen progress through
`FileProgressStore`. Only the in-memory test mapping simulates verification.

| Change to The Tide Clock | Local library and progress | Reviewed sync |
| --- | --- | --- |
| Rename or byte-for-byte copy | Same `BookId`. Both files in one shelf window share a row, favourite, finished state and anchor. | Same binary fingerprint. Restore through either path and undo through the other. |
| Repackage with stored ZIP entries | Same `BookId`. Marks and progress still follow the publication. | Different fingerprint. The old mapping fails before a GET and the old undo fails against the repackaged bytes. |
| Replace one copy with a revised edition | Different `BookId`. The replacement starts unmarked with no progress. Changes to its marks leave the surviving original alone. | Different fingerprint. A pending restore, old mapping and undo cannot transfer to the replacement. |

The revision changes “a piece of toast” to “a slice of toast” and keeps
the same title, author and text at both reviewed offsets. The test even
seeds the same prior position after checking that the new edition starts
empty. Neither the path nor a matching passage authorizes a write.

Rescan after directory changes and check that the selected row still
contains the requested path. Recompute both identifiers from the active
file and use a fresh local snapshot. A saved turn through a second copy
invalidates a queued restore or undo even if it carries the old anchor.
The test deliberately supplies stale snapshots to exercise that last
check. Serialize writes and file changes during acceptance. The protocol
cannot detect a path swap if the caller keeps supplying the old bytes.

This is a single-window fixture with at most two files. Tests retain
small EPUBs in memory and use an 800 × 480 Mono1 layout with a 48,000-byte
frame. That count excludes the archives, Python, fonts, layout and I/O.
The tests exercise local files and reader commands without live clients.

## Reviewed positions across typography changes

Run the [full Aa regression](tests/protocol/typography.rs) from this directory.

```sh
cargo test --locked --offline --test protocol restore::typography
```

The test runs KOSync and BookOrbit at 480 × 800 and 800 × 480 Mono1.
Each case simulates verification of one synthetic mapping in memory,
confirms it with two fake GETs and writes to a temporary `FileProgressStore`.
The shared `ReaderScreen` opens at “sea went missing” in Liberation Serif.
At 24 px, it switches to Liberation Sans, increases the margin from 30 to
31 px and the line gap from 6 to 7 px. It cancels a second draft that
would switch back to Serif. Reopening with the applied settings must
reproduce the reflowed reading pixels and chapter 0, byte 54.

Use `screen.anchor()` for sync. Here `screen.reader().position()` points
to an earlier byte on the same page. Each layout exercises three outcomes.

- With no navigation, undo restores “need the other key” at chapter 1,
  byte 439, still in Sans.
- Moving the live anchor to the page start invalidates undo, even though
  the same passage is visible. The reviewed save remains intact.
- Turning and saving a page invalidates a queued undo carrying the old
  screen anchor. Reopening must recover the turn.

This core test uses the shared device font catalog and supplies settings
in memory on reopen. Only the passage is read back from disk. The test
uses one 48,000-byte frame and one reusable pixel copy, excluding fonts,
layout, EPUB data and runtime allocations. Device settings persistence
and physical rendering are outside this check.

<a name="kindle-and-waveshare-filesystem-parity"></a>

## Kindle and ESP32-S3 reader filesystem parity

From `tools/koreader/kosync`, run the two [host regressions](tests/protocol/hosts.rs)
with the standalone lockfile.

```sh
cargo test --locked --offline --test protocol restore::hosts
```

Each test runs both stock KOSync and BookOrbit against a fake sender.
Only the test double marks the synthetic “sea went missing” pair as verified.
The tests create a temporary root with `Books/clock.epub` and open the
filesystem adapters directly. The ESP32-S3 reader test checks the selected path
to catch fallback to the identical sample bundled in flash.

| Host | Progress file under the temporary root | Size change and turn |
| --- | --- | --- |
| Kindle `Library` with `FileHost` | `state/<BookId>.position` | Select the book, then Menu → Right → Select. Right in reading turns the page. |
| ESP32-S3 reader SD `Session` with `FileProgressStore::on_fat` | `Sinopia/<BookId>.position` with the previous record in `.bak` | Middle → Next → Middle. Next in reading turns the page. |

1. Seed chapter 1, byte 439 (“need the other key”). Open it, review the
   remote passage, confirm with a second GET and apply chapter 0, byte 54.
2. Reopen, increase type from 24 to 25 px, and check `sizes/<BookId>.txt`
   under the host state directory. A new adapter must resume at the exact
   reviewed anchor in the larger layout. Undo and reopen at the original
   passage with the larger type still applied.
3. Apply again, reopen, turn once through the host input path and try undo.
   Stock KOSync supplies the new live anchor. BookOrbit supplies the stale
   pre-turn anchor to exercise the persisted-position check independently.
   Both must return `Changed` and reopen at the turned position. The old
   record remains visible during display acknowledgement.

Both hosts use the ESP32-S3 reader's geometry (800 × 480 Mono1) for this test,
including a custom Kindle profile. Only the final reading page is compared
with a fresh core render from the pre-action save and expected type size.
The simulated panel retains one 48,000-byte pixel copy. The reference frame
is created after dropping the host reader and frame. These counts exclude
EPUB data, fonts, layout, filesystem and test runtime allocations.

Restart here means dropping and reopening the filesystem adapter within
the process. Tests use ordinary host directories, simulated display
acknowledgements and logical button inputs. They do not validate physical
panels, flash or FAT power-loss behavior, live clients or persisted undo
across process exit. Both adapter dependencies are test-only. Keep the
standalone lockfile in sync if their feature dependencies change.

## Interrupted SD transfers

Run the [recovery tests](tests/protocol/recovery.rs) from this directory.

```sh
cargo test --locked --offline --test protocol restore::hosts::recovery
```

Both service profiles use a fake sender and simulated verification. The
tests exercise the real reviewed restore, undo and FAT progress writer in
a temporary directory. A directory at the backup path forces rotation to
fail after the writer has staged the complete record.

- A failed restore leaves `2:1:439` in the primary and `2:0:54` in `.new`.
  Losing the next confirmation GET or supplying two pointers for the
  target leaves both files intact. Each restart opens “need the other key.”
  A fresh, unambiguous review and confirmation restores “sea went missing”.
- After a failed undo, the test moves the primary to `.bak` to model a reset
  between the two renames. The SD session and a fresh store recover byte 54
  of chapter 0. A queued restore still expects the old position in `.new`.
  It returns `Changed` and leaves both recovery files intact.

Each restart renders a 480 × 800 Mono1 page from the SD copy of *The Tide
Clock*. The check reads the visible text at the session's exact anchor
and compares it with a fixed excerpt. Deliberately saving byte 55 instead
of 54 produces identical pixels but starts at “ea went missing”. The text
and anchor checks both detect the error.

These are host filesystem tests. The reset is a modeled file state, with
no physical power cut, panel or live service. Comparing the two frames
uses 96,000 bytes of pixel data, excluding EPUB, layout, fonts, text and
test runtime allocations.

## X4 Pro manual review after reflow

Run `cargo test --locked --offline --test protocol seekable::x4` in this
directory. The [X4 tests](tests/protocol/seekable/x4.rs) create the first
save through the mounted app. After two turns at 25 px and a change to 26 px,
the saved word “seventy” remains at chapter 1, byte 774 inside the reflowed page.
Both service profiles use scripted replies and 512-byte maximum EPUB reads.

The [recovery cases](tests/protocol/seekable/x4/recovery.rs) exercise the
reader and review as successive writers to `/Sinopia`.

- Between FAT renames, the reader and review use the committed `.bak`.
  Explicit restore and undo return to the exact word after restart.
- A turn during the confirmation GET commits “The Other Key”. The final
  store check rejects the stale restore. A matching `.new` alone also
  cannot authorize a restore when the committed records are lost.

The tests compare names, file bytes and modification times outside
`/Sinopia`, including synthetic `.crosspoint` data. They model interruptions
on a host filesystem. The host must still serialize the final store check
and save because the FAT store has no atomic compare-and-swap.

## Portable review policy

Enable the optional `sync` feature of [sinopia-reader](../../../crates/sinopia-reader/src/sync.rs).
The KOSync host re-exports its `Decision`, `Evidence` and `Relation` types.
The host still validates identity, resolves both directions of each passage
and handles all credentials, HTTP, JSON and storage. It maps an absent
record to `Remote::Empty` and a present record without a unique match to
`Remote::Unmapped`. Confusing those states would allow an unsafe first push.

1. Build a `Review` with the saved position, time, remote mapping and a
   borrowed outbound location only when the host permits sending it.
   `relation()` is informational. Neither timestamps nor fractions trigger writes.
2. Give `decide` the user's choice and both complete local snapshots.
   A no-op ends the review immediately. A blocked decision returns
   `Changed` or `ReviewOnly`. Otherwise the host receives a one-use `Pending`.
3. Re-fetch the remote record. Drop the pending decision on failure or
   cancellation. Call `confirm` with the original and fresh snapshots,
   including absence. Only then can the host receive a push pointer or a
   verified restore plan with the original position for undo. Snapshot
   equality must cover the full record, including device, identity and time.

The policy uses no heap or I/O. The host size test bounds `Review` at
96 bytes and `Pending` at 40 bytes each and checks that a 4 KiB location
stays borrowed. These bounds exclude stack frames and host-owned strings,
records, passage maps and transport buffers. Work per step is constant
apart from one caller-defined snapshot comparison. Here the remote record
comes from a response capped at 16 KiB. The host can cancel between steps
or while fetching. Cancelling after a PUT cannot undo a server write.

Run the portable checks from the repository root with the target installed.

```sh
cargo test --locked --offline -p sinopia-reader --features sync
cargo check --locked --offline -p sinopia-reader --no-default-features --features sync --target thumbv7em-none-eabi
```

## Whole-book progress

Call [`whole_book_fraction(&publication, position)`](src/progress.rs) with
the same `Publication` and chapter-local `ReadingPosition` used to read the
EPUB. Divide the number of Unicode scalar values **strictly before** the
anchor by the count across all normalized linear spine items. Use the
returned `f64` directly in `Local.whole_book_fraction`. Only the display
rounds to percent. This measures text position independently of layout.
KOReader's own rendered percentage can differ.

Count each Rust `char` once, including a combining mark or a four-byte emoji.
Count the whitespace Sinopia emits, including paragraph breaks and each
nonempty chapter's terminal newline. Add no other separators. Empty items
keep their indices and contribute zero. The first anchor gives 0 and the
final scalar starts below 1. The end byte is outside the chapter. Completion
cannot be inferred from the anchor alone.

The bundled chapters contain 642, 777 and 461 scalars. The synthetic remote
passage starts at chapter 0, byte 54 (54 / 1880 ≈ 2.87%). The local passage
starts at chapter 1, byte 439, after 413 scalars in that chapter.
Adding the first chapter gives 1055 / 1880 ≈ 56.12%. The [protocol tests](tests/protocol.rs)
check the full local fraction in both outgoing JSON formats.

Each call scans all linear items and releases each collected section before
opening the next. Peak extra text storage scales with the largest section,
subject to the publication's collection limit. Compute this on demand for
a review. [Progress tests](tests/progress.rs) cover uneven chapter sizes,
UTF-8 boundaries, empty content and read limits. A missing or invalid chapter,
an empty target, a continuation byte or an offset past the last scalar yields
`InvalidPosition`. An entirely empty publication yields `EmptyBook` for
an existing chapter. Any chapter read failure yields `Publication(error)`.
On failure skip the push and preserve the anchor. A valid fraction alone
never authorizes an XPointer restore.

## Integration with the reader

1. Compute `Document::fingerprint` on an independent seekable file handle.
   It samples at most 12 KiB. Retain the binary digest per file separately
   from the streaming BookId. The tests check all three [upstream vectors](../upstream.tsv).
   A digest can match after an unsampled edit. It cannot validate a passage.
2. Provide `Local` with the original chapter and normalized UTF-8 byte,
   the computed whole-book fraction and reading event time in Unix seconds.
3. Supply a small `Passages` set tied to that file. For trusted captures,
   use the [manual map loader](#import-a-manually-verified-passage-map).
   The [fixture loader](fixture.rs)
   uses only the 19 [synthetic pairs](../synthetic.tsv) already checked by
   the [one-chapter replay](../compat.py). The wire client does no XML
   parsing. A host can pull with an empty set to inspect the raw pointer,
   resolve candidate pairs on demand and pull again for a fresh review.
4. `Client::pull` returns a single-use preview. Show the raw remote record,
   incoming and outgoing text, evidence and relation. A newer timestamp is
   advisory. Equal or missing timestamps with differing passages are conflicts.
   Missing, ambiguous and percentage-only remote positions remain review-only.
5. Call `decide` with a fresh local snapshot. Keeping local or dropping the
   preview sends nothing. Only explicit `PushLocal` can issue a PUT. Synthetic
   pairs may exercise this **only in the offline fixture**. `UseRemote`
   requires a unique client-verified pair. It returns a proposed restore and
   undo anchor. For persistence use [the explicit store path](#reviewed-restore-and-undo)
   on the original preview. A remote jump is not a page turn or reading-time
   event.

No real KOReader client or crengine was available. The trust-gate and
persistence tests inject simulated verified pairs.
No fixture is marked verified on disk. To enable a mapping, independently
capture page progress and annotation anchors, check the DOM version and
compare the actual sentence in both directions at two layouts using the
[disposable offline client procedure](../VALIDATION.md#real-client-validation-still-required).
In particular, the spaces around emphasis, fragment indices including nav,
Unicode offsets and page snapping need client evidence. Neither the Lua
handoff check nor a server acknowledgement proves the rendered location.

## Adapter contract for F

Implement [Sender::send](src/wire.rs) in the host adapter. Exchange the
method, absolute URL, header pairs and body bytes for status, header pairs
and body bytes. Preserve HTTP error statuses. Enforce `BODY_LIMIT` (16 KiB),
`MAX_HEADERS` (64) and `HEADER_LIMIT` (8 KiB of header names and values)
during receipt. Set a separate deadline and cancellation policy for sync.
Do not follow redirects, replay requests, log headers or bodies, or reuse
OPDS credentials. Run automated integration checks only with disposable loopback
services. The [manual desktop command](../../../docs/sync.md) supplies
a separate sender that pins these routes to a configured origin.
No URL from a response is used to build another request.

| Operation | Stock KOSync | BookOrbit |
| --- | --- | --- |
| Base path | empty | `/api/v1/koreader` |
| Optional credential check | GET `/users/auth` | same suffix |
| Pull | GET `/syncs/progress/{binary_digest}` | same suffix |
| Push | PUT `/syncs/progress` | same suffix, adds event `timestamp` |
| Accept | `application/vnd.koreader.v1+json` | `application/json` |

Both send `x-auth-user` and `x-auth-key` (lowercase MD5 of the password,
a reusable credential). The PUT JSON carries `document`, `progress`,
`percentage`, `device` and `device_id`. See the [KOReader client](https://github.com/koreader/koreader/blob/master/plugins/kosync.koplugin/KOSyncClient.lua),
[method definitions](https://github.com/koreader/koreader/blob/master/plugins/kosync.koplugin/api.json)
and [BookOrbit plugin](https://github.com/bookorbit/bookorbit/blob/main/koreader-plugin/bookorbit.koplugin/bookorbit_api.lua).

## Failure and retry policy

- A GET returning HTTP 200 with `{}` means no usable remote record.
  [BookOrbit's controller](https://github.com/bookorbit/bookorbit/blob/main/server/src/modules/koreader/koreader.controller.ts)
  may also return this for an unknown file. Its [service](https://github.com/bookorbit/bookorbit/blob/main/server/src/modules/koreader/koreader.service.ts)
  can reject the subsequent PUT with 404. No registration or metadata upload
  is attempted. A mismatched document, malformed body or HTTP error cannot
  authorize an initial write.
- Before a PUT or proposed restore, re-read the record and compare the
  full parsed snapshot. A local change, remote change or HTTP 409/412
  requires a new preview. A race between GET and PUT remains possible.
  The [reference server](https://github.com/koreader/koreader-sync-server/blob/master/app/controllers/1/syncs_controller.lua)
  provides no atomic compare-and-swap. HTTP 200 with the matching document
  and a timestamp acknowledges the request. Check a later pull for agreement,
  especially when BookOrbit ignores an older event. HTTP 202 is pending.
- Offline, timeout, cancellation or a lost acknowledgement consumes the
  review. Retry manually from a fresh pull. If the first PUT landed, the
  same position is a no-op. There is no persisted retry queue. HTTP 401/403
  requires corrected sync credentials. Errors carry no server text.
