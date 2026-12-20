# Architecture and validation

## What runs today

The host owns the event loop. It translates a button or click to
`Input` and pushes it into `View::handle`. A change requests one new
render. A redraw caused by window exposure or resizing can reuse the
previously rendered frame. The event loop waits when idle.

`View::render` writes into one reusable Gray8 frame. Rows run from top to
bottom, with no padding and one byte per pixel. Black is 0 and white is
255. `Display::present` borrows those pixels until return. The adapter owns
rotation, packing, transfer and refresh. A future DMA adapter must finish
reading the frame or copy the required bytes before returning. Keep
waveforms, partial refresh and panel cleanup cycles in that adapter.

One 480 × 800 image costs 384,000 bytes in Gray8, 192,000 in packed Gray4
or 48,000 in monochrome. A Gray8 frame alone would consume about 73% of
512 KiB. Test PSRAM placement before adding a second frame. Start with a
small internal transfer buffer and measure the largest free allocation in
each memory pool. If needed, render in strips using an explicit origin.
A framebuffer limit cannot bound the entire heap.

The two calibration cards share the exact render path across window and
PGM output. The resolution card puts black at the left of a 16-step ramp,
followed by vertical lines, horizontal lines and checkerboards. Each row
tests 1, 2, 4 and 8 pixel pitches. Compare the perimeter for clipping, the
ramp for inversion and the patterns for stride or packing errors.

## Text layout

`TextReader` implements `View` over owned or borrowed UTF-8 and a borrowed font. The
desktop host reads plain text into memory and supplies either the bundled font or
the bytes of a user-selected font. The core needs no filesystem or system
font service. The web adapter owns the text and borrows the embedded font.

`TextStyle` sets the em size, margin and interline gap in panel pixels.
The font's ascent and descent determine the line box. Both wrapping and
drawing use the same glyph advances and pair kerning. Breaks prefer spaces
and hyphens. A word wider than a line splits at extended grapheme boundaries
using `unicode-segmentation`. A single oversized cluster consumes a line and
is clipped to the frame. The first version handles left-to-right text with
one font and no script shaping or bidirectional reordering.

Opening a book lays out only the first page. `page_range()` returns its
half-open byte range in the plain text or normalized EPUB text, including consumed separators.
The reader retains one end offset per indexed page and line ends for the
visible page. A forward turn extends the index on demand. A backward turn
or jump to an indexed page reconstructs only the requested page. Hosts can
call `index_more` to look ahead without moving or drawing. `page_at` locates
a byte in the new index after a font or geometry change.

`ab_glyph` rasterizes one outline at a time into temporary coverage data.
The core blends black ink into a reusable white Gray8 frame. Memory for the
input, font tables, page history and glyph rasterizer sits outside the frame
budget. Measure those costs and bound input windows before a device port.

## Reflowable EPUB

`Epub::load` accepts an in-memory byte slice. `Epub::open` accepts a random-access
source. Both use the same parser, which reads the container,
resolves local manifest paths relative to the OPF and follows the linear spine.
The reader skips non-XHTML resources and empty documents. Each remaining
spine item is a chapter. Its first heading, document title or ordinal supplies
the chapter label. This simple chapter list can differ from the publisher's
navigation document or NCX.

The XHTML walker folds whitespace, preserves block and line breaks, tracks
heading ranges and ignores scripts, styles and hidden subtrees. It handles
numeric references, XML entities and common typographic names. It never
loads external resources. `TextReader::from_epub` shares the normalized
book through `Rc`. The same line iterator measures and paints headings at
1.35 times the body size and ends a page at each chapter boundary.
Reflow uses byte offsets in this normalized text, valid for the current book
in memory.

The loader accepts up to 16,384 archive entries, 4,096 linear spine entries
and 128 levels of XML nesting. Reads are limited to 9 MiB compressed and
8 MiB expanded per entry, with a cumulative 32 MiB expanded budget.
On desktop, Rust reads the directory and selected entry payloads from disk.
The browser passes the whole archive in memory. Both retain the complete
decoded text. A device port will need to budget for the ZIP directory scan
(including a roughly 64 KiB stack buffer in tinyzip 0.4), individual compressed
and expanded entries, the decoded text and the page index.

## Storage and local positions

The core exports two independent contracts. A platform chooses adapters
from `reader-storage` and supplies the storage location and save policy.

| Core contract | Available implementations |
| --- | --- |
| `ReadAt` | The core re-exports `tinyzip::Reader`. A byte slice implements it directly. The `filesystem` feature provides `FileReader` and `ReadSeekReader`. A device can implement `size` and `read_exact_at` itself. |
| `ProgressStore` | `MemoryProgressStore` works with `alloc`. The `filesystem` feature adds `FileProgressStore` and the `web` feature adds `WebStorage` for a host-supplied Web Storage object. |

`TextReader::book_id()` computes a 64-bit FNV-1a lookup key on first use.
It includes the format and readable text, plus title, author and chapter
boundaries for EPUB. Identical content can share a position across renames
in the same store. Changes to normalization or the book can invalidate the key.

`TextReader::position()` anchors the start of the current page. Each
`ReadingPosition` counts UTF-8 bytes from the beginning of plain text or
from a zero-based EPUB chapter in normalized text. Desktop uses
`restore_position` to index through the saved byte and select its page.
Web uses `position_offset` to validate the position, then `page_at` during
incremental indexing. Reflow and reopening preserve the original anchor
until navigation so repeated layout changes cannot move it backwards.

