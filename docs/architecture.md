# Architecture and validation

## Dependency rules

A new host should be able to implement input, presentation and persistence
without reimplementing page turns, anchors or session accounting.

| Layer | Responsibility | Allowed direction |
| --- | --- | --- |
| `sinopia-core` | Documents, layout, anchors, frames and portable controls | Portable libraries including the tinyzip fork |
| `sinopia-reader` | Application navigation, commands, lifecycle, refresh, saves, work budgets and optional OPDS and sync policy | Core |
| `sinopia-statistics` and `sinopia-storage` | Accounting and storage adapters, with host backends behind features | Core and reviewed backend dependencies |
| `sinopia-fonts` | Bundled Liberation faces and their license | No dependencies |
| `sinopia-device` | Shared button and touch controls for filesystem hosts | Core, fonts, statistics and storage |
| Platforms and tools | Input mapping, native UI, scheduling, clocks, I/O, transport and display acknowledgement | Shared packages and host libraries |

Keep implementation details private to the crate. Pass host capabilities
into shared code. For example, the session requests a position save and the
host decides how to commit it after a successful action. A host with native
controls can report the completed action to the session. Keep host-specific
timing differences explicit in the behavior table below.

Production hosts cannot depend on sibling hosts. The firmware consumes
its own ESP32 adapter. Desktop and KOSync can bring in other adapters
for parity tests through explicit dev dependencies. Keep shared assets
outside platform trees. When releasing the desktop package, publish
the matching font package first.

Desktop windows and Kindle filesystem builds enable `sinopia-device/covers`
for bounded PNG and JPEG decoding and area sampling. The X4 keeps its own
smaller decoder budget. Neither codec is a default device dependency.

The desktop `window` feature uses `sinopia-device` for its shared, bounded
filesystem annotation store and `arboard` for text-only clipboard writes.
Both dependencies stay out of headless exports. Search, word boundaries
and byte ranges live in core. The reader keeps a fixed trail of 32 jumps.
Desktop emits a Jump and saves only after a successful change of passage.
Closing the panel then resumes the reading clock.

The [saved passage filters](../crates/sinopia-device/src/annotations/list.rs)
borrow the ordered annotation store or the desktop notebook. Each filtered
row carries its original store index. A bookmark and a highlight can share
an anchor. Editing, opening and removal all resolve the same row. The
[common scenario](../tests/conformance/passages.rs) exercises that distinction
on all three readers. Counts and page selection scan at most 32 device
records or 4,096 desktop entries per pass. There is no second index or
copy of the excerpts. Each action completes in memory before the next input.
Desktop retains private notes, colors and full quotes in the notebook.
Both touch readers convert page-relative selection endpoints to checked
chapter offsets together before saving.

