# Sinopia reader roadmap

**First milestone — pick up where you left off.** Start in a library,
open an EPUB, change its type size, turn a page, return to the library
and reopen it after restarting. The same passage is visible, the book
is first in Continue Reading, and the reading session is counted once.
The entire flow works offline with directional controls, select and back.

Build this on the desktop X4 Pro profile while the ESP32 work proceeds
on Waveshare. Keep the current single-file CLI, headless export and
browser reader working throughout. This is a proposed backlog based on
revision `6948395`. The [architecture guide](architecture.md) describes
what already ships.

## Start four sessions alongside hardware

Use a separate worktree per row. The first PR in each row can start on
the current code. With room for only two, start **A and B**. With a
third, start **C** to find out early how precise sync can be.

| Session | First PR and ownership | Demonstration before merging |
| --- | --- | --- |
| **A · Reader controls and integration** | Add a small portable screen state machine and desktop keyboard adapter. Start with Reading → Aa → Reading. Own desktop window, startup, progress wiring and shared menu rendering. | Change size and cancel or apply. Return to the same passage. Next and Previous still turn pages. Redrawing does nothing to progress. |
| **B · Library** | Build a paged library model and a desktop directory scanner. Start with title, author, file location and availability. Read EPUB metadata with `Publication` and use filenames for text until opened. | Scan a folder containing duplicates, a corrupt EPUB and a renamed book. Show results incrementally. Rescan without losing progress or opening every chapter. |
| **C · KOReader compatibility** | Own a fixture suite and conversion prototype outside the live reader. Capture positions for the bundled EPUB in KOReader and pair them with expected Sinopia passages. | Show which positions translate in both directions, including a chapter boundary, nested markup and non-ASCII text. Document failures before changing the EPUB parser. |
| **D · Reading statistics** | Build the session counter and local records against scripted events and a fake clock. Own aggregation, persistence and recovery tests. | Replay open, turn, menu, idle, suspend, resume and close. Count active time once, even after restarting. A failed turn, reflow or remote jump never increments turns. |

The **hardware session** owns `platforms/esp32/`, display timing,
physical input, SD, suspend and radio lifecycle. It can keep using the
existing sample through bring-up. A owns integration into the desktop
loop. Feature sessions supply independent models, tests and small
follow-up UI changes. Coordinate changes to shared manifests and
`sinopia-core` exports through A. Avoid four competing event loops.

## Agree on these boundaries in the first PR

- **Controls.** Keep [core input](../crates/sinopia-core/src/lib.rs)
  for page turns. Route menu, focus, select and back at the application
  level. Draw one reusable list and overlay into the existing frame.
  Keep portable logic compatible with `no_std` plus `alloc`. Hosts supply
  files, clocks, network calls and device-specific key mappings.
- **Identity.** Keep paths and remote file identifiers separate from
  [BookId and ReadingPosition](../crates/sinopia-core/src/position.rs).
  Multiple copies can share local progress. Keep the remote fingerprint
  per file, since repackaging can change it. C should verify the
  [partial-MD5 file match](https://github.com/bookorbit/bookorbit/blob/main/koreader-plugin/README.md)
  against KOReader for the original, renamed and repackaged fixtures.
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

## Delivery order

### 1. Finish the offline loop

1. **A + B** wire a folder into the shared list. Add Continue Reading,
   title/author sort, search, favourites and a finished flag. Preserve
   focus on return. Keep the index rebuildable and scan in small batches.
   Simulate a disappearing directory mid-scan. Follow up with collections,
   filters and removal from the library without deleting the source file.
2. **A** extends Aa to persist font, size, margins and line gap. Reuse
   `TextStyle`, the desktop font loader and the browser's reflow behavior.
   Fall back to the bundled serif if a chosen font disappears. Test
   repeated style changes with both warm and empty caches.
3. **D** adds per-book time, session count and today's total. Show
   undated time separately when the clock is unset. Delay streaks and
   forecasts until day boundaries and idle handling are reliable.

**Exit test** — run the opening scenario with the bundled EPUB and text
sample. Repeat with the network disabled and cache cleared. Library,
statistics or settings write failures must leave the book readable.

### 2. Add lookup and connected reading independently

| Work | Can begin when | First usable result |
| --- | --- | --- |
| **Dictionaries** | A list can display a definition. The lookup engine can start immediately if a session is free. | Select a word with directional controls using [page_text and page_range](../crates/sinopia-core/src/text.rs). Query a user-supplied, uncompressed StarDict subset via a bounded on-disk index. Close the definition at the same position. Test punctuation, combining marks, missing entries and damaged files. Add touch selection later. |
| **BookOrbit library** | B can import one file and a desktop HTTPS client exists. | Browse a paginated [OPDS catalog](https://bookorbit.app/opds), download one EPUB to a temporary file, validate it, then add it to the library. Interrupted downloads stay out of the list. Preserve the original bytes for sync. |
| **Progress sync** | C can map real positions reliably for a documented EPUB subset. | Offer explicit pull, preview and push to a configurable KOSync server. Test against both a reference server and BookOrbit with the same file. Pull before pushing, ask on conflicts and retain a local undo point. |
| **Private access** | Any one desktop network operation works. | Run that operation against a private BookOrbit URL through the host's Tailscale connection. Repeat with the route unavailable. Opening and turning pages must still work. |

**Reuse the same sessions.** A takes word selection and the definition
overlay, D takes the dictionary index after local stats, B takes OPDS,
and C takes sync. B can start the shared desktop HTTPS adapter while C
works on position mapping. Either network feature can test private access.

Share one host HTTPS adapter for OPDS and sync, with separate account
settings, request limits, cancellation and timeouts. Keep credentials
out of logs and book records. Start with manual network actions so the
device can shut down its radio promptly.

### 3. Resolve two risks before promising device support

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
