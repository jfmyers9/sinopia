# Feature parity by platform

Round twenty-one in progress · baseline `0b2ace0` · [Try shelf navigation](simulator.md#try-shelf-navigation) · [Try sleep and wake](simulator.md#try-sleep-and-wake) · [Try sync](sync.md) · [Roadmap](roadmap.md)

Track physical display, card discovery, saves, input, restart and
CrossPoint recovery separately. The evidence below is from round twenty.

**The X4 Pro simulator and two separate ESP32-S3 boots now agree on
the saved page, type size and turn count.** The firmware used a disposable
FAT volume in QEMU. The physical display build still reads a bundled book
and has no persistent saves. See [X4 Pro evidence](#x4-pro-evidence).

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
Open books from the shelf to read offline. Choose
[BookOrbit → Review KOReader sync](bookorbit.md#manual-sync) to compare
and transfer progress. **Read with sync** is optional for one opening.
Automatic sync on ordinary shelf opens and closes is future work. Supported
passages work directly from the same EPUB bytes. A repack can change the
book fingerprint. Unsupported locations may offer a local estimate.
Estimates never trigger automatic restores or authorize uploads.

**Keep one reader active per book.** Automatic sync checks the remote
record before a write and reads it back afterwards. Another client can
still write between requests. If interrupted, compare again. Simulator
networking uses the computer’s connection. The X4 Pro firmware diagnostic
does not connect to BookOrbit.

**Touch navigation** works on the page. Tap a side or swipe horizontally
to turn. Tap the center for typography. Hold a word for half a second
and release to look it up with an installed dictionary. The simulator
also has an on-screen keyboard for BookOrbit setup and search.

## X4 Pro evidence

The [simulator and Xtensa diagnostic](../platforms/esp32/src/x4.rs)
use the same reading loop. The host can test more scenarios because it
supplies files and networking. Sinopia has yet to drive the actual display.

**Physical preflight.** Two complete 16 MiB reads of one X4 Pro matched
after USB retries. The installed bootloader, partition table and active
app matched the local CrossPoint build. Both candidate app replacements
reproduced the entire original slot after simulated restoration. The
reader was reset without writing flash. This excludes SD contents,
physical restoration and confirmation of the panel type.

| Workflow | Host evidence | ESP32-S3 in QEMU | Physical X4 Pro |
| --- | --- | --- | --- |
| Touch, page keys and panel transfer | [Simulator frames](../tests/conformance/x4_power.py) independently repacked into portrait and rotated panel bytes | [Seven steps](../platforms/esp32/README.md#x4-pro-virtual-reader) matched the host on one bundled EPUB, including a rejected transfer | Controller, orientation, input wiring and refresh unverified |
| Panel failures | [Transport tests](../platforms/esp32/src/x4/panel/transactions.rs) stop on failed writes, abort once and allow a subsequent transfer | Injected a row failure at index 240 and a timeout after eight BUSY samples. Neither probe accepted a frame. | Virtual polls give no physical timing or recovery guarantee |
| Suspend and wake | Ignored input, retained overlay, failed wake, retry and [paused statistics](../crates/sinopia-device/src/history.rs) | Ignored a page key while suspended and repainted the retained page on wake | Deep sleep, battery, wake sources and frontlight unverified |
| Storage and resume | [Interrupted FAT writes](../platforms/esp32/tests/x4_storage.rs), backup recovery, renamed books and [X4 Pro/PW6 reflow](../tests/conformance/x4_resume.py) | [Two boots](../platforms/esp32/README.md#persistent-virtual-reader) matched the simulator at chapter index 1, byte 628, size 25, two turns and panel CRC `4cd460d0`. A bad marker left the volume untouched. | SD bus and power loss unverified |
| Board and recovery | [Probe and display builds](../platforms/esp32/README.md#physical-x4-pro) passed mock-bus tests and Xtensa release builds | Both stopped on an unidentified panel. Restoring the CrossPoint app reproduced the disposable image byte for byte. | ESP32-S3, 16 MiB flash, 8 MiB PSRAM. USB bootloader reached. Physical restore and automatic rollback unproven. |
| Manual BookOrbit sync | [Ordinary reading made zero connections](../tests/conformance/x4_offline.py) to the configured test server. [Seekable restore](../platforms/desktop/tests/connected_statistics.rs) survived a rejected turn. | No network or sync | Wi-Fi, TLS, account storage and live service unverified |
| Resource use | [Dictionary](../platforms/esp32/tests/x4_dictionary.rs) cancellation between 64-record batches and [manual sync](../tools/koreader/kosync/HANDOFF.md#desktop-and-simulator-manual-review) with 512-byte reads | Persistent replay peaked at 66,176 B additional internal heap and 126,640 B PSRAM, with 15,856 B reader stack free. The seven-step diagnostic used 14,728 B and 92,168 B respectively, with 11,928 B main stack free. | No physical memory or energy measurements |

Measurements exclude startup allocations, physical SD, radio and hardware
drivers. **Keep both virtual images off the device.** See the
[recovery check](../platforms/esp32/README.md#crosspoint-recovery-check).

## What you can do

Yes means the workflow is implemented on that host. “SD” means the
portrait profile inherits the SD implementation. See the evidence below
for the subset exercised specifically at portrait size.

| Workflow | Web | Desktop | Kindle PW5/PW6 simulator | Waveshare SD simulator | X4 Pro profile |
| --- | --- | --- | --- | --- | --- |
| Start offline with a local book | [Save reader offline](../platforms/web/README.md#start-the-reader-offline) and save the book | Yes | Yes | Yes | Yes |
| Read an EPUB and reopen at the saved passage | Yes | Yes | Yes | Yes | Yes |
| Tap or swipe to turn, tap center for typography | Yes | Yes | Yes | Yes | Yes |
| Hold a rendered word for lookup | Yes | Yes | Yes | Yes | Yes |
| Tap a book to open it | Yes | Folder view | Yes | Yes | Yes |
| Return from the shelf to the same book | Resume in memory | Reopen from disk | Reopen from disk | Resume in memory | Resume in memory |
| [Library](roadmap.md#parity-after-round-eight) · favourite and finished marks | Yes | Yes | Yes | Yes | Yes |
| Find books | Search and filters | Search and filters | Next matching mark | Next matching mark | SD |
| [Statistics](roadmap.md#parity-after-round-nine) · book, session and all books | Yes | Yes | Yes | Yes | SD |
| Seven-day history | Yes | Yes | No | No | No |
| [BookOrbit setup](bookorbit.md) | Same-origin HTTPS for sync | CLI | In app | In app | In app |
| BookOrbit text entry | Browser fields | CLI | On-screen keyboard | On-screen keyboard | On-screen keyboard |
| [BookOrbit OPDS](bookorbit.md) · browse and import | Same-origin Web library | CLI | BookOrbit | BookOrbit | BookOrbit |
| Search advertised OPDS feeds | No | CLI | BookOrbit | BookOrbit | BookOrbit |
| [BookOrbit KOReader progress](sync.md) · compare | Reading settings | CLI | BookOrbit | BookOrbit | BookOrbit |
| Exact restore, local undo and push | In app | CLI | In app | In app | In app |
| Approximate local jump after confirmation | Yes | CLI | Yes | Yes | Yes |
| Optional sync for a reading session | [Opt in per tab, explicit Finish](../platforms/web/README.md#optional-automatic-sync) | [`sync --read`](sync.md#read-on-desktop) | Read with sync | Read with sync | Read with sync |
| Standalone KOSync | File exchange | CLI | Host CLI | Host CLI | Host CLI |
| [Tailscale](tailscale.md) · private shelf | Hosted shelf | OPDS client | Host copies EPUB | Host copies EPUB | SD import path only |
| [Typography](roadmap.md#parity-after-round-seven) · face, size, margin and spacing | Yes | Yes | Yes | Yes | Size verified, rest via SD |
| User-installed fonts | No | Yes | No | No | No |
| [Dictionaries](dictionaries.md) · switch sources and repeat lookup | 4 per tab | 8 configured | 4 slots | 4 slots | 4 slots |

## What the checks establish

| Check | Evidence | Limit |
| --- | --- | --- |
| Shared navigation | [Desktop](../platforms/desktop/src/library/tests/navigation.rs) preserves filtered focus. [Web](../platforms/web/e2e/resume.spec.mjs) ignores late and mismatched files. [All four profiles](../tests/conformance/navigation.py) retry a rejected switch between identically titled books, then reopen at the original passage with one turn. | Desktop and Web have separate host tests. The two-edition scenario uses temporary files on the simulator host. |
| Sleep during tool use | [SD input checks](../platforms/esp32/tests/sdcard.rs) preserve shelf, typography, pending dictionary results and displayed passage across suspension. [Desktop](../platforms/desktop/src/progress/statistics/tests/aa.rs) checks overlapping sleep and occlusion. | Controlled lifecycle events and clocks. |
| [X4 Pro and Web](../tests/conformance/x4_web.test.mjs) | Six portrait frames matched pixel for pixel after navigation, type changes and restart. The interior byte at “which the swifts” survived reflow. | Matched settings and WASM Mono1 snapshots. Both use the same Rust renderer. |
| [Automatic sync](../tests/conformance/autosync.py) | All four profiles restored a passage, uploaded one turn, reopened silently and withheld a write after a concurrent change. Signing in alone left the book alone. | Loopback server and synthetic KOReader pointers. |
| [Cross-profile review](../tests/conformance/bookorbit.py) | X4 Pro sent a passage to PW6 and received a later turn back on independent cards. The first exact restore ignored a deliberately incorrect percentage. | Both clients were Sinopia simulators using the same sample EPUB. |
| [Engine captures](../tools/koreader/VALIDATION.md#independent-crengine-check) | Two crengine DOM settings and two type sizes. [Web replay](../tests/conformance/crengine.test.mjs) matched 49 reading locations and treated four Contents records as estimates. | One EPUB tested offline. The engine probe exercised candidate paths independently of Sinopia’s sync adapter. Full KOReader and live BookOrbit remain untested. |
| [Web sync](../platforms/web/e2e/sync.spec.mjs) | Chromium checked exact restore, undo, push, automatic opening, explicit finish, changed saves, estimates and mismatched read-back. | Simulated HTTPS origin. Closing the tab does not send progress. |
| [Desktop sync](../platforms/desktop/tests/sync_desktop.py) | The built sync command restored before launch, sent one turn, skipped an unchanged reopen and handled offline, failed exit and conflict cases. | Loopback service and a substitute reader process. |
| [Pointer replay](../tests/conformance/touch.py) | All four profiles checked a rejected turn, type change, shelf return, restart, swipe and exact held-word definition. X4 Pro also went from on-screen sign-in to a downloaded book and lookup after reflow. | Local sample accounts. The native macOS window replay used internal events through download and a swipe. [Linux CI](../.github/workflows/desktop-e2e.yml) covers X11 clicks separately. |
| [Desktop gestures](../platforms/desktop/src/library/tests/gestures.rs) | Tap a visible row, manage a book, return to the shelf and reopen a real EPUB at the same passage. [Window tests](../platforms/desktop/src/window.rs) reject drags returning to the press point. | Host tests. Folder search still uses typing. |
| [Web touch](../platforms/web/e2e/touch.spec.mjs) | Browser touch events checked taps, swipes, cancellation, held words, saved progress, statistics and scrolling a catalog without downloading. | Chromium at two widths. Other browsers and physical touch panels remain unverified. |
| [In-app setup](../tests/conformance/setup.py) | X4 Pro used separate logins, downloaded the book, restored “other key.” at chapter index 1, byte 448 despite a wrong percentage, then sent one turn after restart. Waveshare changes servers, PW5 cancels and signs out, PW6 signs in after a challenge and searches. | Disposable loopback accounts. macOS replay supplies input internally. The X11 typing test is configured for Linux CI. |
| [BookOrbit simulation](../tests/conformance/bookorbit.py) | All four profiles imported a distinct book, opened it, turned a page, compared progress and restarted offline. The X4 Pro profile also ran a native Mac replay and button search. | Disposable loopback server. Search depends on a supported OPDS advertisement. No live service or hardware claim. |
| [Verified review](../platforms/desktop/examples/simulator/connected/sync/tests.rs) | SD and Kindle restore and undo, explicit push, changed files, stale remote review, missing mappings and failed confirmation display. [History](../platforms/desktop/tests/connected_statistics.rs) and [dictionary](../platforms/desktop/tests/connected_dictionary.rs) tests check offline recovery. | Explicit TSV overrides use test fixtures. Ordinary reviews derive passages from the EPUB. |
| [Web OPDS](../platforms/web/e2e/bookorbit.spec.mjs) | Chromium checks setup, sign-in, clearing credentials, navigation, local import, restart, duplicates, failure, retry and cancellation with a simulated HTTPS origin. | Requires a trusted same-origin deployment. Web supports a [subset of BookOrbit routes](../platforms/web/README.md#import-from-bookorbit) and direct progress sync on the same HTTPS origin. |
| Correct passage | [Fresh-process replay](../tests/conformance/simulator.py) reads the sample XHTML independently. After one turn the portrait and both Kindle profiles reach *The Green Buoy*. Landscape reaches *been, a narrow road* at byte 519. A changed save four bytes into the right heading fails the passage check. | Fixed book and settings. Other EPUBs can paginate differently. |
| State after restart | The same replay checks size, both shelf marks, one turn, rejected presentation and exact reopened pixels on all four profiles. Portrait and both Kindles also switch between two dictionaries for two words. | Uses disposable host files. A rejected frame is one failure mode, distinct from physical power loss. |
| Native presentation | All four profiles passed a native window turn and restart on macOS. [Window tests](../platforms/desktop/examples/simulator/window/tests.rs) cover controls, resize, delayed frames, failed presentation and shutdown. | Native replay supplies keys internally. The [X11 keyboard, click and pixel check](../platforms/desktop/tests/native_simulator.py) runs separately in Linux CI. |
| Shared rendering | [Device comparisons](../platforms/desktop/tests/device_parity.rs), [Kindle](../platforms/kindle/verify.py) and [ESP32](../platforms/esp32/verify.py) compare frames at matching settings. | A shared renderer can reproduce the same bug on both hosts. |
| Web and Desktop | [Fixed turn trace](../tests/conformance/page-turns.txt), [Web byte offsets](../platforms/web/reader.test.mjs) and [Chromium restarts](../platforms/web/e2e/resume.spec.mjs) cover page boundaries, silent resume and interrupted browser saves. | Chromium ran at two widths. Desktop [native restart](../platforms/desktop/tests/native_resume.py) is a separate Linux CI workflow. |
| Time and memory | [Controlled history](../crates/sinopia-device/src/history.rs) checks hidden time, rejected turns and retries. [Dictionary stress](../platforms/desktop/tests/dictionary.rs) runs 192 queries per path per configuration under 48 KiB incremental Rust heap. | Excludes open readers, indexes, fonts, frames, stack and OS buffers. The full window has extra frame copies. |
| Offline transfer | [Sync recovery](../tools/koreader/kosync/tests/protocol/recovery.rs) rejects stale reviews and interrupted writes. [OPDS recovery](../platforms/desktop/tests/networking/recovery.rs) keeps partial imports off both shelves and retries the same path. | Local fixtures only. Live KOReader, BookOrbit and tailnet interoperability remain unverified. |

## Physical validation

Keep [hardware checks](architecture.md#next-hardware-tests) separate.
Record the model, build and observation before claiming a physical pass.
The open questions include board input, e-ink refresh and ghosting, sleep
and wake, battery use, actual heap and stack headroom and card durability.
Update this page when a workflow or its supporting evidence changes.
