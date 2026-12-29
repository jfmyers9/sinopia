# Offline dictionaries

Look up a word on the current page without leaving your passage. Desktop,
Web, Kindle and the ESP32-S3 SD reader share the same Rust StarDict lookup.
The reader keeps the query on the host. A definition, a miss or a damaged
entry doesn't advance your reading position.

## Try two dictionaries

From the repository root, generate two small original dictionaries for
*The Tide Clock*. The first gives ordinary meanings and the second gives
story notes. For example, compare **Harbour** in the opening heading.
The [generator](../tools/dictionaries/README.md) uses Python 3.10 or
newer and refuses to overwrite an existing set. Pick a fresh output
directory for a rerun.

```sh
python3 tools/dictionaries/sample.py target/tide-words
cargo build --locked -p sinopia --no-default-features --example dictionary
target/debug/examples/dictionary check target/tide-words/dictionary.ifo
target/debug/examples/dictionary lookup target/tide-words/dictionary.ifo "Reader’s"
SINOPIA_DICTIONARIES="target/tide-words/dictionary.ifo:target/tide-words/dictionary2.ifo" cargo run --locked -p sinopia -- examples/the-tide-clock.epub
```

On Desktop, drag over **Harbour** and press **D** to open its definition
directly. On Mac you can also click **Look Up** in the selection footer.
For a range, lookup uses the word at the moving end. Press **Esc** to
close the dictionary and keep the selection. In a desktop window at least
660 × 460 logical pixels, the word picker floats above or below the text.
Click **Look up** to see the word in context. Choose a filename in the
sidebar to look up that word again, or **Automatic** to search in order.
The label above the word identifies the source that supplied the entry.
Use **Previous** and **Next** for longer entries.

Without a selection, press **D**, move to **Harbour**, then press **Enter**.
Press **Enter** again to return to that word. Press **D** to cycle from
automatic search to the first dictionary, then the second. Check the
window title and press **Enter** to see the story note. **Esc** closes
lookup. The next visit starts with automatic search.