Persistent adapters share a versioned record such as `1:2:456` for byte
456 in the third chapter or `1:-:456` for plain text. The filesystem adapter
writes a temporary file beside the destination before renaming it. Web uses
one `rustle:progress:<book-id>` key per book in localStorage. Invalid records
are ignored. Reading continues if a store fails. Each store is independent
and the hosts never transmit positions.

## Browser adapter

`rustle-web` compiles to `wasm32-unknown-unknown`. The build script runs
`wasm-bindgen` and stages the module, JavaScript bindings, sample, font
license and UI under `target/web`. Only the static site is served. The
browser reads files locally. For plain text, JavaScript validates UTF-8 and
keeps the original string for reflow. For EPUB, JavaScript passes the archive
to `EpubBook` once and requests a new layout from that Rust object on each
geometry or typography change.

The host requests a frame at twice the CSS dimensions and uses Gray8
coverage as Canvas alpha over the selected page color. A hidden text
equivalent exposes the visible source range to assistive technology.
The plain text sample's title and illustration occupy an extra first-page
inset. Rust handles all body text rendering.

After painting, the browser indexes in short batches between events and
enables the slider and chapter picker once the total is known. Resize and typography changes
replace the WASM reader, explicitly free the previous instance and use the
current source byte to restore the passage. Changing colors only repaints
the existing pixel snapshot.

## Dependency decisions

The desktop, font and EPUB rows describe current dependencies. The remaining
choices are candidates for measured experiments.

| Area | Decision and validation |
| --- | --- |
| Desktop | [winit](https://docs.rs/winit/0.30.13/winit/) handles events. [softbuffer](https://docs.rs/softbuffer/0.4.6/softbuffer/) presents CPU pixels. This avoids a system SDL2 installation or a bundled SDL build. Keep SDL2 as an alternative if input or window portability becomes a problem. |
| ESP32-S3 | Start with [ESP-IDF Rust bindings](https://github.com/esp-rs/esp-idf-hal) and use [esp-idf-svc](https://github.com/esp-rs/esp-idf-svc) when an IDF service is needed. This allows a standard-library host around the portable engine. Revisit [esp-hal](https://docs.espressif.com/projects/rust/esp-hal/latest/esp32s3/esp_hal/) if measured power or memory costs justify a bare-metal port. |
| Drawing | Plain scanlines suffice for calibration. Evaluate an [embedded-graphics](https://docs.rs/embedded-graphics/) DrawTarget adapter when UI primitives are needed. Keep glyph coverage blending and physical refresh separate. |
| Fonts | `ab_glyph` with `libm` supports borrowed outline fonts and grayscale rasterization without `std`. Evaluate [rustybuzz](https://docs.rs/rustybuzz/) for shaping bounded runs. Measure peak allocations, glyph cache costs and cold/warm page times on the S3 before adding caching. |
| EPUB | `tinyzip` indexes stored and deflated entries. `miniz_oxide` expands DEFLATE data with a size limit and `crc32fast` checks each read. `xmlparser` supplies borrowed tokens and `percent-encoding` decodes local resource paths. |

## Boundaries to add with the first consumer

- **Bounded document memory.** Use `ReadAt` to load individual chapters
  on demand, replace large ZIP scratch buffers and measure peak memory
  while changing chapters on the device.
- **Power.** Introduce a power trait when the first board can wait for input
  and suspend safely after display completion. Let the device choose when
  to flush progress to limit flash writes.

Split out document, layout and rendering crates as those boundaries acquire
implementations. A future ESP toolchain belongs in its platform directory
so a desktop checkout stays on stable Rust.

## Next hardware tests

1. **Waveshare first.** Verify the [board revision and wiring](https://docs.waveshare.com/ESP32-S3-ePaper-3.97).
   The S3 needs the [Xtensa toolchain](https://docs.espressif.com/projects/rust/book/getting-started/toolchain.html).
   Build a small ESP-IDF app that calls the shared card renderer. Compare
   pre-conversion pixel bytes with the desktop fixture. Pack to the panel's
   supported format, verify orientation and polarity, then record memory,
   render time and time until the panel is ready. Repeat both directions.
2. **Kindle alongside KOReader.** Identify the exact model, firmware and
   userspace ABI first. [KOReader's targets](https://github.com/koreader/koreader/blob/master/kodev)
   distinguish `kindlehf` from older builds. Test a standalone Rust binary
   under its own `extensions/rustle` KUAL entry. Evaluate
   [FBInk](https://github.com/NiLuJe/FBInk) for presentation, including its
   licensing and packaging requirements before distribution. Verify screen
   dimensions, an explicit refresh, clean exit and normal KOReader launch.
3. **Daily-use X4 Pro last.** Confirm the actual panel and board revision.
   [X4 Pro hardware notes](https://github.com/tuya/TuyaOpen/blob/master/boards/ESP32/XTEINK_X4_PRO/board_config.h)
   describe multiple controllers. [Rustmix X4](https://github.com/aimindseye/rustmix-x4-firmware)
   targets the C3. Do not assume its pins or partition layout apply to the Pro.
   Before writing anything, document bootloader access and security state,
   save the original flash and SD contents, verify repeat reads, and prove
   recovery on equivalent spare hardware. Inspect the actual partition table
   for two adequately sized app slots, OTA metadata and bootloader rollback
   support. [ESP-IDF OTA](https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-reference/system/ota.html)
   describes those prerequisites. Until recovery is verified, keep testing
   on Waveshare.

The desktop profiles use the published [Waveshare geometry](https://www.waveshare.com/product/esp32-s3-epaper-3.97.htm)
and reference [Paperwhite dimensions](https://github.com/dmellok/eink-screens).
Treat these as simulator defaults until each adapter reports its actual panel.