The Desktop window also enables the existing optional `tempfile`
dependency for offline EPUB delivery. It stages one file beside its
destination, verifies the copy and publishes without replacing an
existing name. The headless and firmware feature sets are unchanged.
See [offline reader exchange](#offline-reader-exchange) for worker budgets.

Run `python3 tools/check_architecture.py` and
`python3 -B tools/test_architecture.py` from a Git checkout. The
[policy](../tools/check_architecture.py) checks direct dependencies in
all four workspaces, including optional, renamed, build and target-specific
declarations. It also checks tracked Rust files for literal `include!`,
`include_bytes!` and `include_str!` paths into other hosts. Computed paths,
transitive dependencies and runtime behavior require separate review.
CI compiles the portable configuration for a bare-metal target.

For behavior changes, replay a common action sequence on at least two
hosts. Each row of the [turn trace](../tests/conformance/page-turns.txt)
specifies direction, expected source byte and outcome for The Tide Clock
text at 480 × 800, 24 px Serif, 30 px margin and 6 px line gap. Desktop
and Web check that a turn requests a refresh, emits one Turn and saves
the new position. An idle action must do none of these. Extend this
fixture when the contract changes. The [device suite](../platforms/desktop/tests/device_parity.rs)
compares the Kindle and ESP32 adapters at matching panel settings.

Run device verification and workspace tests sequentially when sharing
a Cargo target directory. The verification scripts build a minimal
desktop executable at the same path the networking tests launch. For
parallel runs, give the workspace tests a separate `CARGO_TARGET_DIR`.

### macOS window

The optional `sinopia-appkit` package is a macOS-only dependency of the
desktop window. It builds Objective-C with the host toolchain. The small
Rust FFI boundary holds a main-thread token, copies incoming strings and
queues actions through the winit event loop. Other crates keep their
workspace ban on unsafe Rust. AppKit handles the menus, toolbar, document
picker, settings, welcome screen and footer. Reader state and file access
stay in the desktop host. The bundled sample is treated as a local EPUB.
The window keeps winit’s delegate and registers the document event handler
during `NSApplicationWillFinishLaunchingNotification`. Installing it before
that notification can let AppKit replace it and reject Finder launches.

The Mac host maps the grayscale frame to a 256-entry palette as it presents
the page. The centered reading column and footer use the same physical
viewport for rendering and pointer mapping. Width changes use existing
reflow. Progress reads chapter metadata and the visible range without
indexing more text. Opening a settings or file sheet pauses reading until
both the sheet and any window occlusion have ended.

The optional `reopen-v1` record holds a local path and book ID within
8 KiB. The host waits for initial Finder delivery before consulting it.
An explicit open wins. Restoration checks the edition on the opened file
before reading progress or initializing a cache. Automatic TXT reads stop
at 16 MiB. A failed restore leaves the library or Welcome available.

Settings runs one resource job at a time. It copies into a staging
directory under `resources-v1`, verifies the copy and renames the
directory to publish it. Enable and Disable rename complete sets.
The picker can be cancelled before the job starts. A job runs to
completion while the event loop stays responsive. Each inventory pass
checks up to 128 entries per kind. The active limits are 32 managed
fonts and eight dictionaries including launch settings. Including
disabled copies, the limits are 64 fonts or 256 MiB and 16 dictionaries
or 512 MiB. Validation loads one font of up to 32 MiB or checks up to
250,000 records per dictionary index with a 64 KiB sparse index budget.
The staged copy is checked one definition at a time, reusing the most
recent inflated chunk. The 256 MiB work limit counts raw entry sizes
and chunk output. File limits are 8 KiB for metadata, 8 MiB per index
and 128 MiB for definition data. A reading session can borrow font bytes until it ends, so disabling
a loaded face retires it on restart.

Remove and Replace recheck the chosen directory and file identities
under the resource lock. The worker rejects links and unexpected
members before retiring an installed set. On macOS a validated replacement
swaps directories atomically and inherits the name and enabled state.
The quota calculation excludes the outgoing set. Staging temporarily
requires disk space for both copies. A new lookup observes the changed
resource revision. Existing font references remain valid until restart.

After presentation the host exposes up to 1,024 visible items and 1 MiB
of text through AppKit. It uses painted shelf targets and the reader’s
visible line boxes, with at most one pass over visible lines per paragraph.
The active overlay replaces the underlying list or book. Queries use
cached results, visible controls and bounded previews without opening files
or advancing scans. Each action must still match the visible snapshot,
including the anchor or book paths where applicable. The window routes
presses through existing commands, hit targets and native save panels.
An assistive text range uses the containing cell for screen geometry.

The desktop window feature uses `unicode-segmentation` for grapheme and
word boundaries. The editor validates UTF-8 byte ranges and AppKit
converts to and from UTF-16. An edit can scan one 4 KiB note. Undo and
redo keep at most 32 previous editable states in total, excluding the
current draft, quoted passage, transient clipboard and allocator costs.
Closing the draft drops its history.

The native probe in
`platforms/desktop/macos/verify_accessibility.py` exercises the AppKit
providers without changing the user’s VoiceOver settings.

## Application navigation

After resolving a modal, the host passes the current surface and one
intent to [`app::navigate`](../crates/sinopia-reader/src/app.rs).
The host tells Rust whether the reader can show a library and whether the
shelf can return to a live reader. That keeps filenames, handles and
browser promises out of the router. Its inputs and result total at most
five bytes in the host test, excluding call stack and host state.

| User action | Shared decision | Adapter work |
| --- | --- | --- |
| Choose an available book | Open | Load locally, check identity and present before publishing the selection. Discard stale asynchronous results. |
| Choose the retained reader | Resume | Web and SD can dismiss the shelf without another open. Desktop folders and Kindle release the reader and must reopen from storage. |
| Choose an unavailable item | Stay | Keep the shelf and report a local error when appropriate. |
| Back from a page | Library or Exit | A host with a shelf shows it. Standalone readers can exit. |
| Back from the shelf | Resume, Exit or Stay | Return to a retained reader, close a closable root or keep a persistent root. |

The [same-title replay](../tests/conformance/navigation.py) switches
editions after a failed display and checks the recorded position, turns
and cold restart. Each profile compares its own frames. Desktop checks
[filtered shelf focus](../platforms/desktop/src/library/tests/navigation.rs)
and Web checks [late and mismatched files](../platforms/web/e2e/resume.spec.mjs).

Other decisions move into portable Rust independently. Desktop and SD
share `Session::lifecycle` to suppress repeated opens, suspends, resumes
and closes. A suspended session can remain hidden on wake. The CLI and
simulator share [manual sync choices](../crates/sinopia-reader/src/sync/manual.rs)
and [redirect limits](../crates/sinopia-reader/src/opds/transfer.rs).
Filesystem devices use one [four-slot snapshot](../crates/sinopia-core/src/dictionary/slots.rs)
per dictionary visit. Hosts still own the clock, credential store,
HTTP transport, dictionary files and native controls.

## What runs today

Desktop, the ESP32-S3 reader and the [Kindle simulator](../platforms/kindle/README.md)
translate input into [`Command`](../crates/sinopia-core/src/controls.rs)
values. The portable [`Session`](../crates/sinopia-reader/src/lib.rs)
dispatches each command to `ReaderScreen`, which owns the type menu,
reading anchor and paginating `TextReader`. The browser uses native controls
and reports completed operations through `Session::changed` or `jumped`.

| Successful action | Presentation | Persistence | Reading events on a visible surface |
| --- | --- | --- | --- |
| Attempt to turn past the end | None | None | None |
| Turn or explicit jump | Page | Position | Turn or Jump |
| Open a modal | Overlay | Preserve position, checkpoint active time when applicable | Hidden |
| Edit a draft | Overlay | None | None |
| Apply a new size from the menu | Layout | Settings, preserve anchor | Reflow then Shown |
| Cancel the menu | Overlay | None | Shown |

The host owns the event loop, clocks, storage and display. The session
tracks modal visibility and window occlusion independently. Closing a
menu while the window is hidden leaves the reading clock paused. A browser
resize can reflow without opening a menu or changing saved settings.
The ESP32-S3 reader and Kindle wait for successful presentation before saving.
Desktop's type catalog handles settings during Apply. The CLI bypasses
interactive recording when exporting pages.

Frame capacity, EPUB limits and work per step are independent. A host
can cancel a [work budget](../crates/sinopia-reader/src/lib.rs) between
pages and resume from the reader's existing index. A single page may still
require blocking reads. A synchronous restore, reflow or backward turn can
span a chapter. OPDS and sync policy are optional features. Neither brings
an HTTP client into firmware.

[Progress sync](sync.md) uses the portable [review policy](../crates/sinopia-reader/src/sync.rs)
and the optional core `sync` feature. The [XPointer mapper](../crates/sinopia-core/src/epub/xpointer.rs)
parses the package and streams one XHTML resource per conversion.
It counts non-linear spine references for KOReader and linear chapters
for local layout. It bounds depth, sibling names and path length and
declines ambiguous offsets. [Percentage estimates](../crates/sinopia-core/src/location.rs)
count normalized scalars in one pass and locate a target in a second.
They require a separate local choice and cannot enable a push.

The host-only [BookOrbit session](../platforms/desktop/examples/sync/automatic.rs)
runs around a single desktop or simulated opening. It locks one book
for cooperating sessions and records the agreed position scoped to origin,
user and document. These identifiers confer no authority. The browser
uses WASM for location decisions and a same-origin transport. Its extra
MD5 dependency implements the KOReader wire format. It stays out of
the portable crates. Neither the device adapters nor firmware gain HTTP.

The desktop [window coordinator](../platforms/desktop/src/handoff.rs)
serializes network work. It retains one live opening and up to 32
deferred closes with EPUB paths of at most 8 KiB each. A later queued
save for the same book replaces the earlier one. The [automatic worker](../platforms/desktop/src/services/sync/automatic.rs)
shares the manual review adapter for both protocols. A pull returns an
uncommitted comparison. At the original anchor the active window checks
that it can display the target and verifies the save before committing it.
Changing books cancels a pending pull. A clean close with changed progress
checks the final anchor, file and server revision, sends, then reads back
the passage. The cooperative lock is per book. A small `.kosync` record
under the progress directory scopes an agreement to protocol, origin,
account, BookId and KOReader fingerprint. A retry requires a fresh check
of the previous server revision. See the [shared policy](../crates/sinopia-reader/src/sync.rs).

An account-specific [pending file](../platforms/desktop/src/services/sync/automatic/pending.rs)
stores up to 256 book IDs, anchors and file stamps within 20 KiB. It has
no paths, credentials or text. An edit beyond the live queue limit can
still be retried from the library or by reopening the book. A fresh opening checks the file
and save before comparison. An interrupted first upload requires a second
check that the server position is absent. Acknowledging a send clears
only the matching edit. The pending list resolves up to 256 titles of 128
characters each in one pass over shelf metadata when requested.
Explicit [shelf retries](../platforms/desktop/src/handoff/retry_pending.rs)
snapshot up to 16,384 catalog paths in one pass, limited to 8 KiB per
path and 16 MiB combined, excluding container and allocator overhead.
One worker checks file stamps, with cancellation between candidates,
then opens at most one matching EPUB per edit. The worker checks the
account, exact pending record, local save and remote revision before
sending. A batch stops on rejected credentials or persistent connection
failure. Confirmed dismissal records the omitted anchor separately so
reopening alone cannot send it. The copy chooser pages through eight
paths at a time using the library index. Watched-folder edits take a
per-library lock and verify the saved preferences against the loaded
snapshot before replacement.

The windowed reader scans regular EPUBs up to 64 MiB via a seekable file
with cancellation checks between 512-byte reads. The CLI wrapper can
retain up to 64 MiB of EPUB bytes. Both can require several whole-book
passes. These limits exclude decoding, fonts, frames, HTTP and OS buffers.
A blocking read can outlast cancellation. Keep one writer per book across
manual and automatic tools. Only the macOS adapter uses the Security
framework for opt-in KOReader credentials and automatic consent.
The protocol and account tests use local servers and a fake Keychain.

`View::render` writes into one reusable frame. `Frame::new` defaults to
Gray8, one byte per pixel with black at 0 and white at 255. For the X4 Pro,
a host can allocate a packed 1-bit frame with a 48,000-byte budget.

```rust
let mut frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000)?;
reader.render(&mut frame);
display.present(&frame)?;
```

`Frame::pixels()` and `rows_mut()` expose native bytes, top row first.
Use `format()` and `stride()` to interpret them. Mono1 packs the leftmost
pixel into the most significant bit. Black is 0, white is 1 and unused
low bits in the last byte of each row stay white. The stride is the width
rounded up to a whole number of bytes, giving 60 bytes per row on X4 Pro.
`gray_at(x, y)` returns a single unpacked sample. The desktop window reads
these samples directly and PGM export expands one row at a time. The web
adapter keeps its existing Gray8 interface.

`Display::present` borrows the native bytes until return. The device
adapter handles panel-specific bit order, polarity, rotation, transfer and
refresh. Verify these on the panel before attempting direct transfer. A DMA
adapter must finish reading the frame or copy the required bytes before
returning. Budget transfer buffers, allocator overhead and the rest of the
reader separately from the pixel payload.

The two calibration cards share the exact render path across window and
PGM output. The resolution card puts black at the left of a 16-step ramp,
followed by vertical lines, horizontal lines and checkerboards. Each row
tests 1, 2, 4 and 8 pixel pitches. Compare the perimeter for clipping, the
ramp for inversion and the patterns for stride or packing errors.

## Finding a passage

[Search](../crates/sinopia-core/src/text/search.rs) owns an independent
decoder window, a rolling buffer proportional to the query (256 bytes
maximum), and up to 256 matches with 64-scalar excerpts. A step processes
at most one chapter and one 4 KiB text or ZIP block plus bounded pending
markup. It leaves pagination, progress and the chapter cache alone. Desktop
checks elapsed time between steps and yields after 32 steps or 6 ms.
A slow file read can exceed that time. Editing or cancelling the query
drops the scan between batches. Accepting an early result lets it finish
so next and previous matches remain available. Desktop uses `Search::paged`
to keep one additional match and the decoder cursor for the next batch.
Moving backwards beyond the batch replays from the start with an ordinal
skip. Finding the last match may read the entire book. Existing callers
of `Search::new` retain their result limit. The constrained continuation
test covers Rust allocations during a 20,000-hit scan after the first
batch, excluding the source, reader, stack and OS buffers.

Desktop’s window feature enables `sinopia-core/unicode-find`. The optional
`no_std` dependency `unicode-normalization` supplies canonical decomposition
and combining classes for the shared matcher. The base firmware and
headless builds omit it. To preserve UTF-8 offsets, the matcher retains
the original spelling and ordered decomposition of one sequence across
input blocks. Each buffer holds up to 512 scalars, together 4 KiB of
character data. Longer sequences break the match. The constrained scan
of 131,072 combining marks uses less than 8 KiB of Rust heap for the
scan and hit, excluding the source, reader, stack, allocator overhead
and OS buffers. Case conversion is locale independent.

[Jump](../crates/sinopia-core/src/text/jump.rs) resolves a one-based page
using the active layout or a whole percentage using two passes over
normalized Unicode scalars. A chapter page starts at the requested EPUB
section and stops at its end, so it skips earlier chapters and never
spills into a later one. An existing anchor inside the requested page
survives a page jump. One step lays out at most one page and reads
at most one 4 KiB block plus pending markup. The streamed page window
retains up to 32 KiB of lookahead plus decoder output and paragraph context.
Desktop checks the same 32-step and 6 ms limits as Find. Cancelling drops
the scan. Reflow invalidates a page scan. A successful change uses the
existing synchronous restore, history and save path. The final restore
can still take time in a long chapter. The constrained test bounds decoder
input and checks cache isolation, excluding total heap and final restore.

For selected-word lookup Desktop passes the moving endpoint to the
shared dictionary overlay. It visits at most the current visible page
before lookup. Incomplete words prompt for a new selection. A
[cancellable worker](dictionaries.md#window-dispatch-and-statistics)
checks the word against local dictionaries. The view accepts the result
only for the current selection and source. Closing the definition leaves
the selection and passage intact.

## Text layout

`TextReader` implements `View` over owned or borrowed UTF-8 and a borrowed font. The
desktop host reads plain text into memory and supplies a bundled face or
the bytes of a user-selected font. The core needs no filesystem or system
font service. Web embeds Liberation Serif and Liberation Sans in WASM.
The same files ship in the Kindle simulator and the ESP32-S3 reader.

Desktop Aa persists a stable face name or an absolute file path. An
empty legacy name selects Serif. The browser saves face and margin with
the existing global or per-book preferences. Older preferences use Serif
and the original narrow margins. Layout changes keep the normalized
source byte even when the new page begins before it.

The [X4 USB installer](usb.md) starts from Device & USB or Reading defaults. The
desktop and device share filename, size, table and checksum checks in
`sinopia_storage::font_file`. Each uses the reader parser too. The board
owns USB Serial/JTAG and the reader retains exclusive card access. Each
input poll takes at most four 512-byte reads. One fallible allocation
holds up to 1.5 MiB of font data alongside a 1,100-byte line buffer.
The driver uses 2,048 RX and 512 TX bytes plus its own overhead.

Cancellation is available between polls until END. That final step
checks length and CRC, validates the font, inspects up to 128 directory
entries and reads up to 2 MiB of existing fonts to detect duplicates.
The device writes a new temporary file, syncs it, compares its contents
using a 1 KiB buffer and publishes it under a free name in the same
directory. The font scan ignores leftover TMP files.
The catalog borrows immutable bytes for a whole boot. A successful
transfer moves the upload buffer into a new immutable slot. Existing
slots keep their indices until restart. Face IDs survive a new sort order.
The boot catalog still admits at most four files and 2 MiB total. If it
cannot admit the new face, the reader offers sleep and wake to reload.

`TextStyle` sets the em size, margin and interline gap in panel pixels.
The font's ascent and descent determine the line box. Both wrapping and
drawing use the same glyph advances and pair kerning. Breaks prefer spaces
and hyphens. A word wider than a line splits at extended grapheme boundaries
using `unicode-segmentation`. A single oversized cluster consumes a line and
is clipped to the frame. On macOS the optional `shaping` hook uses Core
Text for missing glyphs and complex runs within these line boxes. It
maps UTF-16 caret positions back to UTF-8 graphemes. Each synchronous
line accepts up to 8 KiB of text, 64 runs of up to 512 bytes each and
1 MiB of ink. These budgets exclude the open reader, stack and native
font allocations. Paragraph-level bidi and vertical layout remain open.

The [stylesheet reader](../crates/sinopia-core/src/epub/xhtml/sheets.rs)
compiles at most 16 local manifest sheets during package discovery.
Linked styles share 64 KiB and 256 selectors per book. Chapter head
styles use a separate bounded budget during XHTML decoding. Embedded
limits reduce these budgets to 8 KiB and 64 selectors. Caller limits
apply throughout. Source reads provide cancellation points. Each parse
finishes synchronously. The cascade controls emphasis, super/subscripts
and alignment. A stylesheet change invalidates derived layout and span
caches while preserving the reading identity and normalized text.

Opening a book lays out only the first page. `page_range()` returns its
half-open byte range in the plain text or the current normalized EPUB
chapter, including consumed separators. EPUB paragraphs and footnote
previews consume the normalized double newline as one break, then add the
active paragraph gap in panel pixels. At zero the next paragraph starts
one normal line below the previous one. A single line break inside a
paragraph never adds the gap. Reflow preserves the source byte offsets.
A forward turn extends the index on demand. Plain text and eager EPUB
layouts retain one end offset per indexed page. Streamed EPUB layouts
use a sparse index. Hosts can call `try_index_more` to look ahead without
moving or drawing. `try_page_at` locates a byte in the new index after a
font or geometry change. `try_go_to_page` selects an indexed page. These
fallible methods report storage, decoding and integrity errors.

`ab_glyph` rasterizes one outline at a time into temporary coverage data.
Gray8 blends this coverage into the frame. Mono1 rounds each glyph's
horizontal origin to the nearest pixel for consistent stems while keeping
the fractional pen position, kerning and line breaks. It inks samples at
40% coverage or higher, leaving existing black pixels intact where glyphs
overlap. The cutoff favors thin strokes in the bundled serif font. The
calibration cards use a 4 × 4 ordered dither for intermediate grays.
Neither path needs a second full frame. Pixel format affects only drawing,
so cached page breaks and progress remain valid across formats.

## Reflowable EPUB

Both hosts use `Publication::open` or `Publication::with_limits` with a
`ReadAt` source. Opening resolves the container and OPF, filters the spine
to linear XHTML documents and collects ZIP ranges, sizes, compression
methods and CRCs. It drops the temporary directory index. An optional EPUB 3
navigation document outside the spine supplies labels without decoding
chapters. Other labels default to chapter numbers.

`TextReader::from_publication` takes an `Rc<Publication>` and a zero-based
spine index. Both hosts use this streaming path. `go_to_chapter` jumps
directly. `try_turn` opens the neighboring item at a page boundary, skipping
empty documents without changing their indices. Going backwards across
chapters indexes the preceding item to find its last page. Page numbers,
byte ranges and indexing are chapter-local. Desktop `--page` walks forward
for whole-book page selection.

### Streaming one spine item

1. `EntryReader` reads stored entries or feeds raw DEFLATE from `ReadAt`
   in blocks of up to 4 KiB. Compressed input and expanded output use
   separate buffers. The heap-allocated inflater includes a 32 KiB
   dictionary. Each block updates the CRC and remaining size. The reader
   verifies both at the end of the entry before exposing its final block.
   Earlier pages can be displayed before a late failure is detected.
2. `Fragments` carries incomplete UTF-8, references and markup into the
   next block. `Walker` matches element names across fragments. `Flow`
   preserves pending whitespace, lists, preformatted text, heading styles
   and hidden elements. It never loads external resources. A heading or
   document title can refine the chapter label. Headings render at 1.35
   times the body size.
3. `Window` discards consumed text and heading ranges as layout advances.
   It retains up to 8 KiB behind the page start at refill. The paginator
   holds back the final grapheme of an unfinished window. If a page reaches
   that boundary, it refills and repeats layout with the same line breaker
   that handles contiguous input. This preserves wrapping across combining
   characters, CRLF and paragraph breaks. A single-window chapter can be
   reused during reflow through a weak reference.
4. `Pages` owns the visible text and line ends independently of the decoder.
   Failed reads leave the displayed page and position intact. The index
   keeps up to 512 page-end checkpoints and 32 recent page starts. When
   full, it drops alternate checkpoints and doubles the stride. Forward
   turns continue from the exact end. Older jumps resume layout at a
   nearby checkpoint and request the corresponding normalized text block.
   Without that block, decoding restarts at the beginning of the entry.

Restoring progress and migrating legacy saves use the same bounded decoder.
Callers explicitly requesting contiguous text can use
`Publication::open_chapter` for a complete `Section` or `Epub::load`,
`Epub::open` and `TextReader::from_epub` for a whole book and global index.
Those eager APIs allocate in proportion to the requested content.

### Memory limits

Use `Publication::with_limits(source, EpubLimits::embedded())` for a
constrained host. Override individual fields to match the device. Desktop
exposes the same preset via `--embedded-limits`. An explicit
`--chapter-limit` takes precedence in either argument order.

| Resource | Default | Embedded |
| --- | ---: | ---: |
| ZIP directory entries | 16,384 | 2,048 |
| Combined directory name bytes | 2 MiB | 96 KiB |
| Manifest items | 16,384 | 2,048 |
| Linear spine references | 4,096 | 512 |
| Expanded metadata per entry | 8 MiB | 256 KiB |
| Combined expanded metadata | 32 MiB | 512 KiB |
| Package strings | 16 MiB | 128 KiB |
| Navigation strings | 16 MiB | 128 KiB |
| Expanded XHTML per streamed chapter | 8 MiB | 8 MiB |
| Expanded XHTML for `open_chapter` | Chapter limit | Smaller of chapter limit and 64 KiB |

The [local tinyzip patch](../vendor/tinyzip/PATCHES.md) scans backward
with 1 KiB of stack scratch. Overlapping windows cover the full 65,535-byte
comment and the ZIP64 fallback search. Directory and manifest indexes use
sorted vectors. Each path is limited to 2 KiB.

The container, package, encryption and navigation XML use the chapter
decoder and incremental parser. The reader checks declared sizes before
inflating and verifies lengths and CRC at the end. Compressed input may
use up to 9/8 of the per-entry limit. The mimetype entry also has a
256-byte cap. The eager compatibility API shares its 32 MiB input budget
between metadata and chapters. Streaming has no cumulative chapter limit.

The package string budget counts UTF-8 bytes for titles, authors, layout
values, IDs, hrefs, references and resolved paths, including repeated
references. Navigation keeps only labels for spine paths, charges every
copy and falls back to chapter numbers if optional navigation fails.
Exceeding a required limit returns `EpubError::Limit`. Both profiles
allow 128 XML nesting levels, 8 KiB per partial markup token, 8 KiB of
open element names and 32 KiB of normalized text per page.

### Memory regression checks

Run `cargo bench --locked -p sinopia --no-default-features --bench memory`.
CI checks a 48 KiB host thread stack during ZIP discovery and measures peak
live Rust heap on the benchmark thread. Python 3 builds the fixtures before
measurement. The [benchmark](../platforms/desktop/benches/memory.rs) enforces
the following ceilings.

Opening a package padded with 240 KiB of stored or deflated data has a
96 KiB heap ceiling. The same ceiling applies to 7 MiB of padding under
default limits. Rejecting that package under embedded limits has an 80 KiB
ceiling. Opening a package with 2,000 extra resources has a 512 KiB ceiling.

The folder browser benchmark traverses 10 and 1,000 distinct small EPUBs,
including a backward page change. Each run must stay under 128 KiB of
live Rust heap, with at most 4 KiB of growth between runs. This measures
the five-file browser in isolation. The active reader, frame, and display
transfers require separate budgets. Metadata-heavy books can still reach
the package discovery limits above.

| Workload | Gray8 heap ceiling | Mono1 heap ceiling |
| --- | ---: | ---: |
| Cold pagination and rendering of 64 KiB and 4 MiB chapters | 512 KiB | 184 KiB |
| Cached resume and previous page after opening | 448 KiB | 120 KiB |
| Reverse chapter transition in a 128-chapter book | 576 KiB | 248 KiB |
| Uncached turn, Aa, switch to Sans, size and spacing reflow, including book open | — | 224 KiB |

Reading workloads include a 480 × 800 frame. Cached runs use separate
caches for each format. Peak heap can grow by at most 24 KiB between the
short and long chapters in each of the cold and reflow tests. Opening tests
isolate discovery. A host holding a frame during discovery must add its
cost. The benchmark excludes static font bytes, stack, allocator overhead,
filesystem pages and display buffers. On hardware, check task stack,
fragmentation, PSRAM placement and the largest free allocation. Reflow
and chapter changes can temporarily hold two readers.

### Storage-backed navigation

Attach a disposable `ReaderCache` with `Publication::with_cache`. The core
owns serialization and validation. The host chooses storage and capacity.
Without a cache the same reader streams directly from `ReadAt`.

- Text records are addressed by cache version, publication identity,
  linear XHTML index and 4 KiB normalized byte block. Boundaries round up
  to UTF-8 character boundaries. Each record includes its title, heading
  bitmap and end flag. Pages keep their original chapter-local offsets.
- The decoder writes blocks incrementally, including a prefix of the last
  block. This supports resuming partly read chapters. Only a successful
  ZIP size, CRC and XHTML check can mark the chapter complete. A cached
  block is checked against its own CRC and key. A cache hit trusts the
  publication's directory fingerprint without rereading the source payload.
- The sparse page index is checkpointed every 16 pages and at chapter end.
  Its key adds the layout version, font fingerprint, viewport, font size,
  margins and line gap. A matching layout restores its checkpoint table
  after measuring the first page. A style change can reuse text alone.
- On eviction, corruption or a read past a cached prefix, the reader can
  replay the archive once to recover decoder state and continue streaming.
  The cache does not serialize DEFLATE state. Progress records never
  reference a cache slot.

Each storage adapter maps text and indexes to separate fixed-size sets of
slots. Colliding records replace one another. `FileCache::open` uses 8,192
text slots and 128 layout slots of 6 KiB each in one seekable file.
`FileCache::with_slots` lets a filesystem host choose smaller budgets for
an SD card. Cache operations require no full directory scan or resident
table. A bare-metal backend can implement `ReaderCache` directly.

The web adapter uses 256 text slots and 16 index slots. Its page-local
map copies borrowed WASM bytes. Opting in stores Base64 records in a
separate localStorage namespace. When a progress write runs out of space,
the host can discard the cache and retry. Both adapters store readable
content locally and can operate without persistent cache access.

## Storage and local positions

The core exports three independent storage contracts. A platform chooses adapters
from `sinopia-storage` and supplies the storage location and save policy.

| Core contract | Available implementations |
| --- | --- |
| `ReadAt` | The core re-exports `tinyzip::Reader`. A byte slice implements it directly and `MemoryReader` owns archive bytes. The `filesystem` feature provides `FileReader` and `ReadSeekReader`. A device can implement `size` and `read_exact_at` itself. |
| `ReaderCache` | The `filesystem` feature provides `FileCache`. The `web` feature provides `WebCache` for a host-supplied byte store. |
| `ProgressStore` | `MemoryProgressStore` works with `alloc`. The `filesystem` feature adds `FileProgressStore` and the `web` feature adds `WebStorage` for a host-supplied Web Storage object. |

The local lookup key uses 64-bit FNV-1a. Plain text hashes its content.
`Publication::book_id` uses the title, author, spine length and each item's
expanded length and CRC in order. This survives renames and ZIP recompression
and can be computed before opening any chapter. XHTML edits can change it.

`ReadingPosition` stores a zero-based linear XHTML index and UTF-8 byte
offset in normalized chapter text. Plain text omits the index and counts
from the file start. Both hosts ask `Publication::saved_position` for the
starting chapter before layout. Desktop uses `try_restore_position` to
index through the byte. Web validates the offset and uses `page_at` during
incremental indexing. Reflow preserves the saved anchor until navigation.

Persistent adapters write `2:2:456` for byte 456 in the third spine item
and `1:-:456` for plain text. Earlier EPUB keys hashed chapter starts and
then the complete normalized text, excluding empty items. If a new key is
absent and the store contains old EPUB saves, the core can reconstruct the
old key in two passes, decoding one chapter at a time within the previous
32 MiB input limit. It maps the old chapter number to the spine index and
saves the result under the new key. A successful scan with no match records
the beginning to avoid repeating the scan. The original save stays intact.

The default filesystem adapter renames a temporary file beside the destination.
`FileProgressStore::on_fat` supports a single writer on volumes where
rename cannot replace an existing file. It syncs a staged record, rotates
the previous valid one to a backup and publishes the new record. A missing
or malformed primary falls back to the backup. This reduces the window
for losing a position without assuming atomic replacement on FAT.
Web uses one `sinopia:progress:<book-id>` key per book in localStorage.
Both hosts fall back to the previous Rustle locations for reads.
Malformed records are ignored. Reading continues if storage fails.
Each store is independent and the hosts never transmit positions.

## Library discovery and marks

The Mac host registers the active file with AppKit on successful book
transitions. Open Recent uses the same guarded path as Finder. The
system history is independent of the 64-entry shelf order and the
content-keyed position store. Adding an open file runs one confirmed
[copy](../platforms/desktop/src/library/import.rs) at a time. The worker
checks the reading key, compares direct neighbors, verifies the staged
bytes and publishes in the main folder without overwriting. It streams
the directory and counts regular EPUB and TXT files toward the same
16,384-file limit as the watcher. Hidden books count toward capacity.
Only visible copies qualify for reuse. Additional roots and subfolders
count toward the shared watch limits on rescan. A source can occupy
up to 64 MiB. Metadata and
comparison reads have a 2 GiB budget in addition to the text identity
and copy passes. Two 32 KiB buffers compare bytes. One EPUB decoder or
one fallibly allocated text buffer supplies the identity. Cancellation
is checked between entries, source reads, paired comparison blocks and
copy blocks, and before publication. A blocking read or text identity
pass can still finish. Normal quit
waits for the copy. A second quit can interrupt it before publication.

The Desktop [folder scan](../crates/sinopia-storage/src/library/folder.rs)
uses one directory stream and one package at a time. The main folder
and up to 16 additional roots share a breadth-first queue. A batch
handles eight directory entries or boundaries. The window combines
up to 16 batches and checks a 4 ms target between batches. A slow
package read or the final sort can take longer. Reconfiguration
cancels partial work. During a rescan the previous index remains visible
until the final bounded sort and merge. Recursive discovery skips hidden
directories and symlinks. The limit is 4,096 directories, 16,384 files,
16 MiB of watched path bytes and 1,024 bytes per EPUB metadata label.
Missing locations only use space left by current books. A full watch
vector of 16,384 five-byte file paths uses under 2 MiB in the host test,
excluding the book index, parser, directory queue, OS and allocator costs.

The visible idle shelf checks up to 32 metadata snapshots every half
second. The window suspends checks while reading, editing or targeting
a row. Mount changes and file stamps trigger a fresh scan. The manual
rescan remains available when metadata does not change. One local
record per primary path stores the additional folders and recursion
flag. Only the main folder receives imports and reader transfers.

[Local search](../crates/sinopia-storage/src/library/search.rs) matches
whitespace-separated terms using Unicode scalar lowercase. Each term
must occur within one field. The matcher uses constant scratch space
and does no normalization or accent removal. Desktop supplies the
in-memory folder rows, Web calls the same Rust through WASM on saved
metadata, and OPDS matches titles and contributors on the loaded page.

The [shelf query](../platforms/desktop/src/library/catalog/query.rs)
retains result indices, a selection and a cursor into the current
book’s locations. A nonempty query checks up to 512 locations per step
and checks elapsed time every 32 steps against a 4 ms target. Edits
discard the previous cursor. Explicit movement takes precedence over
restoring the old selection. Clearing the query restores the filtered
order in one pass without filesystem access.

Continue Reading keeps the 64 recent entries and up to 16,384 older
identities and text stamps in `library-continue-v1`. The backup
allowlist includes both files. Only the Continue Reading filter looks
for saves that predate this history. It copies up to 64 candidates per
tick. One worker checks EPUB position keys and, for loose TXT, up to
65,536 entries across the current and previous progress directories.
It reads up to 16 MiB per text file and 256 MiB in total. Leaving the
filter or rescanning cancels between files, records and 64 KiB reads.
The reader rechecks the actual book before using a position.

Marks are local to the host and independent of reading progress.
Desktop keeps separate favourite and finished sets and can recognize
unopened text files with the existing identity hints. Web stores marks
by book ID in IndexedDB independently of the saved file. The Kindle
filesystem host and Waveshare SD share [per-book records](../crates/sinopia-storage/src/library/marks.rs)
under `library/<BookId>.txt` in the state directory. A single writer
rotates the 31-byte records using the FAT helper. Clearing both marks
publishes an explicit empty set. Saved totals are read on request
without starting a reader session.

The [fluid desktop shelf](../platforms/desktop/src/library/shelf.rs)
uses host RGB pixels for artwork, text and controls. The window feature
enables `ab_glyph`, the same PNG and JPEG decoders as the SD host, and
the core location functions for percentages even without networking.
Fixed panels retain the shared five-row grayscale renderer.

The shelf schedules one visible book per worker, with no backlog. If
the path has disappeared or changed edition, it checks the next copy
when the row is still visible. The cache keeps the indexed path as its
key and shows the verified copy’s filename and size in Details. A page
has at most 16 entries and the cache holds up to 32 previews. A thumbnail
fits 384 × 576 pixels at four bytes per pixel. A scan, folder change or
manual restore clears the cache. Leaving a book invalidates its preview.
The [inspector](../platforms/desktop/src/library/reading.rs) checks file
identity and reads current position keys without migrating saves or
starting a session. EPUB source reads share a 128 MiB budget. A verified
save can require a streaming pass over up to 64 MiB of expanded spine
items followed by a passage lookup. Text previews read at most 16 MiB.
Cancellation is checked at EPUB source reads and between 64 KiB text
reads. A blocking read, in-memory text pass or image decode can finish
before cancellation takes effect.

### Footnotes and internal navigation

Desktop, Web and the Kindle and ESP32 filesystem readers enable the
portable core `references` feature.
The [chapter index](../crates/sinopia-core/src/epub/publication/references.rs)
observes the same normalized XHTML stream as the text reader. Images with
no alt text occupy zero bytes. Desktop reserves space for figures in
page layout without adding placeholders to saved text or sync positions.
Card readers carry local link ranges through
normal layout to paint underlines and skip unrelated taps. Missing range
hints allow a lookup. A hint alone cannot authorize a jump.

The [shared panel](../crates/sinopia-reader/src/notes.rs) can list the
first 32 visible text links. An uncached marker tap may scan the source
chapter for references and then the target document for a preview. Each
scan streams up to the configured chapter limit (8 MiB by default), plus
bounded package metadata. The [extractor](../crates/sinopia-core/src/epub/publication/references/preview.rs)
finishes the target scan to validate the checksum and reject duplicate
IDs. Synchronous scans allow cancellation between requests. Long previews
page from memory. Each layer retains at most 8 KiB of preview text and
up to 12 nested links with a 4 KiB string budget. The panel allows four
prior layers. Previews outside the linear spine have no save destination.

The framebuffer panel uses the regular body face, its scaled height and
the book's line gap. A sheet that would occupy more than two thirds of
the screen expands to a full page. Opening or resizing measures the
bounded preview synchronously and indexes its page starts as 16-bit
UTF-8 byte offsets. Only the active preview needs this index, at most
8,192 offsets in the one-byte-per-page limit. Page turns wrap just the
visible text. Single-page notes without links or an excerpt indicator
use the space otherwise reserved for the footer.

An adapter suspends reading while the panel is visible. Dismissal leaves
the reading anchor and turn count intact. An explicit jump uses the host’s
existing passage restore path. The return trail is local to the open book.
Web renders the extracted text and controls in a native dialog without
injecting markup or requesting external links.

One [Desktop worker](../platforms/desktop/src/progress/references.rs)
reopens the current book under the inspector’s read budget, checks its
identity and streams one chapter through the checksum. Changing chapters
or dropping the view cancels at a source read. The last blocking read and
buffered decoder work may complete. Desktop requests 64 references in
source order and formats up to eight visible rows. Only the legacy
full-list API caps the chapter at 512 items. A window retains at most
512 results plus an active link, with a 256 KiB result string budget,
2 KiB per URI and 192 bytes per label. Seeking inside a nested image
link may replay the chapter once. An uncached click can synchronously
scan the source chapter.
The first contents request reads package and navigation metadata under
the book limits. It retains at most 4,096 destinations and 512 KiB of
strings. A fragment selection can synchronously scan a full target chapter
to reject duplicate IDs and check the checksum before restoring a passage.
These operations keep metadata and decoder buffers in addition to the
label budgets. An unavailable index leaves plain reading usable.

The optional `illustrations` feature keeps up to 64 figures and 128 KiB
of inline SVG in the sliding chapter window. A first asset can require
a manifest lookup under the package limits. An image-only XHTML chapter
has a layout boundary at byte zero. Text searches still see empty text.
Desktop fits up to four previews on a page, decoding one asset at a
time from up to 4 MiB of encoded data. A page change may finish these
synchronous decodes before the next input. Repainting the cached map
in the Desktop regression test allocates zero additional Rust heap bytes.
This excludes first decode, retained tiles, frame, stack and OS buffers.

Desktop uses `resvg` only with the window feature. The static SVG reader
accepts up to 256 KiB, 4,096 nodes and 32 levels, and rasterizes to a
longest edge of at most 1,536 pixels. It disables image resolvers and
rejects scripts, filters, resource references and nested documents.

The illustration viewer decodes one image on demand under the artwork
limits below. It samples that raster directly into the viewport even at
16×. Decoding and fragment resolution finish before the next input.
The host keeps the reading view hidden for the entire overlay, including
the transition from the links list into the viewer.

#### Desktop notebook

The [selection adapter](../platforms/desktop/src/progress/passage.rs)
uses shared word boundaries. Extending past the visible page can require
one synchronous scan of the chapter through its checksum. It keeps at most
131,080 normalized bytes around the fixed word, plus the prior window
during replacement and the decoder. A successful page crossing saves
one jump. Editing a note hides the reading session until dismissal.
The RGB window tints the line boxes supplied by the same layout as the
portable underlines. Headless text exports are unaffected.

The [notebook store](../platforms/desktop/src/notebook.rs) keys rows by
book ID, chapter and start/end bytes. It permits 4,096 additions within
8 MiB per book, reserving room for device imports. A read can hold the
encoded and decoded records together. Edits reread under a lock and
reject stale snapshots. A local edit replaces one file. Changing the
32-mark exchange list first stages the complete new notebook. On recovery
the matching device snapshot identifies a committed edit. A third,
ambiguous snapshot requires review. Reviewed device removals can leave
full quotations and notes in local-only rows.

The [shelf notebook](../platforms/desktop/src/library/shelf/notebook/scan.rs)
copies up to 64 catalog locations per tick, allowing 8 MiB for paths and
titles. One worker discovers up to 65,536 directory entries and reads
one notebook at a time. It filters before staging matches in a private
temporary file. On Unix it checks that the file has no remaining name
and sets permissions to 0600 before writing. Each result has a 32-bit
offset and shares book metadata. The result budget is 512 MiB on disk
or 1,048,576 matches. The display cache holds up to 72 entries. Paging
reads a bounded window synchronously. Plain book matching allows 16 MiB
per file and 256 MiB per scan. Legacy EPUB quotations use the inspector
budgets and allow 8 MiB of recovered text per book. Closing or editing
the query cancels between directory entries, books, source reads and
individual matches. The current book load can finish first.

Mac export streams the completed snapshot through a 64 KiB buffer and
flushes and syncs a temporary Markdown file beside the chosen destination
before publication. The shelf worker reads one row at a time through
an independent cursor on the immutable result set. It checks cancellation
between rows. The live Notebook owns the staging name and checks the
destination revision before publishing. A blocked write may finish after
cancellation. Creation and publication still run on the window thread.
The 1,024-entry cancellation test keeps encoder heap below 256 KiB,
excluding the result snapshot, index, stack, UI, OS and filesystem.
Open-book export remains synchronous to recover old captions from the
corresponding chapter.

#### Mac notebook recovery and profile backups

The [recovery worker](../platforms/desktop/src/window/macos/preservation/notes.rs)
uses the same bounded ID discovery as the shelf. It checks cancellation
between books. Only one comparison is live. It retains two notebook
snapshots of up to 8 MiB each, their decoded entries, shared records and
up to 8,288 distinct positions. One step may decode a whole book. The
Mac sheet presents three versions at one coordinate. Confirmation builds
one output within normal notebook limits, checks all original records
under the notebook lock, archives their bytes locally and rechecks before
publication. The shared list remains the commit witness. Cancellation
ends before the confirmed write starts.

The [backup worker](../platforms/desktop/src/backup.rs) maps settings,
library state, progress, statistics and position recovery to logical
archive paths. [Allowed records](../platforms/desktop/src/backup/profile.rs)
are the same on export and import. One scan visits at most 65,536
entries, retains at most 32,768 file records with names up to 512 bytes,
and processes at most 1 GiB in total and 128 MiB per record. It checks
cancellation between entries and 32 KiB blocks. A filesystem call or
bounded sort can finish first. The worker retains metadata and two
transfer buffers. A restore also needs staging space for missing files.

The V1 archive is unencrypted. CRC32 detects accidental damage. Use
trusted backups only. Export checks the inventory again before publishing
a new file. Restore checks the entire archive, compares existing records
byte for byte and blocks on conflicts or extra profile data. Confirmation
repeats verification, stages each new file beside its target and publishes
without overwriting. A failed commit attempts to remove only unchanged
files from that transaction. A crash can leave a partial profile. Repeating
the restore accepts identical files. The host prevents normal quit during
publication and asks for a restart after a successful restore.

#### Artwork

The [artwork decoder](../platforms/desktop/src/library/artwork.rs) accepts
up to 4 MiB of compressed still PNG or JPEG artwork, 4096 pixels per side
and 8,388,608 pixels in total. Decoded pixels take up to 32 MiB before
resampling. These limits exclude codec scratch space, metadata, fonts,
the framebuffer, thread stack and OS buffers. The desktop host stores
the layout in `library-view-v1` and up to 128 named collections and 8192
memberships in `library-collections-v1` alongside the recent list. Edits
compare the previous record under a file lock before publishing.

The shared [shelf actions](../crates/sinopia-device/src/shelf.rs) cache
marks for five visible rows. Find checks the remaining rows and up to
one new five-file window per Select. It skips unavailable identities,
unreadable marks and copies of the starting book. The original selection
stays visible until a match. Back drops the candidate without reopening
the reader. The candidate takes the one directory handle. After cancelling,
a later page turn may walk earlier filenames again. There is no bound on
directory entries skipped by the file filter. The five-file limit applies
to EPUB package reads, independent of directory size.

## Reading statistics

The [portable overview](../crates/sinopia-statistics/src/overview.rs)
combines one saved summary per book ID. Desktop walks session files,
Web enumerates local history keys, and the two filesystem devices read
cumulative records. Hosts choose the work per step and when to stop.
The overview excludes unsaved changes. A book view can also show the
current opening in memory. Only the host supplies calendar dates.

A statistics screen covers the reading page once. Switching between the
book and the current session keeps that page hidden. The reader resumes
at the same anchor with no additional turn. The shelf summary operates
without opening a book. See the [statistics guide](../crates/sinopia-statistics/HANDOFF.md)
for retention, recovery and per-step limits.

## Private shelf over Tailscale

The [publisher](../tools/tailnet/share.py) stages a trusted Web build
and explicitly selected EPUBs in a temporary directory. It reads books
in 64 KiB chunks, checks the ZIP directory without extraction and serves
only exact routes. The computer provides Tailscale Serve and TLS. Web
uses a same-origin JSON catalog. Desktop OPDS uses an Atom feed over
the same snapshot. Neither protocol exposes the source directory.
The device workflow uses the existing checked desktop importer. It
changes no firmware dependencies or reading commands.

The [desktop resolver](../platforms/desktop/src/networking/tailscale.rs)
uses ureq's unversioned connector interfaces to validate the actual
address list while keeping the HTTPS hostname intact. When updating
ureq, rerun the restricted client tests and check that the connector
consumes that list without a second lookup. See the
[setup guide](tailscale.md) for live validation limits.

## Browser adapter

`sinopia-web` compiles to `wasm32-unknown-unknown`. The build script runs
`wasm-bindgen` and stages the module, JavaScript bindings, sample, font
license and UI under `target/web`. Only the static site is served. The
browser reads files locally. For plain text, JavaScript validates UTF-8 and
keeps the original string for reflow. For EPUB, JavaScript passes the archive
to `EpubBook` once. A `MemoryReader` retains the compressed archive in
WASM. The host requests a new layout on geometry or typography changes.

The host requests a frame at twice the CSS dimensions and uses Gray8
coverage as Canvas alpha over the selected page color. A hidden text
equivalent exposes the visible source range to assistive technology.
The plain text sample's title and illustration occupy an extra first-page
inset. Rust handles all body text rendering.

The chapter picker can jump without a whole-book page count. After painting,
the browser indexes up to eight pages per task, checking a six-millisecond
deadline between pages. Replacing the book, chapter or layout invalidates
pending callbacks before they can access WASM. The slider becomes available
once the chapter total is known. Resize and typography changes
replace the WASM reader, explicitly free the previous instance and use the
current source byte to restore the passage. Changing colors only repaints
the existing pixel snapshot.

The [browser library](../platforms/web/public/books.mjs) stores a file
only on explicit add. Metadata and file changes share a transaction.
Titles and filenames are display labels. The same Rust book ID keys
positions, library entries, preferences and statistics independently.
Listing recent books reads metadata only. A browser can refuse storage
and the current book remains readable.

The browser passes reading events to the portable statistics session.
Automatic samples wait for deliberate navigation. A book switch ends a
session, while reflow can replace the WASM reader without restarting the
clock. Dialogs, reading settings, hidden tabs and pending restoration pause
the visible interval. Session checkpoints are cumulative and bounded to
64 recent sessions per book. Concurrent tab conflict detection is best
effort. A crash can lose time since the last checkpoint.

The [dictionary adapter](../platforms/web/public/dictionary.mjs) reads
256 KiB chunks and checks up to 1,024 index records before yielding.
The file limits are 8 KiB for metadata, 8 MiB per index and 32 MiB
for definition data. Up to four sets live in the tab. A 64 MiB cap on
combined file sizes includes the pending import and any source being
replaced. Offsets, temporary buffers, the reader and browser overhead
are additional. Removing a source or leaving the page frees its WASM
dictionary. Closing the dialog cancels an unfinished import.

## Shared filesystem reading tools

The Kindle `filesystem` and ESP32 `sdcard` features enable
[`sinopia-device`](../crates/sinopia-device/src/lib.rs). Both use one
menu and draw into the reader's frame. Each adapter maps gestures and
forwards reading events after successful presentation. The portable
reader still builds without filesystem services or a clock.

Both hosts borrow their reading fonts from static storage. Aa uses
the primary UI face even while Sans is selected. The shared
[catalog](../crates/sinopia-device/src/typography.rs) scales the margins
and gap on resize while both match the proportional defaults. Once
customized, they remain at their chosen pixel values.

After presenting a changed layout the host saves the legacy size, then
a [supplementary record](../crates/sinopia-device/src/typography/records.rs)
under `typography/<BookId>.txt`. It holds the book ID, stable face key,
size, margin, line gap and checksum. Basic records fit in 52 bytes.
Extended layout records take 64 bytes. Version 2 uses one byte per basic
setting. Version 3 uses a shorter built-in face key to fit 16-bit settings
when one exceeds 255 pixels. Readers still accept versions 1 and 2. Each file has
its own backup. The two writes are separate. An interruption can leave
only the new size. If the supplementary record is missing or its size
disagrees, the legacy size wins with Serif and proportional spacing.
If a saved layout cannot fit, retry the primary face at the saved size
and then the profile default, without overwriting the saved preferences.

Each book has one undated cumulative record in `statistics/<BookId>.txt`
under the state directory. The tracker counts a session after the first
turn or millisecond of activity. It caps idle time at five minutes, pauses
for the shelf and menus, and checkpoints changes on turn, hide and close.
An abrupt shutdown can lose time since the last checkpoint. The single
writer rotates a backup and staging file with at most 63 bytes per record.
On write failure, the current totals stay in memory until a retry or book
switch. Unavailable calendar dates are shown as such.

The [dictionary loader](../crates/sinopia-device/src/lexicon.rs) accepts
StarDict 2.4.2 or 3.0.0 with 32-bit offsets. Legacy slots have priority.
At lookup or a dictionary count request, inspect up to 128 entries in
`Dictionaries/` and at most eight direct subfolders. Keep four candidate
paths, skip links and hidden names and check directory stamps before reuse.
A single set opens directly. Only the selected set holds file handles.
Close the metadata before opening the primary index, data and optional
synonym index. See [file limits](dictionaries.md#files-and-limits).

Validation checks 64 records per poll on devices. The first cold open is
cancellable between batches on ESP32. X4 samples controls on their
normal timer and yields at least every 32 batches. The synchronous
Kindle simulator completes validation before the next command. A lookup
bounds decompression to 64 intersecting DictZip chunks and 128 KiB of
raw entry text. One matched entry is normalized in place. Its definition
pages are laid out as visited. A blocking file read or a single lookup
cannot be interrupted by a new input.

Multi-batch dictionaries can leave one disposable checkpoint per slot.
Dismissal closes all handles and can retain one serialized index in memory.
Reopening checks stamps, metadata, index samples and cache integrity. A
missing or rejected cache falls back to validation. Sampling does not
guarantee detection of edits that preserve timestamps, lengths and sampled
bytes. Sources must be stable during use. Installing a new set requires
no writing to a dictionary's source files.

The [host parity test](../platforms/desktop/tests/device_parity.rs)
exercises both adapters at 800 × 480 Mono1 with 24 px type. Its separate
250,000-entry fixture with an 8 KiB definition used 40,021 additional
peak Rust heap bytes here, below a 48 KiB regression limit. The controller
occupied 432 inline bytes on this host. The heap measurement excludes the
open reader, font, 48,000-byte frame, fixture generation, stack, OS buffers
and hardware resources. Measure ESP32 stack and heap on the board.

## Touch input and visible targets

[Shared Rust](../crates/sinopia-core/src/touch.rs) classifies one contact
in framebuffer pixels on release. A hold takes 500 ms. A swipe needs at
least one tenth of the short side and twice as much motion along its
main axis as across it. Ambiguous drags have no effect. Hosts supply time,
scale coordinates, cancel interrupted contacts and own native event handling.
The simulator checks that a release belongs to the same outstanding input
request as the press. It ignores synthesized mouse clicks for 600 ms
after touch and new touches for 600 ms after a successful click. This avoids duplicate
activation but can also suppress a rapid switch between input devices.

Route input to the frontmost panel first. A missed control never turns a
page. [Shared rows](../crates/sinopia-core/src/controls.rs) map directly
to visible list indices. Aa targets the draft row and then uses normal
reader commands. A page turn follows the same acknowledgement, statistics
and save path as a button. BookOrbit uses the menu layout returned by the
last successful render, including wrapped details and scroll offsets.
No second hit map is allocated for the SD screen.

For lookup, the [text renderer](../crates/sinopia-core/src/text.rs)
binary searches visible line tops and replays the pen on one line.
The [dictionary](../crates/sinopia-core/src/dictionary.rs) segments at
most the visible page and keeps the selected byte range while validation
runs. This uses the existing line and glyph metrics. It does not build a
per-word index or scan the entire chapter. The Web adapter supplies the
same coordinates through WASM. Physical touch controllers, calibration
and board interrupts remain separate host work.

The [dictionary view](../crates/sinopia-core/src/dictionary/view.rs)
borrows the word and its context from that page. Hosts supply the line
measurement, wrap width and visible row count. Compact and native views
checkpoint visited page starts as byte offsets, up to 4,096 offsets (16 KiB).
Drawing and turning normally measure only the current page. If allocation
fails or the cap is reached, wrapping resumes from the last checkpoint.
Changing layout resets the checkpoints. Paging incurs no file reads. The desktop source list and Paperwhite tabs reuse the selected
range when restarting lookup. Paperwhite and X4 Pro share the slot snapshot,
index lifetime and validated word selection for a highlight draft. Passing
that draft to the editor keeps the reading clock paused until dismissal.

## Interactive device simulation

The desktop [simulator example](simulator.md) uses the existing test
dependencies to run the SD session or Kindle filesystem library on a
private directory. A script, a native replay and a human at the keyboard
all enter the same [adapter dispatch](../platforms/desktop/examples/simulator/main.rs).
No production host dependency changes. A script can refuse a presentation
before it writes a frame. The window acknowledges only after softbuffer
accepts the frame. A failure stops the adapter before it reads another key.

The native worker waits on one frame at a time. Outside an editor it
drops extra button presses once eight inputs are queued. While editing,
it accepts up to 512 pending inputs. An overflow stops the simulator
with an error to avoid submitting a partial field. The host can retain the visible
and pending images in addition to the adapter frame and window surface.
Resizing scales the image without repagination. The SD loop completes
dictionary validation in batches before it consumes another key, so a
slow validation can delay Back. Host memory and timing do not predict
firmware heap, button latency or panel refresh.

### X4 Pro application

The [X4 Pro application](../platforms/esp32/src/x4.rs) owns the SD session,
one 48,000-byte Mono1 frame and the state of the reading loop. Both the
[desktop adapter](../platforms/desktop/examples/simulator/sd/x4.rs) and
the [S3 diagnostic](../platforms/esp32/firmware/src/diagnostic.rs) use
this application. Native window contacts produce virtual touch reports.
Page keys feed the button sampler. Scripted gestures can enter directly
after classification. The host still supplies menu shortcuts, a filesystem
and any BookOrbit UI.

The [virtual panel driver](../platforms/esp32/src/x4/panel.rs) streams
480 rows through one 100-byte buffer using the assumed clockwise rotation.
It requests refresh, samples BUSY at most eight times and requires a final
acknowledgement. A transport failure aborts the transaction. The poll limit
counts samples and gives no physical timing guarantee. The host reconstructs
the image in an extra 48,000 bytes. The diagnostic checks the row order and
injects a write error, stuck BUSY and a rejected acknowledgement.
Neither path advances the acknowledged passage on a failed draw. Reopen
the session after failed navigation because the reader may already have moved.

Suspension keeps the current page or overlay in RAM, pauses statistics
and ignores ordinary input. Wake reuses the frame and resumes accounting
only after acknowledgement. A rejected wake leaves the reader suspended
and permits another wake attempt. Opening a new process instead tests
the card's committed state. The [comparison procedure](simulator.md#try-sleep-and-wake)
separates these cases. The S3 diagnostic exercises no SD bus, actual
power transitions or GPIO.

The [two-boot replay](../platforms/esp32/README.md#persistent-virtual-reader)
uses `App::open` on a mounted FAT volume. A new card starts on the shelf
without recording a reading session. With a valid saved book, startup
opens that book and presents the saved passage first. Two independent
Xtensa processes share only the disposable flash image. The mount requires
a fixture marker and never formats the volume. This tests the filesystem
boundary without modeling an SD controller or a power cut during a write.

The [physical adapter](../platforms/esp32/README.md#physical-x4-pro)
keeps the controller probe, card inspection, bundled book, marked-card
trial and daily profile separate. Only two matching controller reads allow the QY display
profile. It streams portrait columns top first with controller padding.
A completed refresh and power-off acknowledge the page. The virtual panel
CRC still uses its original clockwise order. Compare physical wire bytes
after accounting for the orientation and extra gates.

The [marked-card trial](../platforms/esp32/firmware/src/offline.rs) and QEMU
share the test marker check, startup and button decoder. Inspection uses
one frame, one publication at a time and at most 8 MiB of charged reads.
The physical driver owns a single SDMMC mount. It never formats media.
The touchscreen build drains reports while suspended and falls back to
the two page keys on a bus failure. Power pauses the application in RAM.
Neither a suspended UI nor a retained e-ink image establishes deep sleep.

The [daily reader](../platforms/esp32/src/x4/daily.rs) is shared by
the [physical adapter](../platforms/esp32/firmware/src/x4_board/daily.rs)
and the [offline simulator](simulator.md#try-the-x4-pro-daily-firmware-controls).
The adapter supplies battery and light access and checks frame placement.
The board uses GPIO for identification and switches to SPI2 for display
writes only after both probes and initialization succeed. It records
transfer and panel time separately. It discards a pending touch report
after a successful repaint.

[Home](../platforms/esp32/src/x4/daily/home.rs) shows the current book’s
title, author and active totals. With no saved book the reader draws Home
before opening the shelf. The [portrait shelf](../platforms/esp32/src/sdcard/library/portrait.rs)
uses the selected layout for paging, drawing and hit targets. Home, menus and quick
settings share the retained overlay. Only a turn from an unobscured
reading page is eligible for differential refresh on `x4-fast`.
[Key sampling](../platforms/esp32/firmware/src/x4_board/daily/input.rs)
runs independently of panel I/O with one pending event and a requested
6 KiB worker stack. Only the reader task owns the panel and touch bus.

The portable EPUB reader locates JPEG and PNG artwork and reads the
payload on demand. The ESP32 SD adapter owns the optional `png` and
`zune-jpeg` dependencies. The base firmware and shared renderer need
neither codec. The [thumbnail path](../platforms/esp32/src/x4/daily/cover.rs)
caps input at 384 KiB, 1,600 pixels per side and 1,280,000 pixels total.
PNG rows feed one grayscale plane. JPEG preflight checks sampling,
coefficient storage and at most 16 scans, including progressive images.
The output is dithered to 144 × 224 Mono1. Home and its cache share one
immutable 4,032-byte thumbnail. Library caches only the visible window.
Cover list uses up to five thumbnails (20,160 pixel bytes), Cover grid
four and Compact list none for its eight rows. A page loads synchronously,
one decoder at a time. The next input can cancel a collection scan between
batches of five publications. Sorting and collection discovery first
read at most 128 EPUB paths with 24 KiB of names, rejecting overflow.
The ordinary card-order list streams larger libraries. Mounted discovery
counts eligible files during the same traversal of up to 64 directories
and 4,096 entries. The [shelf](../crates/sinopia-storage/src/library/shelf.rs)
uses that count only for the page label. Adjacent windows use the live
cursor, keeping each copy separately selectable. Other adapters may
still group copies. On the daily X4, opening Library loads list/grid
and order once per session. Only an acknowledged change writes
`/Sinopia/x4view.txt` with the small FAT record helper. A missing or
invalid primary record falls back to its backup, then list in card order.
The record contains neither filenames nor collection membership.

The optional UTC calendar rotates 64 checked daily records. A day is
recorded only with a plausible device clock. Opening Week or Month reads
at most 31 slots. Books holds a three-title window and advances the
all-books history by 16 directory entries per request. Back drops the
scan. Legacy per-title totals remain usable without dates.

Shared layout works in normalized text bytes. The X4 editor saves
independent margins, indent, spacing, weight and hyphenation in a
versioned record and accepts the older defaults. The [selection code](../crates/sinopia-core/src/selection.rs)
looks at one visible page at a time. The [device store](../crates/sinopia-device/src/annotations.rs)
keeps up to 32 local entries per BookId with a 96-byte UTF-8 excerpt per
entry. Reflow clips each chapter range to the current page. The manual
sync protocol exchanges the reading position only.

**Justification and hyphenation.** The core balances adjacent body lines
once per displayed page. It can move one word across each eligible break
and skips pairs over 512 bytes. The reversible shifts leave page boundaries
and source offsets intact. Drawing, selection and hit testing use the same
word spacing. The host can stop between pages.

With hyphenation enabled, the first EPUB language selects a set of
[offline patterns](../crates/sinopia-core/patterns/README.md). The host
build compiles them into about 262 KiB of read-only tables. Lookup only
examines the overflowing token, up to 64 bytes, using fixed stack arrays
and no heap allocation. Streamed layout waits for up to 68 bytes of
lookahead at a decode boundary. The language and pattern version enter
the page index key only when hyphenation is enabled.

**Cover stack safety.** The original, grayscale buffer and decoder are temporary. The X4 reader
has a 48 KiB task stack. Keep the decoder tables on the heap and finish
construction before parsing the JPEG headers. On Xtensa, overlapping
the constructor and nested Huffman parser frames can exhaust the stack.
The [tailnet build](../platforms/esp32/tailnet/build.py) checks individual
frame sizes. Hardware stack measurements still matter for the full call path.
These figures exclude decoder scratch, ZIP, book and display buffers.
The board skips decoding below 2.5 MB free external memory or a 1.6 MB
contiguous block. These thresholds are provisional until measured.

**Opt-in diagnostics.** The [recorder](../platforms/esp32/src/x4/daily/diagnostics.rs)
only enables writes when the complete `/Sinopia/x4diag.txt` flag is present.
The reader holds up to 32 typed samples. It flushes a batch at capacity,
on startup, when toggled and after the sleep save, before releasing the
card. The first touch fault and first save failure per session or after
clearing history also trigger a flush so evidence can survive a reset.
The recorder drops a failed batch and flags the loss for the current
reader session. It never changes the result of an ordinary save.
No background writer, new clock source or radio session is needed.

The [card store](../platforms/esp32/src/x4/daily/diagnostics/store.rs)
uses two generations in `x4log0.bin` and `x4log1.bin`, at most 7,319 bytes
each. A normal 32-sample write adds 677 bytes plus a 12-byte header
when a segment starts. A generation must hold at least 256 samples before
it can replace the older segment. A CRC binds each batch to its generation
and offset. On interruption, reading stops at the last complete batch.
A clear marker prevents an interrupted deletion from reviving older data.
Append scans at most one segment in 1 KiB blocks. Snapshot scans both
once and combines the latest 256 records including the in-memory tail.
These synchronous operations finish before accepting another input.
Only an explicit [export](usb.md#export-diagnostics) opens the serial port
for retrieving a snapshot. Input polling permits cancellation between
packets. The panel never needs a second full framebuffer for diagnostics.

The [daily soak](../platforms/esp32/tests/x4_daily_soak.rs) uses the
desktop benchmark’s `allocation-counter` crate as a host test dependency.
It compares live bytes and blocks after each cycle, checks the high water
mark relative to the first boot and requires a zero balance after drop.
It excludes stack, allocator overhead, other threads and peripheral
drivers. The firmware contains no allocation counter.

A menu retains the acknowledged page and pauses reading time. Settings
and navigation reuse a single extra 48,000-byte frame with a 3,024-byte
text surface. Jumping to another menu avoids a full page repaint in
between. On a sleep request the shared reader retries outstanding writes
for the acknowledged passage and type, checks the selected book and
saves any changed light levels. Failure opens a warning. On success the
daily reader reuses its 48,000-byte page surface for the final sleep image.
Book cover uses the active publication and the Home decoder limits. The
CRC of up to 384 KiB of encoded artwork identifies one disposable cache
at `/Sinopia/jacket.bin`. A hit avoids decoding, dithering and rewriting.
Custom image reads `/Sinopia/sleep.bin` or the last verified backup. Each
file has a 12-byte header and 48,000 packed pixels. Reads check lengths
and CRC in 960-byte blocks. A missing or damaged image falls back to
Minimal. The host drops the reader and retains just the prepared frame.
The board checks unmount, releases the peripherals,
displays the sleep screen and arms Power on GPIO3. GPIO1 holds the
battery latch high from startup through deep sleep. The daily host maps
the GT911 Home report separately from held Previous before combining
touch and key input. Wake and rejected sleep
both reopen the card. The simulator recreates the reader on Wake, with
no physical rail, battery or timing model.

### Check progress on the X4 Pro

The opt-in `x4-connected` board profile may depend directly on
`sinopia-kosync` for seekable EPUB matching and bounded request handling.
This keeps the protocol out of the base adapter and the desktop HTTP
runtime out of firmware. Only the ESP-IDF host owns the radio and TLS.
The [review worker](../platforms/esp32/firmware/src/x4_board/daily/review.rs)
accepts one explicit request at a time. It owns the one-use form and
compares the open file against the returned passage without applying it.
The board keeps polling input and cancels and joins outstanding work
before leaving the review or unmounting the card. Ordinary opens, turns
and wakes never start the radio. The offline build omits the transport.

The same exclusive worker checks settings independently of a book.
An OPDS test parses only the root feed. A KOReader account test accepts
only the configured service's canonical login GET and returns the form.
Standalone Tailscale sign-in uses an empty peer selector, stops at the
authenticated map and releases the station. It never opens service TLS.

The same exclusive worker runs catalog requests. `sinopia-reader/opds`
uses the no-std XML tokenizer already used for EPUBs to limit Atom
memory and reject destinations outside the catalog. The host pins the
origin, frames HTTPS and streams acquisitions to staging files. The
catalog form and profile are separate from the progress account. A
download is published only after transport teardown and EPUB validation.

### Connect on a virtual card

The desktop package enables `window` and `networking` by default so the
simulator can offer BookOrbit at first launch. The host owns HTTP,
credentials and the per-card address. Launching the app never initiates
a connection. Explicit `--bookorbit` automation may read shell accounts.
An in-app origin or remembered address cannot. The window-only build
remains available with `--no-default-features --features window`.
Portable and firmware package defaults are unchanged.

The [coordinator](../platforms/desktop/examples/simulator/connected.rs)
intercepts Connect at the input iterator. The adapter sees end of input,
closes its history and drops all open reader state. Only then may the
host list saves, import an EPUB or replace a position. After a successful
handoff the adapter resolves the exact published path, reloads progress
and acknowledges a fresh page before recording the book as recent. No
device crate depends on an HTTP stack. The simulator menu runs on the
worker, with one extra device-sized frame while the reader is closed.

The catalog retains one bounded page. Device validation uses the
[desktop importer](networking.md#stage-an-epub-for-kindle-or-the-esp32-s3-reader).
The saved book chooser scans at most 256 entries and 64 EPUBs, reading
one package at a time. The field editor limits search to 32 bytes,
server addresses to 160, usernames to 256 and passwords to 512. The host
forwards text only while editing and masks password fields.
The [review session](../platforms/desktop/examples/sync/session.rs)
is shared by the CLI and simulator. [Manual review](../tools/koreader/kosync/HANDOFF.md#desktop-and-simulator-manual-review)
checks file identity and a full checksum before changes. It polls for
cancellation between reads. FAT uses embedded EPUB limits, including
64 KiB per collected chapter for optional TSV maps. Blocking I/O and
repeated scans can delay shutdown. A file handle and checksum detect
ordinary edits but cannot prevent concurrent writes.

The [integration test](../platforms/desktop/tests/connected_statistics.rs)
restores a passage to a virtual card, opens the shared X4 application,
rejects a wake and a turn, and checks undo after shutdown. The host still
provides transport. This test cannot exercise the board radio or TLS.

## Offline reader exchange

The Desktop shelf remembers one selected state folder for each reader.
On Unix a reconnect must match the canonical path, filesystem and inode.
The user must keep the reader closed and its volume mounted while copying.
Only explicit confirmation can change a reader file. The active review
is discarded on a folder change. File publication is atomic per item.

The reader exchange worker handles one review at a time. A book scan
checks up to 4,096 direct entries on the reader. On Desktop it follows
the shelf's watched folders and recursion preference, with limits of
16,384 entries, 4,096 directories and 16 MiB of directory paths. The
worker opens one directory iterator at a time and checks cancellation
between directories. Each side allows 512 EPUBs, with 2 GiB
of reads per pass and 64 MiB per archive. It checks cancellation at
entries, pages, decoder reads, 32 KiB copy chunks and publication.
The worker retains bounded title and identity lists and verifies one
book at a time. Position review uses the shelf’s bounded text scan per
saved anchor. Passage exchange holds three snapshots of up to 32 marks.
The local passage history includes the reader type, canonical path, Unix
filesystem and inode where available, and folder creation time where
supported. The reader files contain no hardware identifier. Earlier
path-only records cannot authorize deletions. A confirmed change settles
any recoverable pending notebook transaction under the notebook lock
before updating the shared marks.
Statistics review scans at most 16,384 entries, retains up to 4,096
changes and repeats the scan before applying them. History cancellation
takes effect between entries or individual book writes. A filesystem
call already in progress may still finish.

New outbound X4 EPUBs keep their exact bytes. Desktop prepares a grayscale
PNG alongside the staged EPUB when the original cover exceeds 480 × 800
or 384 KiB and fits the Desktop artwork decoder limits (4 MiB encoded,
4,096 pixels per side and 8 Mi pixels). It preserves aspect ratio and checks
cancellation between resize rows. Only one cover is decoded at a time, with
up to 32 MiB of decoded pixels plus codec scratch. The PNG is at most
480 × 800 and 384 KiB. Desktop publishes this disposable file before the
EPUB, so an interrupted transfer can leave a complete cache without a book.
Library, Home and Book cover sleep mode look up the PNG by BookId and the
declared cover's ZIP size and CRC, then fall back to the embedded cover.

The selected EPUB is authoritative for position validation. Desktop
rechecks the book stamp and both positions before publishing a reviewed
anchor. X4 uses the FAT backup rotation. Kindle and Desktop use guarded
replacement. A Desktop recovery record blocks position exchange until
resolved. KOReader agreements stay scoped to their own account, server,
protocol and file fingerprint.

Passage reviews compare two stores with the last shared coordinates
for this book, reader choice and canonical folder. Captions stay local.
The shared record advances after both sides succeed. History snapshots
are cumulative. Desktop records each imported folder's slot locally.
Local sessions keep their dates and IDs. See
[statistics storage](../crates/sinopia-statistics/HANDOFF.md).

Inline EPUB formatting uses a fixed stack of 128 inherited style values.
At most 4,096 bytes of simple inline declarations are interpreted per
tag. Script placement shares metrics with wrapping and selection, preserving
the normalized text used by saved positions and sync.

## Kindle simulator

The optional [filesystem host](../platforms/kindle/src/filesystem.rs)
uses a five-file EPUB window. It saves the last four displayed book IDs
in a 64-byte maximum record. On the next launch, resolving recent IDs
can inspect every package once, retaining up to four promoted paths.
The remaining files keep their native order. The shelf hands a checked publication and
its one frame to the reader. The host saves the position and typography by
book ID after successful presentation. The portable adapter still builds
without filesystem support. See the [simulator guide](../platforms/kindle/README.md)
for controls and on-device prerequisites.

The [foreground executable](../platforms/kindle/device/README.md)
maps ARM32 evdev contacts to the same input interface. The external
launcher path streams Gray8 to FBInk. The PW5 KMC path uses the installed
KOReader FBInk for detection and refresh and writes visible rows to
`/dev/fb0`. Both wait for helper success before acknowledging presentation.
Only the ARM Linux example needs the `evdev` dev dependency for touchscreen
capability queries and exclusive access. The KMC script handles GUI stop
and recovery. Host tests simulate the services, display and input stream.

## ESP32-S3 adapter

The [sample](../platforms/esp32/src/lib.rs) uses the same `Publication`,
`TextReader` and Mono1 frame as desktop. It borrows a flash-resident EPUB
and font, uses embedded limits and checks a volatile progress round trip.
A callback marks allocation, open, layout and render without adding ESP-IDF
dependencies to the engine. The [firmware](../platforms/esp32/firmware/src/main.rs)
checks the pixel address and samples the two heaps and main task stack.
The headless build releases the frame after verification. A separate Cargo
workspace keeps Xtensa, the SDK and its FFI out of stable host builds.

The optional [display driver](../platforms/esp32/src/waveshare.rs) implements
`Display` for the 800 × 480 SSD1677 on the Waveshare ESP32-S3-ePaper-3.97.
It checks the PMIC, powers the panel, writes both RAM planes, waits for a
complete BUSY cycle and sleeps the panel before cutting its supply.
The [ESP-IDF bus](../platforms/esp32/firmware/src/board.rs)
owns GPIO, SPI and I²C. The same driver runs against a recording bus in
host tests. Full refresh is synchronous and requires no second framebuffer.

The ESP32-S3 reader firmware keeps one streaming reader and frame on the main
task. A separate task samples all three side keys every 10 ms and sends
debounced button events through a channel with one pending slot. Only the
main task accesses the book, framebuffer and display. It maps each gesture
using the current menu state when dequeuing it. The shared screen draws
the page and any type menu into the same 48,000-byte buffer. A visible
change triggers one full refresh. Page and size limits cause no refresh.
The button task keeps sampling during the refresh.

The [SDMMC mount](../platforms/esp32/firmware/src/sdmmc.rs) outlives the
[card session](../platforms/esp32/src/sdcard.rs). The session opens the
EPUB with `ReadSeekReader<File>` and embedded limits. It restores directly
at the saved spine item using the card's typography. After a displayed
page turn the session saves `ReaderScreen::anchor()`. Reflow preserves
that exact byte even when the visible page starts earlier. A successful
reflow saves typography and leaves progress alone. A missing card or failed startup
discovery selects the read-only sample.

The card stores the last displayed book ID separately from the filename
hint. Boot verifies the hint against the ID when available. A mismatch
can require checking every package in the directory, one at a time.
The library caches up to five resume markers for the current window.
Opening a book verifies its saved source anchor.

A long middle press opens the [library](../platforms/esp32/src/sdcard/library.rs)
on the current file. The shared [`EpubShelf`](../crates/sinopia-storage/src/library/shelf.rs)
builds a fresh `Scan` for at most five files in directory order. It uses
the same library rows and copy grouping as the desktop folder scanner
within that window. It keeps one directory cursor with one filename of
lookahead. No global list of IDs, paths or page offsets grows with the card.
The cursor advances sequentially. To find the current file or go back,
the browser can walk earlier filenames again. Only the destination window
needs package reads. Each publication is dropped before opening the next,
and displayed title and author fields are capped at 192 UTF-8 bytes each.

The shared list renderer reuses the reading framebuffer. The current reader
stays open until the replacement has loaded and its first frame has been
presented. This temporarily costs up to two readers during book selection.
Closing the library drops the window and directory handle. Browsing and
canceling never update progress or the last selection.

The [verification guide](../platforms/esp32/README.md) covers comparing a
UART capture against the desktop simulator and interpreting the readings.
Physical validation of the panel, buttons and SD slot and support for
system sleep are still pending.

## Dependency decisions

The drawing adapter is a candidate for a future experiment.

| Area | Decision and validation |
| --- | --- |
| Desktop | [winit](https://docs.rs/winit/0.30.13/winit/) handles events. [softbuffer](https://docs.rs/softbuffer/0.4.6/softbuffer/) presents CPU pixels. This avoids a system SDL2 installation or a bundled SDL build. Keep SDL2 as an alternative if input or window portability becomes a problem. |
| ESP32-S3 | [esp-idf-sys](https://github.com/esp-rs/esp-idf-sys) binds ESP-IDF 5.5.5 for the standard-library host, memory probes and ESP32-S3 reader peripheral access. |
| Drawing | Plain scanlines suffice for calibration. Evaluate an [embedded-graphics](https://docs.rs/embedded-graphics/) DrawTarget adapter when UI primitives are needed. Keep glyph coverage blending and physical refresh separate. |
| Fonts | `ab_glyph` with `libm` supports borrowed outline fonts and grayscale rasterization without `std`. Evaluate [rustybuzz](https://docs.rs/rustybuzz/) for shaping bounded runs. Measure peak allocations, glyph cache costs and cold/warm page times on the S3 before adding caching. |
| EPUB | `tinyzip` indexes stored and deflated entries. `miniz_oxide` expands DEFLATE data with a size limit and `crc32fast` checks each read. `xmlparser` supplies borrowed tokens and `percent-encoding` decodes local resource paths. |

## Boundaries to add with the first consumer

- **Device memory and seek latency.** Measure peak heap, stack and largest
  free allocation during ZIP discovery, page turns and chapter changes on
  the device. Compare warm and cold seeks, SD write volume and energy use
  at different cache capacities.
- **Power.** Introduce a power trait when the first board can wait for input
  and suspend safely after display completion. Let the device choose when
  to flush progress to limit flash writes.

Split out document, layout and rendering crates as those boundaries acquire
implementations.

## Next hardware tests

1. **Waveshare ESP32-S3-ePaper-3.97 first.** Verify the [board revision and wiring](https://docs.waveshare.com/ESP32-S3-ePaper-3.97).
   Check flash and PSRAM configuration before running the
   [full-refresh sequence](../platforms/esp32/README.md#full-refresh-on-the-waveshare-esp32-s3-epaper-397).
   Compare its UART dump with desktop, inspect orientation and polarity and
   record memory, render time and presentation time on hardware.
2. **Kindle alongside KOReader.** Identify the exact model, firmware and
   userspace ABI first. [KOReader's targets](https://github.com/koreader/koreader/blob/master/kodev)
   distinguish `kindlehf` from older builds. Test a standalone Rust binary
   under its own `extensions/sinopia` KUAL entry. Evaluate
   [FBInk](https://github.com/NiLuJe/FBInk) for presentation, including its
   licensing and packaging requirements before distribution. Verify screen
   dimensions, an explicit refresh, clean exit and normal KOReader launch.
3. **X4 Pro recovery and display.** Confirm the actual panel and board revision.
   [X4 Pro hardware notes](https://github.com/tuya/TuyaOpen/blob/master/boards/ESP32/XTEINK_X4_PRO/board_config.h)
   describe multiple controllers. [Rustmix X4](https://github.com/aimindseye/rustmix-x4-firmware)
   targets the C3. Do not assume its pins or partition layout apply to the Pro.
   Only the main session handles the physical reader, one operation at
   a time. For [routine app-only updates](../platforms/esp32/README.md#routine-x4-pro-updates),
   reuse the verified recovery baseline with explicit write permission.
   When establishing a baseline, check bootloader access, security state,
   [matching backups](../platforms/esp32/README.md#crosspoint-recovery-check),
   the separate SD backup and explicit permission. Rehearse recovery on
   equivalent spare hardware when available. If only a virtual rehearsal
   is possible, record that physical recovery is unproven. Two slots and
   an OTA selector alone do not establish automatic rollback. Review the
   actual bootloader against the [ESP-IDF OTA prerequisites](https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-reference/system/ota.html).

The desktop profiles use the published [Waveshare ESP32-S3-ePaper-3.97 dimensions](https://www.waveshare.com/product/esp32-s3-epaper-3.97.htm)
and reference [Paperwhite dimensions](https://github.com/dmellok/eink-screens).
Treat these as simulator defaults until each adapter reports its actual panel.

### X4 approval screen

The ESP32 SD reader uses the optional no-std `qrcodegen-no-heap` encoder
for validated Tailscale approval links. Version 6 bounds encoding at two
212-byte work buffers. The panel adapter draws modules into the existing
frame. No link is sent to a QR service, logged or saved.
