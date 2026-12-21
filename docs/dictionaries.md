# Offline dictionary handoff

The desktop reader uses `sinopia_core::dictionary::StarDict` and
`DictionaryOverlay` for offline lookup. The
[desktop harness](../platforms/desktop/tests/dictionary.rs) uses generated
files through the production `FileReader` adapter.

## Desktop configuration

Set `SINOPIA_DICTIONARIES` before launching. List the `.ifo` paths in
search order, separated by `:` on macOS and Linux or `;` on Windows. Each
path can contain spaces. Sinopia searches the first eight distinct,
nonempty paths. If the list is unset or contains only empty paths,
`SINOPIA_DICTIONARY` supplies a single `.ifo` path.

```sh
SINOPIA_DICTIONARIES="/books/dicts/English.ifo:/books/dicts/Nautical Terms.ifo" cargo run --locked -p sinopia -- book.epub
```

Press **D** inside a book, move to a word with the arrows, and press
**Enter** to look it up. **Esc** returns to the same passage. File reads
start when you select a word. The first dictionary with a usable
definition wins. A missing file, invalid index, or damaged entry is
skipped so a later dictionary can provide the definition. If every lookup
misses, the overlay shows “No definition found.” If nothing is found and
a dictionary failed, it shows the first error.

Each book view keeps the highest-priority dictionary it has successfully
opened warm. Other dictionaries are opened only when needed and released
after the attempt. A repeated search of a later dictionary can therefore
require reading and validating its index again. The cache is released when
the book closes.

## Files and limits

Open a user-selected `.ifo` and its sibling `.idx` and `.dict` files with
the same base name. Supply all three readers to `StarDict::open` and keep
the index and data sources stable until the dictionary is closed. Desktop
can use `FileReader`. A device can supply its own `ReadAt` adapter.

The supported subset is uncompressed StarDict 2.4.2 and 3.0.0 with 32-bit
offsets and plain UTF-8 definitions (`sametypesequence=m`). Lookup tries the
source spelling, then its ASCII lowercase form, and returns the first
duplicate. Non-ASCII spelling uses the source bytes, so precomposed and
decomposed accents need corresponding index spellings. Compression, synonym
files, markup, and alternate data sequences are outside this subset.
[StarDict file format](https://github.com/huzheng001/stardict-3/blob/master/dict/doc/StarDictFileFormat)

| Limit | Maximum |
| --- | ---: |
| Metadata | 8 KiB |
| Index | 8 MiB and 250,000 entries |
| Headword | 255 bytes |
| Definition | 8 KiB |
| Retained index offsets | 15,628 bytes of entries |
| Index read buffer | 2 KiB |

Opening validates index structure, entry count, UTF-8 keys and sort order
in one pass. Lookup searches the sparse offsets and scans at most 65
records per spelling after that search. It reads only the matched definition
and checks its range before allocating. An invalid definition leaves other
words searchable. The modal reuses the existing frame and keeps the selected
range and one bounded definition in memory.

## Resumable index validation

Use `StarDict::begin_open(ifo, index, data, max_heap_bytes)` to create a
`StarDictOpen` job. It checks the metadata and index sizes, reads and
parses the metadata, then reserves all checkpoint offsets. The caller's
byte limit applies to the two allocations separately. The metadata buffer
is freed before the checkpoint reservation. Either request can return
`LookupError::Limit` if it exceeds the budget or allocation fails.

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
Rust heap bytes and a 2,400-byte inline job with slice readers. The
heap measurement covers opening only. It excludes fixture storage, stack
space, allocator overhead, host I/O buffers and subsequent definition
lookups. Inline size depends on the source types and target.

The desktop fallback chain still uses blocking `StarDict::open`. Each
uncached dictionary reached can require a full index scan, up to eight
in one search. Host file opening, metadata parsing, size queries, lookup
and definition reads are synchronous. A host adopting batches should
drop pending work when the overlay or book closes and publish a result
only after a successful finish for the current selection.

## Window dispatch and statistics

The Rust definition panel follows the applied reading size using the
host's UI face. The line box has a 16 px minimum and a maximum of 96 px
or one eighth of the shorter screen dimension, whichever is smaller.
Paging and drawing share that geometry. The heading and controls keep
their own scale, leaving space for at least three definition lines.

1. The desktop dispatcher routes **D** to `overlay.open(screen.reader())`
   while the book page is visible. Keep one overlay per active book
   and use the current UI font for measurement and drawing.
2. While the modal is open, send commands through
   `overlay.command(command, screen.reader(), frame, ui_font, |word| dictionary.lookup(word))`.
   Fall through to the reader only for the outer `None`. Arrows move by
   visible word, Select looks up the underlined word, and Back returns
   directly to the passage. In a long definition, arrows scroll a screenful
   and Select also dismisses. The host can show these controls in its title
   or device-specific button labels.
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

```sh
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
