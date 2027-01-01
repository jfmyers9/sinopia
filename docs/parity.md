# Feature parity by platform

## Round 46 · EPUB paragraphs and section breaks

The shared renderer preserves explicit scene breaks even when the
reader sets the paragraph gap to zero. It interprets first-line indents,
vertical margins and padding from the supported subset of publisher CSS.
See [settings on X4 Pro](../platforms/esp32/README.md#reading-on-the-x4-pro-with-x4-daily)
and the [round plan](roadmap.md#round-46--epub-paragraphs-and-section-breaks).

| Check | Observed result |
| --- | --- |
| X4 daily simulator | With the 24 px face, an ordinary paragraph indented 24 px, a 1.5em rule indented 36 px and a 2em top margin added 48 px. A single line break stayed flush. Empty paragraphs, repeated breaks and section boundaries added a 24 px gap. Both alignments, fixed zero and the CSS switch survived wake. |
| Simulated upgrade | The old simulator turned five pages in a generated EPUB and saved byte 3006 with a v2 book override. Round 46 reopened that card at byte 3006, kept all five turns and left the settings file untouched. The reflowed page matched on sleep and wake. |
| Web and X4 portable profile | The [same EPUB](../tests/conformance/paragraphs.py) matched pixel for pixel at 480 × 800 in monochrome on open, Next and Previous. The X4 daily reader separately adds Auto indentation. |
| Desktop | Page exports matched for linked and inline declarations. Indents, margins, padding and an empty paragraph each changed the rendered page. |
| Shared Rust | Cold and cached seeks retained indents at bytes 4096 and 8192. Reflow, jump, highlight, prerender and reference mapping tests passed. The portable core compiled for `thumbv7em-none-eabi`. |
| Kindle and Waveshare | Existing host checks passed. Specific scene spacing on these screens still needs a visual check. |
| Physical X4 Pro | The full app built. The new layout has not been flashed or timed on the device. |

The [release benchmark](../platforms/esp32/README.md#page-turn-performance)
ran 264 forward turns per mode per build on the same Mac. The generated
prose reflows under Auto, so each build compares prepared and immediate
frames and positions against its own layout.

| Host measurement | Before · `a533146f` | Round 46 · `05293469` |
| --- | ---: | ---: |
| Median time to display call, prepared | 46 µs | 49 µs |
| Median time to display call, immediate | 398 µs | 413 µs |
| Median complete prepared step with host save | 9.686 ms | 9.639 ms |
| Peak extra Rust heap during preparation | 109,238 bytes | 109,142 bytes |

These measurements exclude panel waits, physical card I/O, stack and
driver allocations. One host run cannot establish physical latency.

## X4 Pro page turn performance

### Overlapping display work on the X4 Pro

The [display driver](../platforms/esp32/README.md#page-turn-performance)
encodes rows during DMA and stages the position while the panel is busy.
The daily build retains the factory waveform, the old-image copy and the
existing full-refresh cadence.

A headless X4 Pro replay against `47639792` matched all 105 frames
and the saved position across 50 forward turns, 50 backward turns,
sleep and wake. A rejected presentation left the committed position
and statistics unchanged. Both the default and experimental waveform
drivers passed a 100-turn simulated controller trace. Physical latency,
contrast and ghosting still require a device comparison. The measurements
below predate this change.

### Idle prerendering on the X4 Pro simulator

The firmware and daily simulator prepare one page ahead within a chapter.
The [release comparison](../platforms/esp32/README.md#page-turn-performance)
used 264 forward turns per column on the same Mac. Each of 11 trials
turned 12 pages in each of two generated chapters (15 and 81 pages).
Both chapter counts were complete before timing. The baseline used
`61473af4` with the same timing probe. The updated build alternated
immediate and prepared runs to isolate the effect of the cache.

| Host latency | Baseline | Immediate Next | Prepared Next |
| --- | ---: | ---: | ---: |
| Median input to display call | 553.5 µs | 559 µs | 62 µs |
| 95th percentile to display call | 763 µs | 777 µs | 89 µs |
| Median step including host save | 10.950 ms | 11.001 ms | 10.459 ms |

All 264 prepared turns matched the baseline frame checksums. Immediate
and prepared turns also matched positions and turn counts. Preparation
took a median eight ticks and 480.5 µs of work outside the input path.
Peak additional Rust heap during preparation was 109,238 bytes, including
the spare frame and any decoder allocations. This excludes stack, driver
memory and allocator overhead.

The prepared path cut median time to the display call by 88.8% and
median host step time by 4.5%. The test lets the preview finish before
every prepared Next. It does not measure real reading hit rates, physical
SD saves, e-ink timing or battery life. The physical trial below predates
prerendering.

### Idle prerendering on the physical X4 Pro

The owner repeated the six Next, six Previous sequence twice on
`bafd0239`. All 24 turns matched the passages and type size from
`63311190`. Both runs returned to the starting page. The owner
reported faster, clear turns. The second run left at least 3.4 seconds
of idle time before each Next. Times exclude pauses between presses.

| Forward turn | Matched pairs | Previous | Spaced Next | Reduction |
| --- | ---: | ---: | ---: | ---: |
| Median time before display, partial refresh | 5 | 146 ms | 19 ms | 87.0% |
| Median complete step, partial refresh | 5 | 1,149 ms | 1,016 ms | 11.6% |
| Sixth turn, full refresh | 1 | 2,129 ms | 2,010 ms | 5.6% |
| Sum of six forward steps | 6 | 7,868 ms | 7,106 ms | 9.7% |

All six spaced forward turns reached display in 18–20 ms. In the first
run, the first Next took 19 ms to reach display. The next five followed
about 40 ms of idle time each and took 142–175 ms, consistent with the
500 ms start delay. The serial log measures latency without a cache hit
flag. Previous still took a median 146 ms before display on partial turns.
The display itself took a median 862 ms on the spaced partial Next turns.

No resets or skipped turns appeared in the trace. The minimum unused
reader stack was 5,276 bytes. Free PSRAM was identical at all 24 post-turn
samples. These samples exclude the idle allocation peak and the short
USB-powered test does not establish battery cost.

### Glyph and transfer optimizations

Compared with `52a879c6` using the [release benchmarks](../platforms/esp32/README.md#page-turn-performance)
on the same Mac. Times below are medians of host samples.

| Work | Samples per build | Previous | Optimized |
| --- | ---: | ---: | ---: |
| Simulated reader step with host save | 264 | 12.006 ms | 10.921 ms |
| Text paint alone | 48 | 1.530 ms | 0.382 ms |
| Allocations during text paint | 48 | 3,378 | 293 |
| Encode two QY planes without SPI | 48 | 0.191 ms | 0.087 ms |

All 48 text and displayed frame checksum pairs matched. The fixture
repeats paragraphs. Host timings vary with filesystem latency. The longest
step in each run took 14.87 and 14.99 ms respectively. The temporary
monochrome glyph cache increased median paint peak by 8,960 bytes.
The overall peak during the long chapter test stayed at 1,171,554 Rust
heap bytes. These counts exclude stack, allocator overhead and drivers.

### Matched X4 Pro trial

On the same physical reader, six Next presses followed by six Previous
presses reached the same 12 passages at the same type size on both builds.
The updated app reopened the starting passage, reported DMA enabled and
finished every turn sooner. The owner reported clear pages and no missed
turns. Full refreshes occurred on turns six and twelve in both runs.

| Measured time | Pairs | `52a879c6` | `63311190` | Reduction |
| --- | ---: | ---: | ---: | ---: |
| Median partial turn | 10 | 1,675 ms | 1,144.5 ms | 31.7% |
| Median full turn | 2 | 2,733 ms | 2,136.5 ms | 21.8% |
| Total of all 12 steps | 12 | 22.271 s | 15.753 s | 29.3% |

During partial turns, median time before display fell from 489.5 to
146 ms. Median transfer time fell from 265 to 89 ms and the panel cycle
remained near 770 ms. Post-display work stayed near 139 ms. Step timings
exclude debounce and pauses between presses. USB interrupted the first
baseline attempt, which was discarded. The repeat captured all 12 steps
despite a reconnect. The first updated step had 856 ms of display time,
consistent with a partial refresh, but lacked its separate transfer and
panel record. Those two medians use the other nine matched partial turns.

Both builds reported at least 5,516 bytes of unused reader stack in these
samples. This short, USB-powered trial cannot establish battery life,
long-session memory stability or ghosting across other books.

**Earlier baseline.** In the [eight-turn trial](x4-trial.md#corrected-build--2e0e29f),
the seven partial turns took a median 1,517 ms. The median turn by total
duration included 372 ms before display, 265 ms of transfer, 773 ms of
panel time and 106 ms after display, with millisecond rounding. That
firmware predates the current typography and chapter footer.

**Transfer costs.** The new SPI path sends 150 pixel transactions
per partial refresh instead of 2,400 when DMA is available. The payload
stays at 120,000 bytes. The encoder uses 800 bytes of stack scratch
instead of 100. The driver reserves an 800-byte internal transfer buffer
instead of 64, plus IDF resources.

## Round 45 · Dictionaries

The [round 45 plan](roadmap.md#round-45--full-featured-high-performance-dictionaries)
started at `f8c9574a`. The shared reader now opens original GCIDE files
with DictZip, HTML and synonyms. No conversion or definition shortening
was required. HTML becomes inert reader text with paragraph and line
breaks. Styling, embedded media and scripts are not reproduced.

| Host | Evidence | Boundary |
| --- | --- | --- |
| Shared Rust | All 108,121 GCIDE headword rows and 11,466 synonym rows resolved after restoring 14,988 bytes of checkpoints. Long entries page forward and back at both 480 × 800 and 800 × 480. | [File limits](dictionaries.md#files-and-limits) include 128 KiB per raw definition. |
| Desktop | Installed, validated, reopened and removed the original set. The 99,513-byte HTML entry decoded in 146,881 additional Rust heap bytes. Verified occupied-slot protection on a temporary card. | Host files. The entry measurement excludes the open dictionary. |
| Web | Original files in WASM and offline Chromium. The shared installer fixture matched the browser for a long HTML definition and its synonym. Wide and narrow import, cancel and replacement tests passed. | Up to four tab-local sets, 64 MiB combined. |
| Kindle | PW5 and PW6 filesystem simulations found the named GCIDE folder. Alias and headword screens matched the plain-text references and kept the passage. | Host simulation only. |
| Waveshare | Host tests covered slot selection, cancellation, Unicode lookup and return to the selected word. Shared adapter tests covered cache recovery. | No physical card or panel timing. |
| X4 Pro | Full firmware built. The 480 × 800 daily reader displayed the expected compressed entry, restored its frame on dismissal and preserved the anchor and turn count. | Temporary host card, standard font and simulated display. |

### X4 Pro dictionary measurements

Five release [benchmark runs](dictionaries.md#benchmark-the-original-gcide-package)
used GCIDE and the word **Green**. Timings start at **Define** and include
host file I/O, layout, drawing and a frame checksum.

| Scenario | Samples | Median | Index validation polls per lookup |
| --- | ---: | ---: | ---: |
| First validation | 5 | 33.82 ms | 1,869 |
| Repeat lookup after dismissal | 60 | 13.02 ms | 0 |
| Reopened reader with saved checkpoints | 30 | 14.20 ms | 0 |
| Page turn without a dictionary | 120 | 11.73 ms | — |
| Page turn with GCIDE installed | 120 | 11.93 ms | — |

Peak additional Rust heap from selection through the result was 79,606
bytes. Median turns differed by 0.20 ms. This small difference does not
establish a device regression or guarantee unchanged performance. The
measurements exclude existing reader state, allocator overhead, stack,
driver buffers, firmware scheduling waits, physical SD and e-ink refresh.
The [device trial](roadmap.md#round-45--full-featured-high-performance-dictionaries)
still needs to establish those costs. A saved index can be rebuilt after
a change. File stamp and sample checks may miss an in-place edit with
the same size, timestamps and sampled bytes.

**X4 Pro installed · `f8c9574a`.** The reader booted with the saved passage,
touch and frontlight. USB Drive mounted in Finder. The Mac verified the
converted plain-text GCIDE files and read back three definitions. Native
DictZip, on-reader lookup, SD latency and device heap still need a trial.

## Earlier trials

**Round 44 · [Footnotes and internal navigation](#round-44--footnotes-and-internal-navigation).**
Desktop, Web and all three simulated device families passed offline
preview and return checks. Physical validation remains open.

**X4 Pro baseline · `7b23116`.** Round 43 booted, reopened the saved
passage and passed the unplugged baseline. The owner enabled recording.
The [week of reading](x4-batch.md) is underway. USB diagnostics export,
touch after transfer and overnight drain still need physical evidence.

**Earlier builds.** The owner confirmed the cover on both
Home and the sleep screen. Double-tapping Home toggled the frontlight
and restored brightness and warmth after sleep on `dcefb0a`.

**[Round 42](roadmap.md#round-42--x4-library-paging-and-preferences) passed [virtual card and build checks](#round-42-validation).** The X4 Library keeps one slot per file, displays page totals and restores list or covers and sort order after sleep.

**[Rounds 38–41](roadmap.md#rounds-3841--daily-reading-batch) passed [host and build checks](#rounds-3841-validation).** The [combined X4 trial](x4-batch.md) starts with round 37 USB font installation.

**[Round 37 · USB font installation](usb.md) passed virtual serial testing.**
The desktop command and X4 reader installed and selected Literata on a
temporary card. [Physical results](#x4-interface-validation) are tracked separately.

**Round 36 · earlier X4 Pro trial.** The
[full X4 Pro app](../platforms/esp32/README.md#physical-x4-pro) puts
reading defaults, Wi-Fi, Tailscale, OPDS and KOReader Sync in Home →
Settings. It adds TTFs, book overrides, justification, one Library across
folders and local opening for recognized OPDS downloads. See the
[roadmap](roadmap.md#round-36-results) and [validation](#round-36-validation).
The physical reader verified the two bundled faces and restoring reading defaults at the same passage. A cover hit a size limit. Live service traffic was not confirmed.

**The X4 Pro passed the Home retest and eight page turns.** The
[device checklist](x4-trial.md) covers rounds 31–35 and the reading footer.
The [batch plan](roadmap.md#rounds-3235--x4-pro-batch-before-the-next-device-trial)
and [test evidence](#x4-pro-evidence) distinguish host checks from physical results.

Installed X4 Pro build from `7b23116` · `x4-tailnet` · [Try daily controls](simulator.md#try-the-x4-pro-daily-firmware-controls) · [Try shelf navigation](simulator.md#try-shelf-navigation) · [Try sync](sync.md) · [Roadmap](roadmap.md)

**New in rounds 32–35.** On a connected build, **Home → Browse OPDS books**
opens a [BookOrbit catalog](../platforms/esp32/x4-networking.md#download-books-from-bookorbit).
The daily reader adds book art, reading activity, chapter navigation and
clearer type and dictionary controls. Host tests cover interrupted downloads
and repeated reading sessions. The physical reader downloaded an EPUB and
kept the same copy and passage after a duplicate request. The duplicate
check still required downloading and validating the whole EPUB again.

**Round 31 passed host tests and firmware builds.** A saved setup opens
on **Check progress**. Compare two passages, choose which to keep and
confirm the destination. **Cancel** keeps both saves. The same
`x4-tailnet` image can use [direct HTTPS or Tailscale](../platforms/esp32/x4-networking.md#which-connection-should-i-use).
On the X4 Pro, BookOrbit comparison worked on a previously synced book.
Another returned **No matching passage** after a successful HTTP read.

**Round 30 live results.** On one X4 Pro, three confirmed BookOrbit sends
each reused a single Wi-Fi association and Tailscale tunnel. The median
send took 38.83 seconds. The initial comparison still takes a separate
connection. Round 29 also demonstrated restore and wake on this reader.
See the [trial measurements](#x4-pro-evidence).

On round 30, **Resume reading** leaves both positions unchanged and
the image still fixes the route at build time. Standard KOSync and
direct Wi-Fi transfers have host coverage only.

**Home and Library.** The [daily reader](../platforms/esp32/README.md#reading-on-the-x4-pro-with-x4-daily)
shows the current book, artwork and a tappable reading summary.
Library keeps five full-height rows, wraps longer titles and hides
generated download names. A saved book still reopens directly.

**The timed button test improved from 25 to 50 accepted presses out of 50.**
The [daily replay](../tests/conformance/x4_daily.py) also passed ten
simulated cold wakes. See [device evidence](#x4-pro-evidence) for
the separate physical measurements.

**Web, Desktop folders and all four device profiles share Rust decisions
for opening books and returning to the shelf.** The [application guide](architecture.md#application-navigation)
describes when an adapter can resume an existing reader and when it must
open the file again. Search, settings, service setup and device I/O still vary.

**All four simulated profiles can reopen a book at a checked passage
after a turn, a type change and a rejected refresh.** Web and Desktop
have their own host tests. Kindle and Waveshare use their filesystem
adapters on the host. The X4 Pro column covers **480 × 800 portrait SD
simulation with virtual touch, page keys and desktop shortcuts**. No column
certifies a physical device.

**[Manual sync is the X4 Pro MVP](roadmap.md#x4-pro-sync-priorities).**
Open books from the shelf to read offline. In the simulator, choose
[BookOrbit → Review KOReader sync](bookorbit.md#manual-sync) to compare
and transfer progress. **Read with sync** is optional for one opening.
Automatic sync on ordinary shelf opens and closes is future work. Supported
passages work directly from the same EPUB bytes. A repack can change the
book fingerprint. Unsupported locations may offer a local estimate.
Estimates never trigger automatic restores or authorize uploads.

**Keep one reader active per book.** Automatic sync checks the remote
record before a write and reads it back afterwards. Another client can
still write between requests. If interrupted, compare again. Simulator
networking uses the computer’s connection. The [X4 Pro firmware](../platforms/esp32/x4-networking.md#send-reading-time-to-bookorbit)
records time offline by default. A manual BookOrbit comparison also sends
pending time for the open book. Changing a position requires confirmation.
Host fixtures cover direct HTTPS, Tailscale, standard KOSync exclusion and
retry after a lost receipt. Live history upload remains unverified.

**Touch navigation.** Tap a side or swipe horizontally to turn.
On the physical daily build and `x4-daily` simulator, tap the center for
the reading menu and choose **Text & layout** for typography. The connected
`x4-pro` simulator opens typography directly and includes an on-screen
keyboard for BookOrbit and search. Hold a word for half a second and
release and tap **Define** on the X4 Pro to use an installed dictionary.

## Round 44 · Footnotes and internal navigation

Use [Northern Reach](../examples/northern-reach.epub) to try **tide table**.
Open the note, follow **Return to the bell** inside it and back out. The
original passage, save and page turn count should be unchanged. Choose
**Go to** to move deliberately, then return via the controls below.

| Reader | Open a preview | Return after a jump | Evidence through `ee7fd9d` |
| --- | --- | --- | --- |
| Desktop | Click the link or press P and select an item | `[` goes back, `]` forward | 317 Desktop tests passed, including [reference flows](../platforms/desktop/src/progress/tests/reference_flow.rs). |
| Web | Tap the link or use Notes or P | Back and forward buttons or `[` and `]` | 90 WASM and Node checks, 100 Chromium checks at two widths including [offline touch and keyboard](../platforms/web/e2e/notes.spec.mjs). |
| Kindle PW5 and PW6 | Tap the link or use Tools → Notes & links | Tools → Return to passage | Five [filesystem tests](../platforms/kindle/tests/filesystem/notes.rs), staged input and display replays, mono and grayscale checks and ARMv7 build passed. |
| Waveshare SD | Tools → Notes & links | Tools → Return to passage | [Single-frame preview and return](../platforms/esp32/tests/x4_notes.rs) and desktop frame comparisons passed. |
| X4 Pro daily | Tap the underlined text or open page center → Notes & links | Page center → Jump back | [Card tests](../platforms/esp32/tests/x4_notes.rs) covered touch, keys, long notes, nested links, refused display and wake. The [simulator](../tests/conformance/x4_daily.py) measured 0 and 8 px of extra paragraph spacing in both the book and its footnote. Closing the note returned a byte-identical page. |

**Scope.** The panel shows text. A long note becomes an excerpt at 8 KiB.
The page list holds 32 links. Each preview can offer 12 nested links and
keep four previous layers. Page links and Desktop’s chapter browser
use bounded windows, so the 513th reference remains reachable. The
legacy full-list API accepts up to 512 references including images.
Supplementary XHTML outside the linear reading order
is preview-only. Jump history belongs to the open book. External links
stay offline. See [limits and scanning](architecture.md#footnotes-and-internal-navigation).

**X4 build at `ed6d683`.** The 3,699,584-byte full image passed checksum, hash, bundled
font, cover stack and offline CrossPoint restore checks. All 153 full
firmware host tests and 22 daily and power simulator checks passed.
Five repeated nested previews peaked at 103,427 additional Rust heap
bytes and retained zero in the release host test. This excludes the
open reader, stack, allocator overhead and drivers. Real device memory,
latency and touch accuracy await a [later trial](x4-batch.md#round-44--after-the-diagnostics-week).

## X4 Pro evidence

### Round 43 · Daily-driver reliability

**Software verified at `16bec6c`.** The full 3,587,168-byte X4 Pro app
passed image checksum, validation hash, bundled font and cover stack
checks and the offline CrossPoint restore rehearsal. All eight firmware
profiles passed host tests, including 153 tests for the full build.

| Check | Observed result |
| --- | --- |
| [Daily reading](../tests/conformance/x4_daily.py) and [power](../tests/conformance/x4_power.py) | 18 daily and four power scenarios passed, including 50 turns, ten cold wakes and native windows. Page and sleep frames and turn counts matched with recording on and off. |
| [Faults and storage](../platforms/esp32/src/x4/daily/diagnostics/tests.rs) | 13 release tests passed. The first touch and save faults survived a simulated restart. A broken history still allowed a turn, checkpoint and cold resume. Rotation, damaged batches and interrupted clearing were exercised on disposable cards. |
| [Controls](../platforms/esp32/tests/x4_diagnostics_ui.rs) and [export](../platforms/desktop/tests/usb_font.rs) | Five UI tests and three virtual USB transfers passed. The desktop command checked the CSV on a virtual serial port. Export and confirmed clearing kept the passage and turn count. |

Peak tracked host heap was 1,480 bytes for append, 7,624 for load and
24,608 for history plus CSV. These isolated Rust measurements exclude
stack, allocator overhead, file caches, drivers and the rest of the reader.
An abrupt reset can lose up to 31 buffered events. A failed history write
can lose a batch. See [export and privacy](usb.md#export-diagnostics).

**Physical trial in progress.** The owner verified the unplugged baseline
and enabled recording on `7b23116`. [Export, touch after USB, battery
drain, memory and page timing](x4-batch.md) remain open.

### Sleep screens

**Physical follow-up.** The previous app logged a cover limit for a
349,054-byte JPEG. The 384 KiB update at `d32f8d4` passed a simulator
comparison on that EPUB, firmware image verification and a physical boot.
The owner saw the cover on Home and during sleep. This verifies one book.
Custom image, cover update latency and touch after USB remain open.

The [daily simulator](../tests/conformance/x4_daily.py) passed 17 scenarios,
including Book cover as the default for older preferences, Minimal,
custom artwork, damaged records, cache changes and return to the saved page.
The [USB test](../platforms/desktop/tests/usb_font.rs) sent a PNG through
a private serial port, applied it on a virtual card and checked the packed
image after a restart. Desktop tests also cover JPEG conversion.
The full firmware at `7fec3d1` includes the touch retry fix. The 3,568,064-byte
image passed the checksum, image hash, cover stack checks and offline CrossPoint
restore rehearsal. See the [combined trial](x4-batch.md) for follow-up.


### X4 interface validation

The second interface pass uses the daily firmware state machine in the
[simulator replay](../tests/conformance/x4_daily.py). Virtual cards cover
chapter jumps, grouped contents, layout preview and reset, light settings,
passage filters, dictionary expansion, book actions and UTC activity.
Week and Month use a rolling 64-day UTC history and need a usable clock.
Older per-book totals remain undated.

All 15 daily scenarios and four power checks passed, including native window
replays. The full ESP32-S3 image at `ffceeb3` is 3,561,104 bytes. Its checksum,
image hash, bundled font counts and cover stack checks passed. Host tests
passed for both the full firmware (146) and direct HTTPS profile (129).

[Settings checks](../platforms/esp32/tests/x4_global.rs) use synthetic
networks and logins. Firmware fixtures exercise approval, comparison,
explicit confirmation, cancellation and read-back. A [virtual serial
test](../platforms/desktop/tests/usb_font.rs) applies a new font immediately
and verifies the saved passage and face after restart. Both regular faces
passed this check separately. Live service checks remain pending.

**Physical follow-up.** Bookerly Regular and Literata Regular each returned
a successful install receipt. The physical touch failure had no diagnostic
trace. Injecting one GT911 timeout in a host test reproduced the loss of
touch until reboot. Firmware `52b90ec` retries reads and clears with
bounded delays and cancels interrupted contacts. Confirm touch and Home
after transfer on the reader before marking recovery verified.

**Earlier interface pass**


- The [daily simulator](../tests/conformance/x4_daily.py) passed all 15
  scenarios including the native window check. A sorted grid restored
  the selected copy, focus and passage on wake, with its status updated
  to Reading. The [Library tests](../platforms/esp32/src/sdcard/library/tests.rs)
  cover page sizes of five, four and eight, saved layouts and write failures.
- Virtual cards exercised Home, global settings, per-book overrides,
  hidden footer hit targets, dictionary lookup preferences and USB entry.
  Local OPDS fixtures covered author limits, recognized downloads and
  confirmation. The index cannot identify every previously sideloaded EPUB.
- The full ESP32-S3 image built at 3,471,776 bytes with a valid checksum
  and validation hash. All 140 full-profile firmware host tests passed.
  No device flash, physical panel test or live catalog request was performed.

### Round 42 validation

- The [shared storage tests](../crates/sinopia-storage/tests/library.rs)
  cover forward and reverse traversal, wrap, missing selections and stale
  totals. A stale count cannot block a turn. Other callers retain grouping.
- [Virtual cards](../platforms/esp32/src/sdcard/library/tests.rs) showed
  13 copies as 5/5/3 in list and grid. The same book ID shares reading
  progress. At 129 files, card order remained available and the saved sort
  returned once the count was within the 128-file limit. A rejected frame,
  a linked file and interrupted rotation did not overwrite the saved view.
- The [daily simulator](../tests/conformance/x4_daily.py) reopened the
  selected copy on page two after a turn and sleep. Grid pixels, passage
  and turn count matched. All 15 daily and four power tests passed,
  including native window replays. Cross-host frame checks passed.
- The full app at `0cafd64` is 3,444,160 bytes. Offline checksum, image
  hash, cover stack checks, font counts and the CrossPoint restore rehearsal
  passed. Actual card latency, panel output and physical wake await the
  [combined device trial](x4-batch.md).

### Rounds 38–41 validation

The full X4 app with code through `ea2c77d` is 3,439,664 bytes.
The checksum, image hash, bundled font counts and offline app-slot
replacement and restoration against matching backups passed. The host
firmware tests passed in fast, connected and tailnet configurations.
No device or live account was used.

| Check | Evidence | Still open |
| --- | --- | --- |
| [Typography](../platforms/desktop/tests/advanced_layout.rs) | The desktop export and X4 editor matched every body pixel at 480 × 800 Mono1. X4 tests covered legacy defaults, cancel, reset and cold wake. [Simulator checks](../tests/conformance/x4_daily.py) measure justified margins with hyphens on and off. Web passed 96 browser tests across both widths. | Panel quality with installed TTFs. Automatic hyphenation supports US and British English, French and Spanish. |
| [Library views](../platforms/esp32/src/sdcard/library/tests.rs) | Both synthetic PNG and progressive JPEG grid thumbnails matched Home. Sorting, duplicate paths, cancelled scans, rename, removal and fallback passed. The Xtensa checks measured individual frames of 96 bytes for Home lookup, 144 for grid load, 2,336 for PNG and 29,344 for JPEG construction. | Full stack depth, card latency, real covers and PSRAM fragmentation. Large images can still fall back. |
| [Reading tools](../platforms/esp32/tests/x4_passages.rs) | Touch and button selection, cancel, reflow, restart, jumps and removal after a refused refresh. Saved highlights and chapter jumps preserved the turn count. Three tap mappings have [device adapter tests](../platforms/esp32/tests/x4_tap_zones.rs). | Physical targeting and highlight contrast. Selection begins and ends on one page. |
| [Sync](../tools/koreader/kosync/tests/protocol/seekable/manual/wrapped.rs) | 84 protocol tests including exact restore and send on wrapped and reordered fixtures. Ambiguous offsets and changed books stayed blocked. | Live KOReader and BookOrbit comparison on the book that showed “No matching passage”. |
| [Repeated reading](../platforms/esp32/tests/x4_daily_soak.rs) | Release host test across ten boots, 30 cycles and 61 turns held 58,267 bytes in 33 allocations between cycles, peaked at 317,006 bytes and released all tracked allocations at drop. Native simulator window sleep and wake, virtual serial Literata, ESP32 and Kindle frame checks passed. | Counts include host Rust allocation requests, including codec headroom probes. They exclude stack, allocator overhead, other threads, panel and radio resources. Physical memory and power remain unmeasured. |

### Round 37 validation

The full X4 Pro app built from `8930862` is 3,309,376 bytes. Its image
checksum, validation hash, bundled font counts and offline CrossPoint
restore rehearsal passed. At the end of round 37 the physical reader
was still on round 36.

| Check | Evidence | Still open |
| --- | --- | --- |
| [Desktop to X4](../platforms/desktop/tests/usb_font.rs) | Real CLI over a macOS pseudo-terminal, fragmented reads and unrelated console lines. A bundled font fixture and a 319,964-byte Literata Regular TTF both survived a simulated cold start, selection and a duplicate upload under a different name. Passage and turns matched. | Physical USB timing and detection, Linux serial hardware, Bookerly and actual panel output |
| [Transfer lifecycle](../platforms/esp32/tests/x4_usb.rs) | Touch and key entry, cancel, Home, Power, lost connection, rejected display and per-book isolation. Packet tests cover offsets, integrity, timeouts and missing final receipt. | Board input during upload, cable loss and return to console logging |
| [Storage](../crates/sinopia-device/src/typography/installed/install/tests.rs) | Temporary cards, checksum and renderer rejection, duplicate and capacity checks, staged readback and no replacement | Real FAT behavior on interruption and available PSRAM with a book and fonts loaded |

The [allocation test](../platforms/esp32/src/x4/daily/usb/receive/tests.rs)
limits the maximum-size reservation and cancellation path to 1.5 MiB
plus 4 KiB of incremental Rust heap and checks that it is released.
This excludes the active reader, driver, stack, font parser and final card
write. The firmware host suites passed 65 fast, 124 connected, 140 full
and 23 full release review tests. The desktop simulator passed 150 tests.
The daily replay passed 13 tests and skipped the native window case because
it required a display. The regular simulator has no serial port. The USB
test supplies one through the same daily reader host interface.

### Round 36 validation

The production code at `b96260a` and [full build command](../platforms/esp32/build_x4.py)
at `d4e20d7` produced a 3,287,920-byte app. Image validation, bundled-font
counts and the offline app-slot replacement and CrossPoint restore rehearsal
passed. The compiled cover cache and decoder frames were 240 and 29,344
bytes. These are individual compiler frames. Runtime stack headroom and
PSRAM with custom fonts, SD and Wi-Fi still require measurement.

| Area | Verified locally | Still open on the reader |
| --- | --- | --- |
| [Settings](../platforms/esp32/tests/x4_global.rs) | Distinct service logins, preferred visible network across services, canceled scan, private and direct routes, off after restart, damaged switch stays off | Migration on the existing card and switching locations |
| [Reading](../platforms/esp32/tests/x4_appearance.rs) | A Liberation TTF fixture on a virtual card, defaults, book override, reset, exact passage and turn count after restart | Bookerly and Literata files, legibility and memory under load |
| [Shelf and artwork](../platforms/esp32/src/x4/daily/cover.rs) | 12 + 1 EPUBs as 5/5/3, supported wrapper around a declared JPEG, private fallback codes for missing or unsupported art | Actual problem books. PNG and progressive JPEG still use an illustration |
| [Catalog](../platforms/esp32/src/x4/daily/catalog.rs) | Recognized acquisitions offer Open and Download again. Local opening checks identity and retains progress without a new request | Live catalog after a new import. Older and ambiguous entries can require another download |
| [Manual sync](../platforms/esp32/src/x4/daily/review.rs) | Separate missing record, unsupported passage and timeout results. Synthetic restore, upload, cancellation and retry | Repeat three read-only comparisons and measure memory recovery on one EPUB |

The full profile passed 134 host firmware tests and 23 release review
tests. The desktop simulator passed 150 tests. The daily replay passed
13 non-window checks. The native window case was skipped. ESP32 and
Kindle frame checks, shared Rust tests, portable target checks and
architecture checks passed. The physical results below predate round 36.

### Earlier X4 Pro evidence

**Physical retest · `2e0e29f`.** Home worked on the previously failing book
and after switching away and back. Eight consecutive turns included a full
refresh on turn six. The screen stayed clear and battery readings agreed.
The reader reported at least 9,692 bytes of unused stack through the turn
test. See the [combined trial](x4-trial.md#physical-results) for timing.
The owner opened Contents by touch and key. Cancelling and applying
type changes preserved the passage. Reading totals counted only the
eight turns. No installed dictionary was available for lookup.
With USB disconnected, Power restored the page and light level.
The same book compared over Tailscale after wake without a new sign-in.
One earlier connection timed out before a response. The successful
comparisons do not establish a fix for the other book's unmapped save.

**Combined trial · `22316aa`.** The saved page, reading footer, Home
and activity worked on the first book. After switching books, trying to
go Home triggered five stack overflows and restarts. The reader returned
to ready. [Trial details](x4-trial.md#physical-results) include recovery
checks and the remaining steps. The follow-up build `2e0e29f` separates
JPEG decoder construction from header parsing. The Xtensa cover lookup
frame dropped from 29,472 to 256 bytes. The separate constructor still
uses 29,344 bytes. These are compiler frame sizes, not measured headroom.

**Round 35 · host reliability checks · `fb5b067`.** The
[offline test](../platforms/esp32/tests/x4_daily_soak.rs) ran 30 reading
cycles across ten simulated cold boots with a small cover and dictionary.
Home, activity, Contents, type cancellation, lookup and page turns returned
to the same passage with 58,275 bytes in 32 live allocations after every
cycle. The release run peaked at 115,095 bytes and returned to zero on
each reader drop. This counts the test thread’s requested Rust heap.
It excludes fixture setup, stack, allocator overhead, radio, peripheral
buffers and actual ESP32 memory fragmentation.

The [connected worker test](../platforms/esp32/firmware/src/x4_board/daily/workflow/soak.rs)
repeated eight cycles per route in release mode with a 16-descriptor
process limit and a 48 KiB network worker stack. The direct and private
fixtures exercised cancellation, failed station shutdown, occupied SD
staging slots, retries, duplicate downloads and sleep/reopen. Each cycle
checked the existing book, reading position and turn count.

A [fragmented download](../platforms/esp32/firmware/src/x4_board/daily/review/catalog/tests.rs)
of 1 MiB plus 123 bytes needed 257 calls to append 7,454 fragments.
This measures calls to the staging file. Actual FAT writes, stalls and
radio energy require the device. A rejected catalog repaint also has
a [return-to-Home check](../platforms/esp32/src/x4/daily/catalog/tests.rs).

| Round 35 image | Application bytes | Network options |
| --- | ---: | --- |
| `x4-fast` | 2,091,344 | Offline |
| `x4-connected` | 3,141,072 | Direct HTTPS |
| `x4-tailnet` | 3,195,376 | Direct HTTPS and Tailscale |

Each release image passed the offline slot replacement and CrossPoint
restore rehearsal. Route coverage used host fixtures. The later
[combined trial](x4-trial.md) included the footer and Home fix.

**Round 34 · chapter navigation and reading controls.** The
[daily simulator](simulator.md#try-the-x4-pro-daily-firmware-controls)
opens Contents by touch and by key. The new chapter survives restart with
zero extra page turns. [Mounted tests](../platforms/esp32/tests/x4_chapter.rs)
reject stale positions and handle failed display or SD operations. Portrait
type and dictionary controls have host coverage. Key timing, legibility
and long-chapter latency on hardware remain open.

**Round 33 · host and build checks.** Home can display a declared
single-scan JPEG cover from a streamed EPUB. A desktop fixture exercised
the JPEG, missing-art and low-memory paths, book and session totals,
touch and keys, and return to the same page on a 48 KiB release thread.
The shelf uses text metadata. No per-row artwork is decoded. See the
[image budgets](architecture.md#x4-pro-application). The physical retest
above measured task headroom across Home and reading. It did not isolate
the decoder's time or memory use.

**Round 32 · BookOrbit OPDS.** The [board workflow](../platforms/esp32/firmware/src/x4_board/daily/workflow/catalog.rs)
tested both direct and private downloads using simulated stations and
servers. The reader opened the downloaded book offline and resumed
after restart. Host tests also cover rejected URLs, malformed framing,
aborted writes, stale files, duplicates and damaged EPUBs. For live catalog results see the
[combined trial](x4-trial.md#physical-results). Power interruption during
download is still untested on hardware.

**Round 31 · offline verification · `d80a124`.** The
[firmware workflow](../platforms/esp32/firmware/src/x4_board/daily/workflow.rs)
ran with synthetic Wi-Fi, peers and servers. Both KOSync and BookOrbit
restored and published exact positions over both routes in one image.
A saved account survived restart and waited for an explicit check.
Direct requests opened no tunnel. Private requests made no station DNS
lookup for the sync host. A lost receipt led to a fresh check without
another write. Rendered 480 × 800 frames were inspected on the host.

All eight firmware host profiles passed, including 116 tests on
`x4-tailnet` and 101 on `x4-connected`. Each connected profile also
passed 14 release review tests with a 48 KiB worker stack. The comparison
uses up to 192 input bytes per excerpt and a 2,548-byte line buffer.
These bounds exclude the book, display, radio and TLS allocations.
The three ESP32-S3 release images passed offline app replacement and
CrossPoint recovery rehearsals on copies. No device or live service
was used. Physical memory, latency and input behavior remain unmeasured
for this revision.

| Round 31 image | Bytes | Connection |
| --- | ---: | --- |
| `x4-fast` | 1,942,208 | Offline |
| `x4-connected` | 2,910,928 | Direct HTTPS |
| `x4-tailnet` | 2,965,232 | Direct HTTPS or native Tailscale |

**Round 30 · live BookOrbit sends · `cfe5d04`.** The 2,950,480-byte
`x4-tailnet` image replaced round 29 in the active app slot. The whole
slot, bootloader, partition table and boot selector verified before and
after the write. The card mounted and the hardware clock was accepted.

The [serial verifier](../platforms/esp32/verify_x4_sync.py) accepted three
consecutive check and send pairs on USB. Each check released the radio
before the decision. Each send used one Wi-Fi setup, one native tunnel
and three separately verified TLS connections for the comparison, update
and read-back. All 12 responses were HTTP 200. The tester confirmed all
three sends worked. No new sign-in prompt was logged.

| Pair | Check | Confirmed send | Send window low, internal | Free internal at radio release | Free internal at result screen |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 24.31 s | 39.11 s | 30,279 B | 141,175 B | 192,291 B |
| 2 | 31.24 s | 38.83 s | 28,331 B | 140,783 B | 191,911 B |
| 3 | 37.04 s | 25.44 s | 27,387 B | 140,311 B | 191,443 B |

The reader timed each operation separately, excluding user input and
panel refresh. Tailscale startup through enrollment took 24.60, 24.67
and 11.46 seconds of the three sends. Round 29's single 79.15-second
send is a reference point. Network conditions and timing boundaries vary.

The largest free internal block was 31,744 bytes at all six releases
and 49,152 bytes on each result screen. Free internal memory there fell
848 bytes from the first send to the last. The lowest running minimum
reported after worker completion was 23,976 bytes. USB disconnected after
the final result, before an extended idle sample. Three pairs cannot
establish long-term stability. Battery use, interrupted transfers
and independent verification on a second client remain untested.

**Round 30 · offline integration · `cfe5d04`.** The [firmware worker](../platforms/esp32/firmware/src/x4_board/daily/review/tests.rs)
released the initial connection before asking for a decision. With a
synthetic server it used one station, one clock check and three TLS
sessions per confirmed send. The native path opened one tunnel and
rechecked the approved name and peer. A changed route, failed TLS close
or cancellation stopped reuse. After a lost receipt, the next manual
check read the server without resending.

| Measurement | Earlier | Round 30 | Scope |
| --- | ---: | ---: | --- |
| Detached review | 1,500 B | 491 B | [Rust host fixture](../tools/koreader/kosync/HANDOFF.md#memory-during-confirmation) |
| Live Rust heap at PUT entry | 4,716 B | 758 B | Same fixture, excludes TLS, tunnel, stack and allocator overhead |
| Peak including EPUB scan | 58,298 B | 57,049 B | Same fixture, one short EPUB |

The [ESP32-S3 emulator](../platforms/esp32/tailnet/README.md) performed
three TLS exchanges over local interfaces and rejected a mismatched
hostname. Free internal bytes after each close were 321,743, 321,531
and 321,323. The largest block stayed at 237,568 bytes and free PSRAM at
8,385,924 bytes. This short run excludes the physical radio, live tunnel
and reader. It cannot establish long-run stability or a speedup.

All eight firmware host profiles passed, including 100 direct Wi-Fi
tests and 115 native tests. Both connected profiles passed 14 release
review tests with a 48 KiB worker stack. Tests covered failed display
updates, SD rollback under file-handle pressure, offline lookup, reading
time and repeated Web handoffs against a synthetic service.

All three Xtensa images passed image validation, the font check and an
offline app-slot replacement and CrossPoint restore rehearsal. The
`x4-fast` image was 1,934,976 bytes, `x4-connected` 2,903,264 bytes and
`x4-tailnet` 2,950,480 bytes. Only the last was installed.

The [physical trial procedure](../platforms/esp32/x4-networking.md#remaining-physical-measurements)
measures each operation separately. Round 29 recorded the running heap
minimum and timed only the connection intervals. Round 30 includes local
confirmation work under the station lock. Compare like intervals.

**Round 29 · live BookOrbit transfer · `1a2be90`.** The 2,961,808-byte
`x4-tailnet` image replaced the earlier app in the same slot. The full
slot, bootloader, partition table and selector verified. The settings
partition stayed in place. Startup accepted the hardware clock.
The reader used the saved Tailscale authorization through the update.
The serial monitor reconnected after a 3.23-second gap during the first
connection. All six requests logged verified TLS and HTTP 200.

| Action on one EPUB | Connection time | Observed result |
| --- | ---: | --- |
| Check before restore | 24.37 s | Server ahead |
| Confirm restore | 16.39 s | Expected passage opened and returned after sleep and wake |
| Check after a page turn | 31.68 s | Reader ahead |
| Confirm send | 79.15 s | Fresh comparison, update and matching read-back. Reader showed **Progress sent / Server verified** |

Times span station start to release and exclude UI refresh and user
input. The three send exchanges took 16.54, 31.22 and 31.37 seconds.
Minimum reported free internal heap fell to **2,335 bytes** during the
send. The reader reported 142,071 bytes free after the job. Measure
repeated transfers before drawing conclusions about memory stability.

USB stayed connected. The card closed and remounted. The tester confirmed
the same page on wake, but the trace did not identify a hardware wake
source. The X4 checked its own upload. An independent client, other
EPUBs and interrupted live transfers remain untested.

**Round 29 · host and build checks.**
The [portrait workflow](../platforms/esp32/firmware/src/x4_board/daily/workflow.rs)
ran the real reader, worker, EPUB mapper and HTTP encoder with mock
peripherals and transport. Both connected profiles and both providers
restored a passage after confirmation and reopened it after restart.
A rejected prompt refresh could not authorize a change. A failed display
or SD save retained the previous position. The next real page turn counted
once and offline lookup worked after the transfer.

The [send tests](../platforms/esp32/firmware/src/x4_board/daily/workflow/publish.rs)
verified a fresh comparison, one PUT and a matching GET. A stale read-back
produced **Send uncertain**. A changed server record before confirmation
blocked the write. A [Chromium and Rust fixture](../tests/conformance/x4_sync.test.mjs)
exchanged exact positions through one synthetic peer.

All eight board host profiles passed, including 96 tests for Wi-Fi and
108 for native Tailscale. Both connected profiles passed 12 release review
tests with a 48 KiB worker stack. The Xtensa images passed the offline
CrossPoint app-slot recovery rehearsal.

| Image | Bytes | Device trial |
| --- | ---: | --- |
| `x4-fast` | 1,937,280 | Offline only, unflashed |
| `x4-connected` | 2,911,408 | Direct HTTPS, unflashed |
| `x4-tailnet` | 2,961,808 | Installed, live BookOrbit restore and send verified |

Restore reuses the book frame but temporarily needs another reader and
EPUB handle. In round 29 each HTTPS exchange released the radio. Publishing
required three connections after the initial check. The host measurements
exclude the real panel, SD, Wi-Fi, native peer map and TLS buffers.

**Round 28 · persistent sign-in and live BookOrbit · `48f5b8a`.**
The private 20 KiB settings backup matched the device before the app
write and again before restart. The full active slot, bootloader, partition
table and selector verified. The first screen refreshed in 2.04 seconds.
The reader accepted the running hardware clock. Each manual check found
the peer, verified TLS, received HTTP 200 and released the station.
The tester confirmed **Server is ahead** on all three checks.

| Physical check | Approval required | Wi-Fi start through release | Largest free internal block before TLS |
| --- | --- | ---: | ---: |
| First enrollment | Yes | 65.46 s including approval | 28,672 bytes |
| Reopened setup | No | 18.33 s | 17,408 bytes |
| After Power wake from deep sleep | No | 19.46 s | 14,848 bytes |

Times come from filtered serial events and exclude rendering the result.
USB remained connected. The reader closed the card, entered deep sleep
and reported Power wake before the third check. A full power loss and an
app update with a saved identity remain untested. No progress was written
to the server or restored on the reader.

The lowest reported free internal heap was 11,995 bytes across these
checks. Large TLS allocations can now use PSRAM. The earlier failure did
not recur, but the previous trace cannot establish its cause. Restoring
the app alone leaves the saved identity in internal flash.

**Offline checks for the same build.**
All eight firmware host profiles passed. The 2,785,152-byte native
app passed the offline CrossPoint slot restore rehearsal. The
[ESP32-S3 probe](../platforms/esp32/tailnet/main/identity_test.h) retained
the same public keys across restart, advanced the handshake timestamp,
refused enrollment with a damaged record or full storage and generated a
fresh identity after local sign-out. An unrelated namespace survived.
The isolated TLS fixture returned HTTP 200 for a synthetic BookOrbit GET
and rejected an incorrect certificate name. It uses no live tailnet.

**Round 28 · hardware clock and live enrollment · `702aef3`.** This
2,775,360-byte app was built before the main branch incorporated the new
EPUB and desktop commits. Its ESP32 source matches integrated `104ba19`.
The full slot, bootloader, partition table and selector verified. Startup
accepted two advancing BM8563 readings. No hardware calendar write was
needed. Check progress obtained IPv4 in 3.05 seconds and requested
approval about eight seconds later. Tailscale enrollment and authenticated
peer selection succeeded. About 5.8 seconds later, the connection failed
with Wi-Fi still associated. The log cannot distinguish tunnel routing,
TLS, HTTP or teardown. Minimum free internal heap reached 9,939 bytes
during the run. That measurement alone does not establish allocation failure.

The [Sinopia calendar](../platforms/esp32/firmware/src/x4_board/clock.rs)
passed blank, invalid and stopped clock tests, network time writeback and
simulated restart. Isolated ESP32-S3 loopback accepted two synthetic
replies after one dropped request and used a mock calendar. On hardware,
the earlier `687e75b` build timed out on the first time packet and missed
the two remaining lookups. Initializing an empty physical clock from the
network remains unverified.

**Round 28 · password recall and DNS fix · `e5b26f9`.** The 2,770,496-byte
`x4-tailnet` app passed full slot, bootloader, partition and selector
verification. The X4 mounted its card and reported ready after 2,784 ms.
A [host test](../platforms/esp32/firmware/src/x4_board/daily/workflow.rs)
opened a new reader and repeated the comparison without retyping either
password for both providers. **Remember → Passwords** is opt-in. Treat
the removable card as sensitive because the masking is reversible.
On hardware, reopening setup showed both passwords saved. Test Wi-Fi
obtained an address without retyping. On two progress checks the first
time server resolved. Wi-Fi shut down about 2.1 and 6.1 seconds later
without a clock-ready event. These timings are consistent with a missed
time reply and a later lookup timeout respectively. The logs do not
establish the cause. The subsequent physical trials reused the saved form.

**Round 28 · physical installation · `b0bce6e`.** Both recovery copies
matched. The reader identity, complete app slot, bootloader, partition
table and slot selector verified before and after the app-only write.
The reader mounted the card and reported touch and frontlight available.
The first full refresh took 2,062 ms, including 1,709 ms of panel time.
Test Wi-Fi and Check progress each obtained IPv4 in about three seconds.
Check progress released Wi-Fi 110 ms later and reported a time sync failure.
No approval prompt appeared. Neither enrollment nor BookOrbit was tested.

**Round 28 · clock follow-up.** ESP32-S3 QEMU reproduced a failure before
the first DNS answer arrived. The firmware misread lwIP's pending status.
After the fix, a loopback test resolved two names, accepted two agreeing
synthetic time samples and set the emulated clock. The 2,766,432-byte
`x4-tailnet` build passed the offline CrossPoint restore rehearsal.

**Round 28 · host and firmware · `b0bce6e`.** The [board workflow](../platforms/esp32/firmware/src/x4_board/daily/workflow.rs)
ran both providers against synthetic replies, retained the form after
Test Wi-Fi, saved and forgot public defaults, and returned to the same
passage without a turn. All eight mock profiles passed, including 85
native-profile and 78 ordinary HTTPS tests. The release images passed
font, image and offline app replacement and CrossPoint restore checks.

| X4 image | Bytes | Manual comparison |
| --- | ---: | --- |
| `x4-fast` | 1,929,792 | Offline |
| `x4-connected` | 2,726,192 | Ordinary HTTPS |
| `x4-tailnet` | 2,766,496 | Authenticated tailnet peer only |

**Round 28 · isolated ESP32-S3.** The [627,936-byte QEMU probe](../platforms/esp32/tailnet/README.md)
passed full and short name selection, ambiguity, removal and expiry
fixtures, ten client lifecycles, a local TLS GET and wrong-name rejection.
The largest free internal block stayed at or above 196,608 bytes in the
lifecycle samples. These exclude live Wi-Fi, the TLS exchange and reader.
No physical installation or enrollment was part of this check.

**Round 27 · Wi-Fi discovery · `8983cf6`.** The 2,723,440-byte
`x4-tailnet` image passed the offline recovery rehearsal and 76 board
host tests. The full app slot and boot metadata verified before and
after the app-only installation. The owner confirmed the picker showed
their network. Full refreshes during typing, masked password entry and
manual UTC and peer address fields interrupted the trial. Discovery
alone does not confirm association, enrollment or BookOrbit access.
The [network picker](../platforms/esp32/x4-networking.md) supports
selection, rescanning, cancellation and manual entry. Discovery runs
only when the reader selects the Wi-Fi name or requests a rescan.

**Round 27 · physical installation · `d86a102`.** Both private backups
matched. Device identity, boot metadata and the full previous app slot
verified before the app-only write. The complete 6.25 MiB slot, bootloader,
partition table and selector verified afterward. The card mounted, the
first full refresh took 2,045 ms and the reader reported ready with
touch and light enabled after 2,654 ms. These are startup measurements.

**Round 27 · firmware and isolated tests · `d86a102`.** The native
`x4-tailnet` app is 2,711,008 bytes. The ordinary HTTPS build is 2,672,992
bytes and `x4-fast` is 1,892,144 bytes. All three passed image checks
and simulated app replacement and CrossPoint restoration. The native
host suite passed 75 tests, including form entry, private approval,
one read-only comparison and return to the original frame. The host
supplied a simulated peer and server.

**Round 27 · virtual board.** The [624,560-byte probe](../platforms/esp32/tailnet/README.md)
passed ten offline MicroLink lifecycles. Internal free heap fell by up
to 53,144 bytes and PSRAM by 21,824 bytes during those samples, before
the TLS test. The smallest sampled largest free internal block was
196,608 bytes. The probe also verified the approval-to-peer-map wait,
completed a local TLS BookOrbit GET with the original SNI name and rejected
the wrong hostname. QEMU had no external interface. No live tunnel,
Wi-Fi, enrolled reader, power or combined reader peak was measured.

**Round 26 · offline device · `6192e41`.** Both flash backups, the installed
slot and boot metadata matched before writing only the 1,889,760-byte
application. The full slot, bootloader, partition table and selector
verified afterward. Both panel probes passed, the card mounted and the
saved book reopened after USB reset. The first full refresh took 2,042 ms
(354 ms transfer and 1,688 ms panel). The gauge showed 100% and charging.
This startup does not measure page-turn speed, Power wake or drain.
The USB capture contained no page-button events. Physical checks still
open on this build include both Book actions shortcuts, 50 deliberate
turns, cleanup clarity, ten battery-only Power cycles, frontlight
persistence and overnight drain.

**Round 26 network experiments.** The 2,670,208-byte `x4-connected` image stayed
off the device. Both builds passed the offline CrossPoint restore rehearsal.
The [standalone MicroLink probe](../platforms/esp32/tailnet/README.md)
passed ten offline startup and shutdown cycles in QEMU. A real lwIP socket
bound to the synthetic interface and failed to bind after its removal.
Direct and relay transfers used simulated providers on the host. There
was no enrollment, online tunnel or live BookOrbit comparison.

**Reliability fixtures.** Host tests counted 50 turns and 60 active
seconds across two books and ten cold sleeps, including interrupted saves.
The large dictionary validation read each index byte once. Lookup tests
covered cancellation, damage, repair and two cold sleeps. Synthetic trace
tests reject missing steps, skipped cleanup, failed saves and USB restarts.

**Library follow-up.** The updated daily reader replaces Find with the
page number. A long press on a row or holding both page keys opens
Book actions directly. [Shelf tests](../platforms/esp32/tests/x4_shelf.rs)
compare both paths and verify the selected book receives the mark.
The round 26 and 27 builds include this change.

**Round 25 · offline device · `7d7fb87`.** The previous app slot and boot
metadata matched the recovery records. Only the 1,894,848-byte `x4-fast`
app was written. The full 6.25 MiB slot, bootloader, partition table and
selector verified afterward. Both QY probes passed, SD mounted and a saved
book reopened on USB reset. First full refresh took 2,050 ms (354 ms
transfer and 1,696 ms panel). This gives no new differential turn timing.
In this build Library → Find searched across folders for favourites,
finished, unfinished or recently opened books. Saves stay under `/Sinopia`.
The owner confirmed that Find opened, Back returned to the shelf, and
the book reopened. After a page turn on battery, Power sleep and wake
returned to the same passage. Individual Find results remain untested
on the device. The owner found the purpose of Find unclear.

**Round 25 · connected experiment.** The 2,674,400-byte `x4-connected`
image was built and kept off the device. Both images passed an offline
CrossPoint restore rehearsal. Host tests exercised form entry, simulated
Wi-Fi and an exact, read-only progress comparison, including cancellation
on sleep. The optimized host worker passed with a 48 KiB stack. Real
Wi-Fi, TLS, peak memory and radio shutdown are unmeasured. Physical
testing stays offline until native Tailscale can reach this BookOrbit
deployment. The firmware cannot yet apply or publish a position.

**Battery check on the previous build · `124e1be`.** The owner reported
six consecutive turns, a clear page and the same passage after Power sleep
and wake with USB disconnected. This covered the expected sixth-turn
cleanup interval without a serial trace to identify the waveform. Longer
physical checks remain open (50 presses, ten sleep cycles, ghosting,
frontlight persistence and overnight drain).

**Controls follow-up · `124e1be`.** The original fast build appeared
to wake on USB connection but failed to respond to Power. The updated
firmware asserts the battery latch early and holds it through sleep.
[Daily replay](../tests/conformance/x4_daily.py) checks the Home pad,
restart without sleep and Power sleep and resume.

**Physical installation.** Both recovery copies, the previous slot and
boot metadata matched before writing the 4,231,968-byte app. The whole
active slot, bootloader, partition table and selector verified afterward.
Both panel probes passed and the card mounted. The initial refresh took
2,043 ms. Reopening the serial monitor coincided with a second USB reset.
Both starts reported `power_wake=false` and restored the same passage.

**Battery sleep and resume · `124e1be`.** Before round 25 the owner confirmed one
successful cycle on the X4 Pro with USB disconnected throughout. A tap
on top-right Power showed Sleeping. A second tap returned to the same
page. The battery test had no serial log, so the hardware wake cause
remains unverified. A second battery check is recorded above.

**Round 24 · `e727b6e`.** The [timed host test](../platforms/esp32/firmware/src/x4_board/daily/input/tests.rs)
places the second key press during, across or immediately after a 2.08 s
step. The previous foreground loop missed every second press. A 10 ms
worker with one pending action handled all 50. Bursts can exceed that
slot, and touch during redraw is still discarded. The [panel tests](../platforms/esp32/firmware/src/x4_board/differential/tests.rs)
check refresh order, cleanup, failure handling and previous-image sync.
Neither host timings nor QEMU measure the physical waveform.

The daily simulator and firmware share Home, full-height shelf controls,
the reading menu and frontlight settings. The jacket uses the title and
an illustration. Totals are for the current book. No calendar streak is
inferred from undated time.

**Physical fast trial.** A USB interruption stopped the first preflight
before writing. Three subsequent checks matched the prior app slot and
boot metadata. Only the 4,230,144-byte `x4-fast` application was written.
The entire slot, bootloader, partition table and selector verified afterward.
Both QY probes matched, the personal card mounted and Sinopia opened a book.

| Physical operation | Transfer including plane sync | Panel phase | Display total | Sampled input through post-display work |
| --- | ---: | ---: | ---: | ---: |
| Initial full refresh | 354 ms | 1,709 ms | 2,063 ms | — |
| First button turn | 264 ms | 778 ms | 1,042 ms | 1,142 ms |
| Second button turn | 264 ms | 769 ms | 1,033 ms | 1,481 ms |

Both differential turns advanced the passage and incremented the counter
once. These two refreshes took about 46% less time than round 23 full
refreshes, still above the 500 ms target. The step timer excludes time
waiting for debounce or a queued press. A subsequent overlay and the
sleep screen used full refreshes. The firmware reported the card closed.
That trial left a longer button sequence, sixth-turn cleanup, ghosting,
Power wake, frontlight output and overnight drain unconfirmed.

**Round 23 daily build · `a1c1310`.** The original recovery files and previous
slot were checked before writing only the 3,812,544-byte application.
The full active slot verified afterward, along with the unchanged
bootloader, partition table and selector. Sinopia remains installed.
The flash backups exclude SD data. Saves stay under `/Sinopia`.

Both QY probes matched before the switch to hardware SPI. The first six
full refreshes took **1,921–1,942 ms** each, about 69% less time than
the previous build. Transfer took 222 ms each and the panel phase took
1,699–1,720 ms. The first three button turns took 2,078, 2,055 and
2,474 ms from sampled input through post-display work. These timings
exclude button debounce and do not measure when the image became readable.
A button returned to the shelf and a tap opened a book.

A saved passage reopened on ordinary startup. The physical trial did not confirm Power wake.

The [shared reading loop](../platforms/esp32/src/x4.rs) runs on the
simulator, emulated ESP32-S3 and the physical board. The [daily controls](../platforms/esp32/src/x4/daily.rs)
run on the physical board and offline simulator. The X4 Pro column in
the feature matrix covers the connected simulator (`x4-pro`) unless a
row explicitly names the offline profile.

**Earlier personal-card trial · `674745b`.** Integration verified the original
active slot and boot metadata, installed only the 2,982,208-byte
`x4-daily` application and checked it and the unchanged bootloader,
partition table and selector.

Both QY probes matched. SDMMC mounted, the touch and light drivers
initialized, and the first shelf frame reported five entries. The
firmware acknowledged a book open, a turn from chapter index 0 to 1,
a shelf return and another open. The reader reported that it mostly
worked and felt slow. Six display transactions took 6,211–6,232 ms each,
excluding layout and saves. That build did not distinguish taps from keys in its logs.

**Earlier bundled-book trial.** Two complete 16 MiB flash reads matched after USB
retries. CrossPoint needed manual intervention after that reset. Before
the trial, the bootloader, partition table, OTA selector and active app
slot matched the backup. The first bundled-book build (`65f3e4b`) displayed
*The Tide Clock* upside down. Both builds read the QY UC8179 signature
twice before driving the panel. The corrected build (`8f29d55`) rotates
the wire image 180°. Neither trial mounted the SD card. The corrected
build reported the first refresh complete. Upright text and page-key
operation were unconfirmed at the end of that trial.

**Recovery.** After the second trial, the original CrossPoint application
was written back over USB. Digest verification matched the entire 6.25 MiB
active slot, bootloader, partition table and both selector sectors against
the preflight copy. This tests manual app restoration on this unit. It
does not verify a full-chip replacement or automatic OTA rollback.

| Workflow | Host evidence | ESP32-S3 in QEMU | Physical X4 Pro |
| --- | --- | --- | --- |
| Touch, page keys and panel transfer | [Simulator frames](../tests/conformance/x4_power.py) independently repacked into portrait and rotated panel bytes | [Seven steps](../platforms/esp32/README.md#x4-pro-virtual-reader) matched the host on one bundled EPUB, including a rejected transfer | QY UC8179 and GT911 identified. Touch opened a book. Two differential turns logged. Six consecutive turns confirmed on battery with `124e1be`. |
| Panel failures | [Transport tests](../platforms/esp32/src/x4/panel/transactions.rs) stop on failed writes, abort once and allow a subsequent transfer | Injected a row failure at index 240 and a timeout after eight BUSY samples. Neither probe accepted a frame. | Virtual polls give no physical timing or recovery guarantee |
| Suspend and wake | Ignored input, retained overlay, failed wake, retry and [paused statistics](../crates/sinopia-device/src/history.rs) | Ignored a page key while suspended and repainted the retained page on wake | Same-page Power sleep and resume confirmed on battery twice with `124e1be` and once with `7d7fb87`. The 15-minute timeout, battery reading and frontlight output remain unconfirmed. |
| Storage and resume | [Interrupted FAT writes](../platforms/esp32/tests/x4_storage.rs), backup recovery, renamed books and [X4 Pro/PW6 reflow](../tests/conformance/x4_resume.py) | [Two boots](../platforms/esp32/README.md#persistent-virtual-reader) matched the simulator at chapter index 1, byte 774, size 25, two turns and panel CRC `06d9bfc1`. Brightness 35 and warmth 70 survived restart. A bad marker left the volume untouched. | [SDMMC](../platforms/esp32/firmware/src/x4_board/card.rs) mounted a personal card and read an EPUB. A saved passage reopened. Sudden power loss unverified. |
| Board and recovery | [Eight profiles](../platforms/esp32/README.md#physical-x4-pro) passed mock-bus tests. Fast, connected and tailnet release images passed the recovery rehearsal. | The daily profile also stopped on an unidentified panel. Restoring the CrossPoint app reproduced the disposable image byte for byte. | ESP32-S3, 16 MiB flash, 8 MiB PSRAM. USB app restoration verified against the backup. |
| [Connected setup](../platforms/esp32/x4-networking.md) | Buffered keyboard bursts, sensitive full refreshes, scan and manual entry, forgotten and damaged profiles, cancelled approval and two-source time fixtures | Loopback DNS and two synthetic time samples. No public time service. | Saved passwords survived reboot. Hardware UTC accepted. Network time bootstrap still unverified. |
| Native Tailscale | [Pinned HTTPS](../platforms/esp32/firmware/src/x4_board/network/tests/native.rs) with one tunnel per confirmed send, rejection of changed peers and teardown. Recalled identity still requires a live map. | Identity across restart, local sign-out, storage failure, synthetic MagicDNS, private route guards, three TLS exchanges and hostname rejection. | Authorization survived deep sleep on `48f5b8a` and app updates. Three sends each used one tunnel on `cfe5d04`. |
| Manual KOReader Sync | [Passage comparison](../platforms/esp32/src/x4/daily/transfer.rs) and [firmware worker](../platforms/esp32/firmware/src/x4_board/daily/review.rs) tested restore, send, cancel and read-back for both server types on both routes. | Synthetic GET over local TLS | Live BookOrbit restore, wake and send on `1a2be90`. Three verified sends on `cfe5d04`. With Tailscale on `2e0e29f`, one book compared correctly and another had no matching passage. Direct HTTPS is still untested on hardware. |
| OPDS acquisition | [BookOrbit workflow](../platforms/esp32/firmware/src/x4_board/daily/workflow/catalog.rs) on direct Wi-Fi and Tailscale. [Validation and publication](../platforms/esp32/src/sdcard/import/tests/catalog.rs) in `/Sinopia/Books`. | No download | On `2e0e29f` over Tailscale, browsing, Cancel, import and repeat download worked. One copy remained at the saved page and the sync profile survived. |
| Resource use | [Dictionary](../platforms/esp32/tests/x4_dictionary.rs) cancellation between 64-record batches and [manual sync](../tools/koreader/kosync/HANDOFF.md#desktop-and-simulator-manual-review) with 512-byte reads | Persistent replay peaked at 66,176 B additional internal heap and 126,640 B PSRAM, with 15,280 B reader stack free. The seven-step diagnostic used 14,728 B and 92,168 B respectively, with 11,752 B main stack free. | At round 25 offline startup, the minimum free heap fell by 78,944 B internally and 140,068 B in PSRAM from baseline. Reader stack had 12,088 B free at the ready checkpoint. This excludes networking and sustained use. Energy unmeasured. |

These measurements exclude startup allocations and radio. Only the physical
measurement includes SDMMC and the panel driver. It excludes quick settings. **Keep both virtual images off the device.** See the
[recovery check](../platforms/esp32/README.md#crosspoint-recovery-check).

## What you can do

[The macOS bundle](../README.md#macos-app-bundle) adds native menus,
a toolbar, Finder opening, full screen, persistent appearance settings and
an optional progress footer. The normal desktop build includes OPDS and
manual sync in the window. Service logins are session-only.

Yes means the workflow is implemented on that host. “SD” means the
portrait profile inherits the SD implementation. See the evidence below
for the subset exercised specifically at portrait size. The X4 column
describes simulation unless a firmware profile is named. A dash means unassessed. For physical
results see [X4 Pro evidence](#x4-pro-evidence).

| Workflow | Web | Desktop | Kindle PW5/PW6 simulator | Waveshare SD simulator | X4 Pro profile |
| --- | --- | --- | --- | --- | --- |
| Start offline with a local book | [Save reader offline](../platforms/web/README.md#start-the-reader-offline) and save the book | Yes | Yes | Yes | Yes |
| Read an EPUB and reopen at the saved passage | Yes | Yes | Yes | Yes | Yes |
| Tap or swipe to turn, tap center for typography | Yes | Yes | Yes | Yes | Center → Text on daily firmware |
| Jump to an EPUB chapter | Chapter selector | T | No | No | Chapter panel and nested Contents in daily firmware and `x4-daily` |
| Hold a rendered word for lookup | Yes | Yes | Yes | Yes | Yes |
| Tap a book to open it | Yes | Folder view | Yes | Yes | Yes |
| Return from the shelf to the same book | Resume in memory | Reopen from disk | Reopen from disk | Resume in memory | Resume in memory |
| Daily Home with book jacket, time, turns and Settings | Continue reading in Library | No | No | No | Daily firmware and `x4-daily` simulator |
| [Library](roadmap.md#parity-after-round-eight) · favourite and finished marks | Yes | Yes | Yes | Yes | Yes |
| Find books | Search and filters | Search and filters | Next matching mark | Next matching mark | Next matching mark in `x4-pro`. Browse by page in the daily reader. |
| [Statistics](roadmap.md#parity-after-round-nine) · book, session and all books | Yes | Yes | Yes | Yes | SD |
| Seven-day history | Yes | Yes | No | No | Week and Month in daily firmware with a valid clock |
| [BookOrbit setup](bookorbit.md) | Same-origin HTTPS for sync | File menu | In app | In app | In app |
| BookOrbit text entry | Browser fields | In app | On-screen keyboard | On-screen keyboard | On-screen keyboard |
| [BookOrbit OPDS](bookorbit.md) · browse and import | Same-origin Web library | O in library | BookOrbit | BookOrbit | Simulator and connected firmware from round 32 |
| Search advertised OPDS feeds | No | In app | BookOrbit | BookOrbit | Simulator only |
| [BookOrbit KOReader progress](sync.md) · compare | Reading settings → KOReader Sync | K | BookOrbit | BookOrbit | BookOrbit in simulator, manual percentage comparison on daily firmware |
| Exact restore, local undo and push | In app | In app | In app | In app | In app |
| Approximate local jump after confirmation | Yes | In app | Yes | Yes | Yes |
| Optional sync for a reading session | [Opt in per tab, explicit Finish](../platforms/web/README.md#optional-automatic-sync) | [K → Automatic sync](sync.md#sync-in-the-desktop-app) or `sync --read` | Read with sync | Read with sync | Read with sync |
| Standalone KOSync | File exchange | K | Host CLI | Host CLI | Host CLI and experimental firmware comparison, restore and send |
| [Tailscale](tailscale.md) · private shelf | Hosted shelf | OPDS client | Host copies EPUB | Host copies EPUB | SD import or optional Tailscale in the full app |
| [Typography](roadmap.md#parity-after-round-seven) · face, size, margin and spacing | Yes | Yes | Yes | Yes | All four in daily firmware, host tested |
| User-installed fonts | No | Yes | No | No | Daily firmware and daily simulator · up to four user TTFs in `/Sinopia/Fonts` |
| [Sleep screen](#sleep-screens) | — | macOS/Linux image sender | — | — | Book cover confirmed on device · Custom image and Minimal passed simulation |
| [Diagnostic history](#round-43--daily-driver-reliability) | — | USB CSV receiver on macOS/Linux | — | — | Recording enabled on device · export pending |
| [USB font installation](usb.md) | No | macOS/Linux sender | No | No | Device & USB → USB transfer · Bookerly and Literata installed over USB, touch retest pending |
| Reading defaults and per-book reset | Aa → book override | L → This book or Use reading defaults | — | — | Home → Settings → Reading defaults and Text & layout → Use reading defaults |
| Justified paragraphs | Aa | L → Alignment or `--justify` | — | — | Default in daily firmware |
| [EPUB paragraph and section spacing](#round-46--epub-paragraphs-and-section-breaks) | Publisher rules | Publisher rules | Shared core | Shared core | Auto indent and Book spacing on by default, global and per book |
| Four margins, paragraph gap, indent, heavier text and automatic hyphens | Advanced layout | L → Advanced Typography or CLI | — | — | Advanced layout, defaults and overrides |
| X4 cover grid, filename order and mark collections | — | — | — | — | Library heading, grid and order survive wake, collection resets on fresh open |
| Find in book | — | / to find | — | — | — |
| [Footnotes and internal links](#round-44--footnotes-and-internal-navigation) | Tap or Notes | Click or P | Tap or Tools | Tools | Tap or Notes & links · simulator |
| Return after a link jump | Back and forward | `[` and `]` | Return to passage | Return to passage | Jump back · simulator |
| Local bookmarks and text highlights | — | B, M and H · Tab filters, wide windows preview notes and colors | Saved or swipe up · six touch rows, filters and word adjustment | — | Center → Bookmarks · four rows, filter counts, swipe or page buttons |
| Footer chapter shortcuts and configurable page tap zones | — | — | — | — | Tap footer or open Settings → Device & USB → Tap zones |
| [Dictionaries](dictionaries.md) · switch sources and repeat lookup | 4 per tab | 8 configured | 4 named or numbered | 4 named or numbered | 4 named or numbered |
| [DictZip, HTML text, synonyms and long definitions](#round-45--dictionaries) | Yes | Yes | Shared device adapter | Shared device adapter | Full firmware, host tested |
| Reuse dictionary index | In tab | Warm preferred set per book | Memory and state folder | Memory and state folder | Memory and SD |

## What the checks establish

| Check | Evidence | Limit |
| --- | --- | --- |
| [Reader exchange](../platforms/desktop/src/library/shelf/exchange/devices.rs) | An EPUB opened on X4 at the Desktop anchor and resumed on a Paperwhite after one X4 turn. An X4 highlight crossed to Kindle, a bookmark returned and repeat imports counted one title and two sessions. | Filesystem adapters with temporary roots. No physical USB or live service trial. |
| [Paperwhite launch](../platforms/kindle/verify_device.py) | Staged foreground command, simulated FBInk, ARM32 touch replay, failed refresh, exit and restart on PW5 and PW6. [PW5 KMC](../platforms/kindle/device/PW5.md) adds a static ARM build, simulated no-framework launch, padded display and UI recovery. | Physical touch, display, power and launcher behavior remain unverified. |
| [Two-book offline reading](../platforms/desktop/tests/offline_reader.py) | Zero connections during reading, rejected draws, failed saves and cold restarts. Explicit Browse contacted the unavailable fixture once. [Web](../platforms/web/e2e/offline.spec.mjs) reopened two editions offline. [Kindle](../platforms/kindle/tests/filesystem/navigation.rs) restored both books after rejected turns. | Local fixtures and browser profiles. |
| [Mounted reader](../platforms/esp32/tests/x4_offline_history.rs) | Five acknowledged turns across four sessions. [Dictionary recovery](../platforms/esp32/tests/x4_offline_dictionary.rs) preserved the passage. [Manual review](../tools/koreader/kosync/tests/protocol/seekable/x4.rs) resolved the reflowed save and rejected a changed book. | Host filesystem and a scripted peer. |
| Shared navigation | [Desktop](../platforms/desktop/src/library/tests/navigation.rs) preserves filtered focus. [Web](../platforms/web/e2e/resume.spec.mjs) ignores late and mismatched files. [All four profiles](../tests/conformance/navigation.py) retry a rejected switch between identically titled books, then reopen at the original passage with one turn. | Desktop and Web have separate host tests. The two-edition scenario uses temporary files on the simulator host. |
| Sleep during tool use | [SD input checks](../platforms/esp32/tests/sdcard.rs) preserve shelf, typography, pending dictionary results and displayed passage across suspension. [Desktop](../platforms/desktop/src/progress/statistics/tests/aa.rs) checks overlapping sleep and occlusion. | Controlled lifecycle events and clocks. |
| [X4 Pro and Web](../tests/conformance/x4_web.test.mjs) | Six portrait frames matched pixel for pixel after navigation, type changes and restart. The interior byte at “seventy feet” survived reflow. | Matched settings and WASM Mono1 snapshots. Both use the same Rust renderer. |
| [Automatic sync](../tests/conformance/autosync.py) | All four profiles restored a passage, uploaded one turn, reopened silently and withheld a write after a concurrent change. Signing in alone left the book alone. | Loopback server and synthetic KOReader pointers. |
| [Cross-profile review](../tests/conformance/bookorbit.py) | X4 Pro sent a passage to PW6 and received a later turn back on independent cards. The first exact restore ignored a deliberately incorrect percentage. | Both clients were Sinopia simulators using the same sample EPUB. |
| [Engine captures](../tools/koreader/VALIDATION.md#independent-crengine-check) | Two crengine DOM settings and two type sizes. [Web replay](../tests/conformance/crengine.test.mjs) matched 49 reading locations and treated four Contents records as estimates. | One EPUB tested offline. The engine probe exercised candidate paths independently of Sinopia’s sync adapter. Full KOReader and live BookOrbit remain untested. |
| [Web sync](../platforms/web/e2e/sync.spec.mjs) | Chromium checked exact restore, undo, push, automatic opening, explicit finish, changed saves, estimates and mismatched read-back. | Simulated HTTPS origin. Closing the tab does not send progress. |
| [Desktop library](../platforms/desktop/src/library/shelf/tests.rs) | Grid and list retain selection. Saved EPUB and text percentages refresh after close and restart. Collection edits, deletion confirmation, pointer navigation and reflow passed. | Host fixtures and a temporary macOS library. Collection membership stays local. |
| [Desktop automatic sync](../platforms/desktop/src/services/tests/handoff.rs) | Both protocols restored, retried an offline edit, and preserved both sides of a conflict. A late reply could not move a reader who had navigated or opened a different book. | Local servers and an in-memory Keychain. No live device or account. |
| [Desktop sync CLI](../platforms/desktop/tests/sync_desktop.py) | The built sync command restored before launch, sent one turn, skipped an unchanged reopen and handled offline, failed exit and conflict cases. | Loopback service and a substitute reader process. |
| [Pointer replay](../tests/conformance/touch.py) | All four profiles checked a rejected turn, type change, shelf return, restart, swipe and exact held-word definition. X4 Pro also went from on-screen sign-in to a downloaded book and lookup after reflow. | Local sample accounts. The native macOS window replay used internal events through download and a swipe. [Linux CI](../.github/workflows/desktop-e2e.yml) covers X11 clicks separately. |
| [Desktop gestures](../platforms/desktop/src/library/tests/gestures.rs) | Tap a visible row, manage a book, return to the shelf and reopen a real EPUB at the same passage. [Window tests](../platforms/desktop/src/window.rs) reject drags returning to the press point. | Host tests. Folder search still uses typing. |
| Sleep and restart | [Web](../platforms/web/e2e/offline.spec.mjs) ignores delayed navigation while hidden and retries failed saves. [Kindle](../platforms/kindle/verify.py) cold-restores after interrupted history rotation on PW5 and PW6. | Synthetic browser visibility and time, host filesystem and separate processes. No physical Kindle trial. |
| [Web touch](../platforms/web/e2e/touch.spec.mjs) | Browser touch events checked taps, swipes, cancellation, held words, saved progress, statistics and scrolling a catalog without downloading. | Chromium at two widths. Other browsers and physical touch panels remain unverified. |
| [In-app setup](../tests/conformance/setup.py) | X4 Pro used separate logins, downloaded the book, restored “other key.” at chapter index 1, byte 448 despite a wrong percentage, then sent one turn after restart. Waveshare changes servers, PW5 cancels and signs out, PW6 signs in after a challenge and searches. | Disposable loopback accounts. macOS replay supplies input internally. The X11 typing test is configured for Linux CI. |
| [BookOrbit simulation](../tests/conformance/bookorbit.py) | All four profiles imported a distinct book, opened it, turned a page, compared progress and restarted offline. The X4 Pro profile also ran a native Mac replay and button search. | Disposable loopback server. Search depends on a supported OPDS advertisement. No live service or hardware claim. |
| [Verified review](../platforms/desktop/examples/simulator/connected/sync/tests.rs) | SD and Kindle restore and undo, explicit push, changed files, stale remote review, missing mappings and failed confirmation display. [History](../platforms/desktop/tests/connected_statistics.rs) and [dictionary](../platforms/desktop/tests/connected_dictionary.rs) tests check offline recovery. | Explicit TSV overrides use test fixtures. Ordinary reviews derive passages from the EPUB. |
| [Web OPDS](../platforms/web/e2e/bookorbit.spec.mjs) | Chromium checks setup, sign-in, clearing credentials, navigation, local import, restart, duplicates, failure, retry and cancellation with a simulated HTTPS origin. | Requires a trusted same-origin deployment. Web supports a [subset of BookOrbit routes](../platforms/web/README.md#import-from-bookorbit) and direct progress sync on the same HTTPS origin. |
| Correct passage | [Fresh-process replay](../tests/conformance/simulator.py) reads the sample XHTML independently. After one turn all four profiles reach *The Green Buoy*. A changed save four bytes into the right heading fails the passage check. | Fixed book and settings. Other EPUBs can paginate differently. |
| State after restart | The same replay checks size, both shelf marks, one turn, rejected presentation and exact reopened pixels on all four profiles. Portrait and both Kindles also switch between two dictionaries for two words. | Uses disposable host files. A rejected frame is one failure mode, distinct from physical power loss. |
| Native presentation | All four profiles passed a native window turn and restart on macOS. [Window tests](../platforms/desktop/examples/simulator/window/tests.rs) cover controls, resize, delayed frames, failed presentation and shutdown. | Native replay supplies keys internally. The [X11 keyboard, click and pixel check](../platforms/desktop/tests/native_simulator.py) runs separately in Linux CI. |
| Shared rendering | [Device comparisons](../platforms/desktop/tests/device_parity.rs), [Kindle](../platforms/kindle/verify.py) and [ESP32](../platforms/esp32/verify.py) compare frames at matching settings. | A shared renderer can reproduce the same bug on both hosts. |
| Web and Desktop | [Fixed turn trace](../tests/conformance/page-turns.txt), [Web byte offsets](../platforms/web/reader.test.mjs) and [Chromium restarts](../platforms/web/e2e/resume.spec.mjs) cover page boundaries, silent resume and interrupted browser saves. | Chromium ran at two widths. Desktop [native restart](../platforms/desktop/tests/native_resume.py) is a separate Linux CI workflow. |
| Time and memory | [Controlled history](../crates/sinopia-device/src/history.rs) checks hidden time, rejected turns and retries. [Dictionary stress](../platforms/desktop/tests/dictionary.rs) runs 192 queries per path per configuration under 48 KiB incremental Rust heap. | Excludes open readers, indexes, fonts, frames, stack and OS buffers. The full window has extra frame copies. |
| Offline transfer | [Sync recovery](../tools/koreader/kosync/tests/protocol/recovery.rs) rejects stale reviews and interrupted writes. [OPDS recovery](../platforms/desktop/tests/networking/recovery.rs) keeps partial imports off both shelves and retries the same path. | Local fixtures only. Live KOReader, BookOrbit and tailnet interoperability remain unverified. |

## Physical validation

Keep [hardware checks](architecture.md#next-hardware-tests) separate.
Record the model, build and observation before claiming a physical pass.
The open questions include board input, e-ink refresh and ghosting,
repeated sleep and wake, battery use, actual heap and stack headroom
and card durability.
Update this page when a workflow or its supporting evidence changes.