On [Web](../platforms/web/README.md#look-up-words-in-local-dictionaries),
open **Dictionary**. Choose `dictionary.ifo`, `dictionary.idx` and
`dictionary.dict` together, then use **Add dictionary** for the three
`dictionary2` files. Choose the source and the word and select **Look up**.
For compressed sets, select `.dict.dz` as the data file and include
`.syn` when available. The 64 MiB tab budget includes up to four sets and
any pending replacement.
Reloading the page clears the dictionaries.

## Install on a device

For GCIDE on the X4 Pro, extract the outer archive on your computer.
Keep the four original files together. Choose **Home → Settings → Device
& USB → USB transfer → [USB Drive](usb.md#usb-drive)**. In Finder, create
`/Sinopia/Dictionaries/GCIDE/` and copy these files inside it.

- `stardict.dict.dz` (leave compressed)
- `stardict.idx`
- `stardict.syn` (optional alternate spellings)
- `stardict.ifo` (copy last)

Eject in Finder and let the reader restart. Hold a word and tap **Define**.
The first lookup indexes the dictionary. Use **Full entry** for longer
definitions. A cache file named `word-index-N.bin` in the state folder
speeds up later lookups. It contains index checkpoints and file identity
information. Keep the dictionary files stable while reading. If you replace
an index in place with an identically stamped file, remove its disposable
cache while the card is mounted to force fresh validation.

Other StarDict sets can keep their own filenames. Use a common stem for
each set and supply exactly one data file. Device readers look directly
under `Dictionaries/` and one folder below it, scanning at most eight
subfolders and 128 directory entries. Numbered files at the state root
keep their slots. Up to four sources are selectable in total. A converted
copy and the original count separately.

For a numbered installation with the command-line tool, use the existing
`Sinopia` directory on a mounted card or the state folder of a stopped
[Kindle simulator](../platforms/kindle/README.md). This
example uses a new local test folder.

```sh
mkdir -p target/test-card/Sinopia
target/debug/examples/dictionary install target/tide-words/dictionary.ifo target/test-card/Sinopia 1
target/debug/examples/dictionary install target/tide-words/dictionary2.ifo target/test-card/Sinopia 2
```

The [installer](../platforms/desktop/examples/dictionary/main.rs) accepts
slots 1 through 4, with base names `dictionary`, `dictionary2`,
`dictionary3` and `dictionary4`. It checks file sizes, metadata and index
structure before copying. It verifies the copied bytes and writes the
`.ifo` last. Definitions are decoded on lookup, so a successful check
cannot guarantee that every definition is readable. Use `lookup` to
probe a particular word.

The installer refuses occupied and partial slots. An interruption can
leave files behind. Inspect all components before removing a partial
copy or use another empty slot. Keep a backup before replacing a set.
The installer assumes one writer and a trusted local destination.

With button controls, open **Tools → Dictionary**. A single installed set opens directly.
With several, choose by slot number using Up, Down and Select. On
Waveshare, Middle acts as Select and holding Middle acts as Back.
Select a word, use the arrows to page through longer definitions and
press Select to return to the same word. Back returns to the book.
Reopen the tool to switch slots or retry after fixing a damaged set.

On X4 Pro, hold a word and tap **Define** or open **More → Dictionary**.
Choose a dictionary if asked. Tap **Change word**, move with **Previous word**
or **Next word**, then tap **Look up**. Open **Full entry** to read a longer
definition. With several dictionaries installed, tap the numbered source
in the summary or full entry to switch without losing the word. Choose **Highlight** to adjust and save
a selection or **Back to book** to return to the same passage.

On [Paperwhite](../platforms/kindle/device/PW5.md), hold a word and choose
a source if asked. The sheet opens above or below the word. Tap a numbered
tab to compare entries, including after a miss or a damaged index. Swipe
left or up to read more, right or down to go back. **Full entry** uses the
whole screen. **Summary** returns to the start. **Change word** lets you
step through visible words or tap one in the passage. **Highlight** starts
with the current word selected. Only **Save** records the highlight.

## Desktop configuration

On macOS, choose **Sinopia → Settings… → Dictionaries → Install…**.
Select a StarDict `.ifo` with matching `.idx`, `.dict` or `.dict.dz`
and optional `.syn` files in the same folder. Use a unique filename stem for each dictionary.
Sinopia validates a private copy and shows the filename in Settings.
Disable or enable a copy there. Changes take effect the next time you
open lookup. Managed dictionaries are searched by filename after
any sources configured at launch, up to eight active sources in total.
The Mac installer accepts up to 128 MiB of data per data file.
The app keeps at most 16 installed dictionaries and 512 MiB including
disabled copies.

For command-line configuration, set `SINOPIA_DICTIONARIES` before launching.
List the `.ifo` paths in search order, separated by `:` on macOS and Linux
or `;` on Windows. Each
path can contain spaces. Sinopia searches the first eight distinct,
nonempty paths. If the list is unset or contains only empty paths,
`SINOPIA_DICTIONARY` supplies a single `.ifo` path.

```sh
SINOPIA_DICTIONARIES="/books/dicts/English.ifo:/books/dicts/Nautical Terms.ifo" cargo run --locked -p sinopia -- book.epub
```

Press **D** inside a book, move to a word with the arrows, and press
**Enter** to look it up. During a search, **Esc** cancels the lookup and
returns to the same passage. Moving to another word or switching sources
with **D** also cancels the old lookup and keeps the picker open.
File reads start when you select a word. In automatic mode the first set
with a usable definition wins. A missing file, invalid index, or damaged entry is
skipped so a later dictionary can provide the definition. If every lookup
misses, the overlay shows “No definition found.” If nothing is found and
a dictionary failed, it shows the first error. When you pick a single
source, only that source is searched. Switching from a definition returns
to the same highlighted word and clears the old result.

Each book view keeps the highest-priority dictionary it has successfully
opened warm. Other dictionaries are opened only when needed and released
after the attempt. A repeated search of a later dictionary can therefore
require reading and validating its index again. Cancelling a lookup can drop the
cache. Closing the book releases it.

## Files and limits

Use StarDict 2.4.2 or 3.0.0 with 32-bit offsets, an uncompressed
`.idx` and UTF-8 plain text (`sametypesequence=m`) or HTML (`h`).
The shared reader normalizes paragraphs, line breaks and common entities
to inert text. It does not run scripts, fetch links or reproduce CSS.
Supply a raw `.dict` or a DictZip v1 `.dict.dz` with random-access chunks.
Ordinary gzip, `.idx.gz`, mixed fields and XDXF are unsupported.
Keep the files stable until the dictionary closes.
See the [StarDict file format](https://github.com/huzheng001/stardict-3/blob/master/dict/doc/StarDictFileFormat).

Within a set, lookup tries the exact spelling first, then ASCII lowercase
and finally Unicode lowercase per character. With a curly apostrophe
(`’`), it repeats that order using straight apostrophes (`'`). The first
duplicate wins. For instance, `Reader’s` can match `reader's` and `ÉCOLE`
can match `école`. The lookup skips duplicate probes and expansions over
255 bytes. It neither strips accents nor normalizes combining marks.
Headwords take precedence over aliases. A query can make at most six
probes per index using one 255-byte scratch buffer. The index keeps its original ASCII-insensitive sort order and
bytewise tie break.

| Limit | Maximum |
| --- | ---: |
| Metadata | 8 KiB |
| Index and optional synonym index | 8 MiB and 250,000 records each |
| Headword | 255 bytes |
| Definition | 128 KiB before HTML cleanup, at most 64 compressed chunks |
| DictZip | 8,192 chunks, 32 KiB inflate history and 4 KiB input buffer |
| Sparse offsets and optional search prefixes | 64 KiB budget across both indexes |
| Index read buffer | 2 KiB |

Opening validates index structure, entry count, UTF-8 keys and sort order
in one pass. Lookup searches the sparse offsets and scans at most 65
records per spelling after that search. It reads only the matched definition
and checks its range before allocating. DictZip inflates only intersecting
chunks. The reader checks chunk structure and output lengths without a
full-file CRC pass during lookup. The full entry holds one bounded string
and saves up to 4,096 visited page offsets for incremental paging. An invalid definition leaves other
words searchable. The modal reuses the existing frame and keeps the selected
range and one bounded definition in memory.

## Resumable index validation

Use `StarDict::begin_open(ifo, index, data, max_heap_bytes)` to create a
`StarDictOpen` job. It checks the metadata and index sizes, reads and
parses the metadata, then reserves all checkpoint offsets. The caller's
byte limit applies to the two allocations separately. The metadata buffer
is freed before the checkpoint reservation. Either request can return
`LookupError::Limit` if it exceeds the budget or allocation fails.

Attach an optional synonym index with `job.with_synonyms(syn)` before the
first step. With unchanged sources, `job.restore(bytes)` accepts the result
of `dict.checkpoints()`. The host must check source identity and retry
validation on a stale or damaged cache.

Keep the job between host callbacks and call `job.step(records_per_step)`
once per batch. A host using `sinopia_reader::WorkBudget` can charge one
`take_one()` for each `step(1)`. Core accepts a plain record count.

- `Ok(false)` means more records remain. `job.remaining()` reports the
  number still to validate. `step(0)` polls without reading.
- `Ok(true)` means all declared records have been checked, including
  the exact end of the index. Call `job.finish()` to query the data size
  and obtain the dictionary. Calling `finish()` early synchronously
  validates the remainder. `StarDict::open` uses this same path.
- On error, discard the job. Further calls return the same error. Drop
  a pending job to cancel, release the sources and free its checkpoints.
  A later attempt starts with a fresh job.

One unit validates one record of at most 264 bytes, including a headword
of up to 255 bytes. It makes at most one index read of up to 2 KiB.
The job retains the read buffer and the prior headword across batches
to preserve sort checks. Steps allocate no additional index storage.
Cancellation takes effect between calls. A blocking source read can
still delay a batch, and the record quota gives no elapsed-time guarantee.

On a 64-bit macOS host the 250,000-record fixture used 15,628 peak live
Rust heap bytes and a 2,544-byte inline job with slice readers. The
heap measurement covers opening only. It excludes fixture storage, stack
space, allocator overhead, host I/O buffers and subsequent definition
lookups. Inline size depends on the source types and target.

Desktop runs file opening, validation and lookup on one background
worker per open book. A cold miss can scan up to eight indexes. The
worker checks for cancellation between file opens, after each batch
of 128 index entries and between sources. An OS read or a bounded
word lookup already in progress can finish before cancellation takes
effect. The window never waits for that work. It accepts a result only
for the current word and dictionary selection.

The worker can retain one warm source while validating one fallback.
Each validation has a 64 KiB checkpoint budget. The query is at most
255 UTF-8 bytes and the definition at most 128 KiB before cleanup.
These limits exclude the worker stack, host file buffers, stored paths,
channel and allocator overhead. A new lookup waits for a cancelled
worker to finish before starting the latest selection.

## Window dispatch and statistics

The Rust definition panel follows the applied reading size using the
host's UI face. The line box has a 16 px minimum and a maximum of 96 px
or one eighth of the shorter screen dimension, whichever is smaller.
Paging and drawing share that geometry. The heading and controls keep
their own scale, leaving space for at least three definition lines.

1. The desktop dispatcher routes **D** to `overlay.open(screen.reader())`
   while the book page is visible. Keep one overlay per active book
   and use the current UI font for measurement and drawing.
2. While picking a word, Select schedules a lookup. Its result reaches
   `overlay.lookup_selected` on the window thread. Route other controls
   through `overlay.command` and fall through to the reader only for
   the outer `None`. Arrows move by visible word and Back returns
   directly to the passage. In a long definition, arrows scroll a screenful
   and Select returns to the same word. A standalone setup message or
   wordless page closes with Select or Back.
3. Call `overlay.draw(screen.reader(), frame, ui_font)` before drawing the
   reading view. When it returns `Ok(false)`, draw the usual reading view.
   Keep page changes and layout changes outside the modal. Selection uses
   Unicode word boundaries on the visible text, including combining marks
   and internal apostrophes. A word cut by a page boundary is selectable
   only as its visible fragment.
4. Treat `Opened` and `Closed` as visibility changes. Compute effective
   reading visibility from window visibility, suspension, the Aa menu and
   the dictionary modal together. Emit Hidden or Shown once when effective
   visibility changes. Dictionary input cannot produce a turn, jump,
   reflow or resume-position save.

The host tests exercise dispatch without a window server. Firmware button
mapping and physical display refresh remain hardware integration checks.

## Replay

The [device comparison](../platforms/desktop/tests/device_parity.rs)
checks the chooser, lookup, return to the selection and a miss on the
next word. The [desktop and WASM comparison](../tests/conformance/dictionaries.test.mjs)
installs both samples in temporary storage and checks their definitions
against the real Web build.

```sh
python3 -B -m unittest discover -s tools/dictionaries -v
cargo test --locked -p sinopia --no-default-features --example dictionary
cargo build --locked -p sinopia --no-default-features --example dictionary
./platforms/web/build.sh
node --test tests/conformance/dictionaries.test.mjs
cargo test --locked -p sinopia --test device_parity
cargo test --locked -p sinopia-core --lib dictionary
cargo test --locked -p sinopia --bin sinopia dictionary
cargo test --locked -p sinopia --test dictionary -- --nocapture
cargo check --locked -p sinopia-core -p sinopia-storage -p sinopia-esp32 --target thumbv7em-none-eabi
```

The harness checks both 480 × 800 and 800 × 480 Mono1 frames, including
UTF-8 word selection, definition scrolling, a missing word, a malformed
definition, blocked page gestures and byte-for-byte return to the reading
frame. It verifies the same interior anchor and checks that no command
reached the turn/save gate. A streamed EPUB test checks chapter-local
offsets after a turn.

The desktop binary tests check native path order, the legacy setting,
misses, damaged indexes and entries, and the fallback definition rendered
through `ReadingView`. The fallback test verifies that the time spent
inside the modal is excluded from persisted reading statistics and that
dismissal preserves the anchor without a page turn or a progress write.

## Benchmark the original GCIDE package

Set `SINOPIA_GCIDE` to an absolute directory containing the extracted
`stardict.ifo`, `stardict.idx`, `stardict.syn` and `stardict.dict.dz`. The
tests use disposable state and do not contact a service or a real reader.

```sh
cargo test --locked --release -p sinopia --no-default-features --example dictionary all_gcide -- --ignored --nocapture
cargo test --locked -p sinopia --bin sinopia original_gcide -- --ignored --nocapture
cargo test --locked --release -p sinopia-esp32 --features catalog --test x4_dictionary bench::gcide -- --ignored --nocapture
```

The command-line check reloads saved checkpoints and looks up every row
in both indexes. The Desktop test installs and removes the set and checks
a synonym and the largest entry in the pinned English package. The X4
test checks a definition against expected pixels, dismisses it and verifies
the anchor and turn count. Times include the host filesystem, drawing and
a frame checksum. They exclude firmware scheduling, physical card access,
e-ink refresh and user input time. Measured Rust allocations exclude the
stack, allocator overhead, existing reader state and host I/O buffers.
