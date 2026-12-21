# Offline dictionary handoff

Round two assignment E provides `sinopia_core::dictionary::StarDict` and
`DictionaryOverlay`. The [desktop harness](../platforms/desktop/tests/dictionary.rs)
uses generated files through the production `FileReader` adapter and sends
the same portable commands the desktop window dispatches.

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

## Window dispatch and statistics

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

In the desktop reader, set `SINOPIA_DICTIONARY` to the full path of
the `.ifo` file before launching. Press **D** inside a book to select
a word. The dictionary opens on demand. **Esc** returns to reading. The host test exercises the handoff without a
window server. Firmware button mapping and physical display refresh remain
hardware integration checks.

## Replay

```sh
cargo test --locked -p sinopia-core --lib dictionary
cargo test --locked -p sinopia --test dictionary
cargo check --locked -p sinopia-core -p sinopia-storage -p sinopia-esp32 --target thumbv7em-none-eabi
```

The harness checks both 480 × 800 and 800 × 480 Mono1 frames, including
UTF-8 word selection, definition scrolling, a missing word, a malformed
definition, blocked page gestures and byte-for-byte return to the reading
frame. It verifies the same interior anchor and checks that no command
reached the turn/save gate. A streamed EPUB test checks chapter-local
offsets after a turn.
