# Sinopia reader roadmap

**First milestone — pick up where you left off.** Start in a library,
open an EPUB, change its type size, turn a page, return to the library
and reopen it after restarting. The same passage is visible, the book
is first in Continue Reading, and the reading session is counted once.
The entire flow works offline with directional controls, select and back.

## Round two · integrated

The desktop library now opens books with shared typography, per-book
statistics and offline dictionary lookup. See the [desktop controls](../README.md#desktop-controls).
Waveshare uses the same list renderer and a five-file directory window.
Both firmware builds passed. Verification on a physical board remains open.

The [OPDS importer](networking.md) runs as an opt-in desktop example.
The [KOSync prototype](../tools/koreader/kosync/HANDOFF.md) has been
tested with the desktop transport against a local BookOrbit fixture.
The interactive reader still keeps progress local. Real-client passage
validation, live interoperability and the tailnet trial remain open.

The shared baseline is `fe3f502`. Round one delivered the desktop Aa
menu and reflow, a [paged catalog](../crates/sinopia-storage/src/library/mod.rs),
[session accounting](../crates/sinopia-statistics/HANDOFF.md) and an
[offline KOReader probe](../tools/koreader/VALIDATION.md). Waveshare now
has button navigation, microSD EPUB streaming, per-book resume and saved
type size in the [adapter](../platforms/esp32/README.md). Hardware
validation is tracked separately from simulator and host tests.

### Assignments and acceptance tests

| Owner | Round two deliverable | Demonstration before merge |
| --- | --- | --- |
| **A · Reader Experience** | Persist desktop typeface, size, margins and line spacing. Extend Aa and the reusable controls in `sinopia-core`. Preserve the current Waveshare control API and labels. | Apply and cancel changes, restart, and remove the selected font. The same passage stays visible, with the bundled font as fallback. CLI overrides and headless exports remain predictable. |
| **B · Library** | Open a directory in an interactive desktop library. Use incremental scans, paged navigation, title/author ordering and Continue Reading. Open a book and return to the focused row in the same window. | Open two books, rename one, restart, then reopen the most recent book at its passage. A missing directory or broken book leaves the list usable. |
| **C · KOReader Compatibility** | Validate a real client if available. Implement KOSync request and response handling, file matching, pull-before-push and explicit conflict decisions with a local test server or fake transport. | Exercise both directions, stale and ambiguous positions, offline retry and rejected credentials. Distinguish captured client evidence from synthetic fixtures. Keep writes to real servers disabled. |
| **D · Reading Statistics** | Connect desktop reading events to the statistics store and a per-book summary showing sessions, turns, active time, today and undated time. | Time one reading session across menus, reflow, suspend and close. Restart and verify no double count. A storage error must leave page turns usable. |
| **E · Dictionaries** | Add button-driven word selection, bounded offline lookup in an uncompressed StarDict subset and a dismissible definition view. Use a tiny generated dictionary in tests. | Select a word with punctuation or combining marks. Test missing and damaged entries. Closing the definition restores the passage without a turn or progress write. |
| **F · Networking** | Provide a desktop HTTP(S) adapter, BookOrbit OPDS navigation and validated EPUB downloads. Document host Tailscale access and the feasibility of native ESP32 support. | Use local fixtures to browse two catalog pages, import one book byte-for-byte and interrupt another download. No partial book should appear. Test timeout, access denial and unavailable routes. |
| **Hardware · X4 Pro support** | Continue the active Waveshare microSD library and physical button work. Keep scanning and page memory bounded on large cards. | Browse, open, turn, return and resume with buttons. Measure memory, handle missing media and distinguish simulated results from physical checks. |

### Parallel development and handoffs

Each feature owner works in a separate worktree from the same roadmap
commit. Hardware continues in its existing checkout. Keep commits local
for integration review. Include the test commands, results and remaining
limitations with each handoff.

- **A** owns portable controls, font loading, typography settings and reader
  creation. **B** owns directory dispatch, the desktop window's navigation
  and switching between catalog and book. Keep single-file startup and
  export intact. Isolate changes to shared entry points in small commits.
- **D** owns desktop progress events and the statistics sink. **E** owns
  selection, lookup and definition rendering. Expose summaries and lookup
  as separate views with focused tests. Reserve **S** for statistics and
  **D** for dictionary on desktop. B owns the central key dispatcher.
  Keep each view's activation hook separate for integration.
- **F** owns HTTP transport and OPDS. **C** owns KOSync protocol logic.
  Exchange method, URL, headers, bounded request body and response status,
  headers and bytes at the adapter boundary. C can use a fake sender while
  F builds transport. F streams downloads to disk and hands B a validated
  local path. Keep OPDS and sync accounts separate.
- **Hardware** owns firmware and board behavior. Preserve shared storage
  and control interfaces. Keep network and filesystem dependencies outside
  the portable reader. Avoid duplicate event loops and UI frameworks.
- **Integration** reconciles shared entry points, manifests and lockfiles,
  connects the independent views and runs the offline milestone on the
  combined tree. Verify existing single-file, browser, headless and
  Waveshare behavior. Network work can land independently of offline UI.

### Shared behavior

- **Controls.** Keep [core input](../crates/sinopia-core/src/lib.rs)
  for page turns. Route menu, focus, select and back at the application
  level. Draw one reusable list and overlay into the existing frame.
  Keep portable logic compatible with `no_std` plus `alloc`. Hosts supply
  files, clocks, network calls and device-specific key mappings.
- **Identity.** Keep paths and remote file identifiers separate from
  [BookId and ReadingPosition](../crates/sinopia-core/src/position.rs).
  Multiple copies can share local progress. Keep the remote fingerprint
  per file, since repackaging can change it. C should retain the verified
  [partial-MD5 file match](https://github.com/bookorbit/bookorbit/blob/main/koreader-plugin/README.md)
  for the original, renamed and repackaged fixtures.
  Preserve existing saves.
  Keep user collections, preferences and statistics outside disposable caches.
- **Events.** Start at desktop
  [ReadingView](../platforms/desktop/src/progress.rs). A and D share one
  scripted trace with book ID, position, elapsed time and cause. Distinguish
  open, successful turn, jump, reflow, visibility change, suspend and close.
  Count reading while the page is visible, cap inactivity and flush on
  suspend or close. Use calendar dates only when the host knows the time.
- **Anchors.** Keep the original chapter and normalized UTF-8 byte across
  repeated reflows until the user navigates. A newly wrapped page may
  begin earlier. Never use its page number as a cross-device location.

## Integration order and later work

1. Combine A and B, then D and E. Run the opening scenario with the
   bundled EPUB and text sample offline and again with the cache cleared.
   Confirm that menu time and dictionary time are excluded. Repeat at
   both Mono1 orientations. A failed settings or statistics write must
   leave the current book readable.
2. Connect C and F against a local service. Let B rescan an OPDS import.
   Compare identity and passage on the same file before enabling any
   remote write. Use separate timeouts, cancellation and size limits for
   catalog requests, downloads and sync. Keep credentials out of logs.
3. Follow up with library search, favourites, finished status, collections,
   per-book typography, richer statistics and additional dictionaries.
   Reserve automatic sync and native networking for the checks below.

## Checks before device rollout

**Accurate resume.** [KOReader's sync plugin](https://github.com/koreader/koreader/blob/master/plugins/kosync.koplugin/main.lua)
uses XPointers for reflowable books. Sinopia normalizes XHTML into text.
Test whether a bounded replay of one spine item can recover the source
location. Compare the actual sentence after a round trip in each reader.
If a mapping is ambiguous, show the remote position for review and skip
automatic writes. The current chapter percentage cannot stand in for
whole-book progress. Keep [BookOrbit reading-event uploads](https://github.com/bookorbit/bookorbit/blob/main/koreader-plugin/README.md)
as a separate opt-in follow-up to D. Progress requests alone do not
create reading-time sessions.

**Native Tailscale.** After ordinary Wi-Fi and HTTPS work on the S3,
compare the same private request through an isolated trial of
[MicroLink](https://github.com/CamM2325/microlink), an unofficial beta
ESP-IDF client. Measure cold connection time, peak internal heap, largest
free block, flash growth, energy per sync and recovery after sleep with
a book open. Test direct and relayed connections, revocation and key
storage. Ship only if reading and suspend remain reliable and the
hardware budget holds. Otherwise retain host access and evaluate an
authenticated LAN gateway for the reader. That fallback requires a
reachable gateway and gives the reader no independent tailnet identity.

## Handoff to hardware

Exercise each screen on desktop at 480 × 800 and 800 × 480 in Mono1.
The 48,000-byte limit covers the frame alone. Track additional heap and
storage separately. Run the [existing CI checks](../.github/workflows/ci.yml)
and include new portable code in the bare-metal check.

| Once hardware provides | Replay on Waveshare |
| --- | --- |
| Display and buttons | Navigate Aa, a sample list and a definition without touch. Check clipping, refresh count and button latency. |
| SD and sleep/wake | Repeat the offline milestone across sleep and reboot, then try missing media, a missing font and interrupted writes. |
| Wi-Fi and HTTPS | Download, sync, disconnect and resume reading. Compare with the offline memory and power baseline. |

Move to the daily-use X4 Pro after the
[board and recovery checks](architecture.md#next-hardware-tests).
