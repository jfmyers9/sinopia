# Sinopia reader roadmap

See [feature parity by platform](parity.md) for current coverage and
what still needs device testing. The round summaries below record history.

**First milestone — pick up where you left off.** Start in a library,
open an EPUB, change its type size, turn a page, return to the library
and reopen it after restarting. The same passage is visible, the book
is first in Continue Reading, and the reading session is counted once.
The entire flow works offline with directional controls, select and back.

## Round 46 · EPUB paragraphs and section breaks

Integrated from local main `a533146f`. The shared renderer now distinguishes
a line break, an ordinary paragraph and a change of scene. Formatting
travels with style spans so saved text offsets stay stable. The reader
rebuilds disposable text and page caches as needed.

| Owner | Work and acceptance |
| --- | --- |
| Publisher CSS · `codex/epub-css-r46` | Bounded indentation and vertical spacing in the existing style cascade. Check linked, embedded and inline rules and invalid input. |
| Reader Experience · `codex/reader-r46` | Shared text layout, paging and layout keys. Verify indents with justification, scene boundaries, continuation lines and narrow pages. |
| Hardware · `codex/hardware-r46` | X4 reading defaults, book overrides and preference records. Check touch, page keys, reset and reopen. |
| Integration · `codex/x4-calendar-integration` | Shared layout options, XHTML flow and cache representation, host compatibility, cross-platform checks, X4 simulator and firmware build. |

The X4 Pro starts with **Indent → Auto** and **Book spacing → On**.
Older zero indents become Auto. To force a flush edge, choose **0 px**
in Advanced layout. Other hosts honor supported publisher rules and
retain their existing fallback when a book supplies no rule.

[Validation and performance](parity.md#round-46--epub-paragraphs-and-section-breaks)
cover the shared parser, layout, Web, Desktop and X4 simulator. On the
next physical update, compare a known scene change against the same EPUB
on another reader. Check that the page reopens at the saved passage after
sleep and a font change. Exact page numbers can change with reflow.

## Round 45 · Full-featured, high-performance dictionaries

Integrated from local main `f8c9574a`. [Install the original extracted
GCIDE set](dictionaries.md#install-on-a-device) with its compressed data,
HTML definitions and synonym index. Numbered installations keep working.
The device builds checkpoints at first use and reuses them on return.
See [measurements and physical checks](parity.md#round-45--dictionaries).

| Owner | Scope and acceptance |
| --- | --- |
| Dictionaries · `codex/dictionaries` | Shared StarDict index, optional synonym probes, resumable validation and reusable checkpoints. Test stale and malformed inputs. |
| Hardware · `codex/hardware` | Shared device adapter for X4 Pro, Waveshare and Kindle. Discover named sets, reuse validated indexes across lookups and restarts, recover from changes and test cancellation. |
| Web · `codex/web` | Browser import of DictZip and synonyms through WASM. Test accessible definition and error flows. |
| Integration · `codex/x4-calendar-integration` | Shared chunk decoding, HTML, long definitions, Desktop and installer, cross-platform fixtures, review, device build and benchmarks. |

For the X4 Pro aim for under 50 ms per repeat lookup, under 250 ms
for a first lookup with saved checkpoints and less than 256 KiB additional
working memory. Measure first validation separately. Check page turns
with and without a dictionary. Host results cannot establish SD timing.

The next physical check is to load the original package in a new named
folder alongside the existing converted copy. Compare lookup before and
after Power sleep, page through a long definition and confirm dismissal
keeps the same passage. Measure stack headroom, heap and first and repeat
timings on the real SD card before treating the targets as met.

## Round 44 · Footnotes and internal navigation

Integrated from local main `7b23116` with Desktop changes through
`b3edc2f`. Open a footnote or internal link in a preview. Follow nested
links, dismiss the panel at the original passage or choose **Go to** and
return through jump history. The X4 Pro trial continues on round 43.

| Owner | Work and acceptance |
| --- | --- |
| Integration · `codex/x4-calendar-integration` | Shared EPUB extraction, bounded reading panel, manifests and Desktop reference flow. Verify markers, note boundaries, paging, dismissal and explicit jumps. |
| Hardware · `codex/hardware` | ESP32 card readers, especially X4 touch and page keys. Test menu access, saved passage and failure paths. |
| Web · `codex/web` | Browser and WASM, keyboard and accessible note controls. Test dismissal and navigation. |
| Kindle · `codex/kindle` | Shared opt-in Device tools menu (including Waveshare), Paperwhite filesystem and simulated controls. Verify both profiles, with no writes or turns for previews. |

All five readers share Rust resolution and preview state. The
[Northern Reach](../examples/northern-reach.epub) fixture exercises a note
and its return link. The [tracker](parity.md#round-44--footnotes-and-internal-navigation)
lists controls, test coverage and the remaining physical checks.

## Round 43 · X4 Pro daily-driver reliability and diagnostics

Integrated from `d32f8d4`. **Home → Settings → Device & USB → Diagnostics**
lets the reader owner record ordinary unplugged use and
[export the latest 256 events](usb.md#export-diagnostics). Recording
starts off. The rolling history under `/Sinopia` excludes book IDs, text,
paths, credentials, input contents and raw console logs. It needs no
network. Failed history writes leave saving, page turns and sleep available.

| Workstream | Ownership and acceptance |
| --- | --- |
| Hardware · `codex/hardware` | Board firmware events for boot, Power, touch, turn and refresh timing, stack and heap. Test injected faults and off mode without a physical port. |
| Reading Statistics · `codex/reading-statistics-r43` | Bounded on-card history in the X4 diagnostic store. Exercise rotation, interrupted writes and malformed data independently of reading statistics. |
| Library · `codex/library-r43` | Explicit USB export, device and desktop protocol and CLI dispatch. Check cancellation, privacy and integrity with virtual ports. |
| Reader Experience · `codex/reader-experience` | Device settings for recording, export and clearing history. Keep touch and key control usable. |
| Integration · `codex/x4-calendar-integration` | Event schema, buffering, cover and save outcomes, daily reader entry points, cross-feature tests and documentation. Review and integrate into local main. |

The two round-specific branches preserved earlier unmerged work.
The integrated app at `16bec6c` passed the [software checks](parity.md#round-43--daily-driver-reliability).
The [device trial](x4-batch.md) is underway on `7b23116`. The owner
verified the unplugged baseline and enabled recording. Check touch after
USB, passage recovery, overnight drain and memory across longer sessions.

## Desktop milestones

1. **First-class macOS app** · Native bundle, Finder opening, menus,
   appearance and reading progress.
2. **Reading experience** · Find, bookmarks, highlights, selection, copy,
   jump history and persistent advanced typography.
3. **Device switching** · [Optional automatic progress sync](sync.md#sync-in-the-desktop-app)
   on EPUB open and close, Keychain storage, status, offline recovery
   and manual conflict review. Host validation uses local fixtures.
4. **[Library](../README.md#desktop-library)** · Cover artwork, grid and
   list views, named collections, book details, percentages and Continue
   Reading. Verified in the desktop host and packaged Mac app.
5. **[Reading ecosystem](../README.md#reader-exchange)** · Offline
   bookmark and highlight exchange, combined lifetime reading statistics,
   inline EPUB styles and an [ARMv7 Kindle launcher](../platforms/kindle/device/README.md).
   Tested with virtual X4 Pro and Paperwhite state folders. Physical Kindle
   input, refresh and exit still need a trial on a compatible reader.
6. **[Reliability and recovery](../README.md#recover-a-desktop-position)** ·
   Show failed position writes, retry the latest passage and ask before
   leaving an unsaved book. Recover interrupted saves only against the
   original local position. Preserve turns during automatic sync and
   recheck the remote revision before a retry. The Mac shelf and footer
   use the same text-based estimate. Tested with temporary stores,
   local servers, native document delivery and host simulators.
7. **[Device switching](../README.md#reader-exchange)** · Reconnect to
   remembered X4 Pro and Kindle state folders, review and transfer selected
   or missing EPUBs, compare exact passages and choose a position. Track
   shared marks to review deletions and preview history changes before
   import. View the last confirmed KOReader passage without a network call.
   The host scenario transfers a Desktop passage to a simulated X4 Pro,
   makes one turn and resumes on a simulated Paperwhite. Physical storage
   and display behavior still require device trials.
8. **[Reopen and organize Mac books](../README.md#desktop-library)** ·
   Resume external EPUBs and text files through Open Recent. Keep a
   verified copy in the library, watch additional folders and optionally
   include subfolders. Host tests compare the resumed page after a restart
   and after removal of the original. Native menu tests use isolated
   history. Persistence of the system menu depends on macOS settings.
9. **[Illustrated and reference EPUBs](../README.md#illustrated-epubs)** ·
   Open a packaged map in color, zoom and pan without moving the saved
   passage. Follow a footnote and return through location history. Choose
   distinct headings within one XHTML file from EPUB 3 or NCX contents.
   The Northern Reach host scenario checks passage offsets, saves and
   reading events. The text layout stays shared with the device readers.

10. **[Desktop notebook](../README.md#desktop-notebook)** · Extend a
    selection across pages in a chapter, add a note and color, then find
    the quotation from the shelf and reopen its location. Export Markdown
    on Mac with the title, full quotation and normalized offsets. Choose
    up to 32 passages for reader exchange from the larger local notebook.

11. **[Mac reading settings and accessibility](../README.md#mac-reading-settings-and-accessibility)** ·
    Install fonts and local dictionaries from Settings. Expose the visible
    shelf, book buttons, current paragraph and page actions through AppKit.
    Optionally reopen the last book at its saved passage after verifying
    its identity. Native tests cover the accessibility interface and
    Finder launch order. Spoken VoiceOver output still needs a listening test.

12. **[Reliable device switching](sync.md#sync-in-the-desktop-app)** ·
    Queue saved progress through rapid book changes and normal quit.
    Show pending books after restart and recheck the edition, account
    and server before retrying. [Reader exchange](../README.md#reader-exchange)
    includes watched folders and optional subfolders. Review individual
    passage deletions against the last exchange with that reader folder.

13. **[Recoverable notes and backups](../README.md#recover-notes-and-back-up-reading-data)** ·
    Compare interrupted edits against saved notes and shared marks on Mac.
    Recover passages independently and keep the original files. Back up
    local reading data without credentials, inspect the archive and
    restore a clean profile. Host tests reopen real records after restore.

14. **[Navigation and lookup](../README.md#navigation-and-lookup)** ·
    Follow Find results across the entire book. Jump to a whole-book
    page or percentage, return through history after changing text size
    and look up a word in the selection. A two-chapter Desktop test
    exercises the 300th match, a jump to 72% and the exact return anchor.

15. **[EPUB fidelity](../README.md#illustrated-epubs)** ·
    Read styled text, mixed scripts and diagrams on the same page.
    Zoom a map, reopen an image-only chapter and follow the 513th
    endnote. Check that a turn past an illustration maps to the same
    text position after a device handoff.

16. **[Larger libraries](../README.md#desktop-library)** · Find a
    65th unfinished book, add an EPUB to a 5,000-entry folder and
    search alternate filenames in batches. Open a surviving copy after
    a search. Find and export annotation 16,385 across more than 32 MiB
    of source text in the [Desktop Notebook](../README.md#desktop-notebook).

17. **[Mac accessibility and maintenance](../README.md#mac-reading-settings-and-accessibility)** ·
    Open a book, search, review contents, look up a word, annotate and
    export using the Mac accessibility controls. Check conflict and
    recovery choices. Exercise selection, undo and redo in a note.
    Replace a dictionary and remove a disabled font without changing
    source files. Native interface and host tests cover these paths.
    Listening to the full workflow with VoiceOver remains a manual check.

18. **[Daily-driver reliability](sync.md#recover-an-interrupted-upload)** ·
    Recover pending uploads from the library after an offline session
    or restart. Verify the original EPUB and both positions, stop a
    batch or forget an upload without losing the Mac save. Choose among
    grouped EPUB copies and preserve watched folders across concurrent
    edits. The [BookOrbit round trip](../tests/conformance/desktop_handoff.py)
    exercises Desktop, simulated X4 Pro and simulated Paperwhite saves
    against one loopback server, including a stale upload.

19. **[Everyday reading polish](../README.md#navigation-and-lookup)** ·
    Return to a chapter page after reflow, jump across the whole book
    or use percentages. Find canonically equivalent spellings and keep
    the original selection. Cancel a cold dictionary search or a large
    library Notebook export without losing a passage or replacing an
    existing document. Host checks cover chapter five, both reader
    adapters, Mac controls and search across decoder boundaries.

## X4 Pro sync priorities

**MVP · Manual sync.** Open, read, save and close a book from the shelf
without starting Wi-Fi, even after BookOrbit setup. When the reader
requests [KOReader sync](bookorbit.md#manual-sync), show the reader and
server percentages. Verify the exact passage before offering a choice
and confirm before replacing either save. A failed connection must leave
the local book and save usable.

**BookOrbit reading time.** The X4 Pro records time by default. Manual
BookOrbit sync [includes pending time for the open book](../platforms/esp32/x4-networking.md#send-reading-time-to-bookorbit).
A local fixture covers exact first-save agreement, both network routes,
a lost receipt, restart and duplicate acknowledgment. Hardware and live
server trials remain open. Earlier book totals stay local.

**Later · Automatic sync on ordinary opens and closes.** Consider Desktop,
Web and Kindle independently. On X4 Pro, first measure connection time,
peak memory and energy per sync against offline reading, including a
failed connection and return to sleep. The simulator uses the host network
and cannot establish those costs. Its optional **Read with sync** mode
remains available for individual sessions.

## X4 Pro interface pass

The second pass started at `e52eb30`. Keep physical validation in the
[combined trial](x4-batch.md). The [parity tracker](parity.md#x4-interface-validation)
separates host checks from physical results.

- **Reading** · Chapter panel, flat or grouped Contents, quick in-book
  controls, global sample text, full preview and two frontlight sliders.
- **Library and activity** · Book details, filtered saved passages, inline
  highlight editing, compact definitions and full entries. Reading stats
  opens on Week, with Month and Books alongside.
- **Connected reading** · Reader and server percentages with separate
  confirmation, one Tailscale switch, standalone enrollment, separate
  login tests and optional anonymous OPDS access. Sync remains manual.
- **Device & USB** · Persistent sleep, refresh, page-key and tap choices,
  microSD capacity, explicit font transfer, live preview and default selection.

### First interface pass

Starting from `302bc22`, three workstreams and integration updated the
daily reader. The [combined trial](x4-batch.md) includes these changes.

- Integration built Current book Home and a Settings list showing current
  values. The full app groups tap zones and font transfer in Device & USB.
- Library made Cover list the default and kept Cover grid and Compact
  list. Changing the layout retains focus and updates page totals.
- Reader Experience added Quiet page alongside the default Book page.
  Toggling the footer keeps the text in place and preserves book overrides.
- Networking added author labels, title jackets and separate actions for
  new and recognized books. Selecting a new book still requires confirmation.

See [validation](parity.md#x4-interface-validation) for the host and build
checks. Physical review remains pending.

## Round 42 · X4 Library paging and preferences

Integrated from `c5c8b9a`. Shared shelf `8992853` streams one entry per
file on request. X4 adapter `0cafd64` uses this in card order so a page
of five files stays full even when several share the same book ID.
List and grid show the page total and keep their sort order across cold
wake. The active filter resets on a fresh open. The [validation record](parity.md#round-42-validation)
covers copies, oversized libraries, failed presentation and interrupted
writes. The [combined device trial](x4-batch.md) remains deferred.

## Rounds 38–41 · Daily reading batch

Integrated from local main `4978b6c`. All nine workstreams used linked
worktrees based on the shared plan in `b6f2e02`. The full app passed
[host and offline build checks](parity.md#rounds-3841-validation).
[One later device trial](x4-batch.md) includes the round 37 USB installer.
At the end of round 41 the physical reader was still on round 36.

| Round | Owner | Acceptance |
| --- | --- | --- |
| 38 · Typography | Reader Experience owns core text layout. Reading Statistics owns the X4 appearance editor, records, reflow and sync preference hooks. Web owns the browser adapter. Integration owns core exports and desktop. | Compare layouts at matching geometry. Adjust margins, spacing, indent, weight, justification and hyphenation without moving the saved passage or breaking lookup. |
| 39 · Library | Hardware owns EPUB cover extraction and X4 thumbnails. Library owns SD browsing, grid, sorting and collections, including storage and shelf touch handling. | Decode bounded PNG and progressive JPEG covers, show fallbacks, preserve selection across view changes and reopen the right copy. |
| 40 · Reading tools | Device typography (Kindle session) owns shared annotations and their filesystem records. Dictionaries owns configurable reading tap zones and their controls. Integration owns the daily overlays, shared selection and controls, dispatch, footer, progress, navigation and touch routing. | Save and revisit bookmarks and highlights, navigate by chapter, show progress and change tap zones without counting extra turns. |
| 41 · Compatibility and stability | KOReader owns exact mapping and protocol fixtures. Networking owns broader EPUB ingestion in core package and XHTML modules. Integration owns repeated lifecycle checks, comparisons, manifests, full builds, documentation and handoff. | Exercise mismatched saves and additional EPUB structures. Reject ambiguous matches. Check combined memory use, interrupted writes, wake, layout and passage preservation. |

### Rounds 38–41 results

- **38 · Typography.** Shared Rust layout `52d5405`, X4 settings
  `727a838` and `f60d6a3`, Web `e921f28` and Desktop `e1f7c3b` share
  geometry, first-line indent, paragraph spacing, optional synthetic
  bold, justification and conservative automatic hyphens. X4 and Web
  retain defaults and overrides. Advanced desktop flags last one invocation.
- **39 · Library.** `4a4fe27`, `2ccccb5`, `8be6a34` and `f71337a`
  add PNG and progressive JPEG support, a five-item grid, filename
  ordering and Favourites and Finished collections. `ea2c77d` polls five
  files per batch, permits cancellation and remembers grid and sort during
  the active session. Card order remains the default.
- **40 · Reading tools.** `b84bc5e`, `3cc8a1d`, `8adbe33` and `ea2c77d`
  add shared local annotation storage and word selection, X4 Bookmarks,
  saved highlights, footer navigation and configurable reading tap zones.
  Desktop milestone 5 later added offline exchange with the Kindle and X4.
- **41 · Compatibility.** `a5d80c7`, `a029319` and `3a2a544` support
  BOM-marked UTF-16 XML, more package variants and unambiguous
  single-line-break normalization in exact KOReader mappings. Changed
  editions and ambiguous passages remain blocked. The previously reported
  unmatched EPUB still needs a real comparison.

## Round 37 · USB device management

Integrated from `a1d666b`, including the intervening main changes through
`e053de7`. [Install via USB](usb.md) sends a single TrueType font from a
Mac or Linux computer to the X4 Pro. Only **Home → Settings → Reading
defaults → Install via USB** enables the receiver. The reader retains
control of its microSD card throughout.

| Owner | Round-specific scope and acceptance |
| --- | --- |
| Hardware | ESP-IDF serial adapter and polling in the firmware tree. Bound every read, preserve the console, release resources on exit. Host checks and Xtensa build only. |
| Networking | Desktop sender and serial transport in `platforms/desktop/src/usb.rs` and submodules. Validate arguments and acknowledgements, handle busy ports, noise, stalls and interrupted sends. |
| Device typography (Kindle session) | `sinopia-device/src/typography` and its module file. Validate with the boot parser, respect catalog limits, stage and verify without replacing files. Exercise disposable cards. |
| Integration | Desktop CLI entry, manifests, serial contract, X4 settings and lifecycle, receiver, end-to-end simulator, builds, documentation and merge. |

### Round 37 results

Hardware `9e8354e`, device typography `78003aa` and Networking `de6f46f`
landed with the receiver, settings screen and shared validation in
`8930862`. The [virtual serial test](../platforms/desktop/tests/usb_font.rs)
installed Literata, reloaded it after simulated sleep and wake, preserved
the passage and turn count and rejected a renamed duplicate. The full
firmware passed the [offline checks](parity.md#round-37-validation).

**Next physical trial.** With a separately authorized firmware update,
check cancellation, transfer a trusted TTF with the monitor closed, wake,
select it and verify the same passage. Confirm buttons, touch, memory
headroom and console recovery. Try a second face on the same card.
The reader still runs round 36. Defer removal, live catalog reload and
other file types until that path works on hardware.

## Round 36 · Global settings, connectivity and X4 Pro usability

Integrated locally from `49d889a`. The [manual trial feedback](#follow-up-from-the-x4-pro-trial)
defines acceptance. Round-specific ownership below supersedes the default
ESP32 assignment. Use separate branches, virtual cards and synthetic services.
Integration owns the daily reader dispatch, service forms and routing.
After integration commit `4663e32`, Hardware updated the firmware replay
and Networking covered global settings on virtual cards. No hardware or live account access this round.

| Owner | Scope and acceptance |
| --- | --- |
| Library | ESP32 SD shelf and storage pagination. Combine 12 + 1 books as 5/5/3, preserve focus and actions across boundaries. |
| Networking | X4 OPDS browser, import and catalog worker. Mark known downloads and open a verified local copy without another request. |
| Hardware | Shared Wi-Fi store and discovery selection. Migrate existing networks, exercise two locations, update and forget. |
| Reader Experience | Home controls and cover handling. Remove Home Sleep, bound artwork work and diagnose fallback without leaking metadata. |
| KOReader Compatibility | Exact passage resolution diagnostics and X4 review outcomes. Distinguish missing and unsupported pointers without changing either save. |
| Dictionaries | Shared text layout and lookup hit-testing. Opt-in justified paragraphs with matching word selection. |
| Kindle | Constrained device font catalog in `sinopia-device`. Bounded user-installed TTFs and stable font identifiers. |
| Reading Statistics | X4 reading defaults, book overrides, appearance editor and persistence under `sdcard/appearance.rs`. Preserve passage and statistics. |
| Integration | Settings navigation, independent setup, explicit on-demand Tailscale and direct routes, migration, host tests and release builds. |

### Round 36 results

- **One X4 Pro app.** [Build the full reader](../platforms/esp32/README.md#physical-x4-pro).
  Keep smaller profiles for diagnostics. Home → Settings works before
  opening a book. Reading stays offline until an explicit network action.
- **Connected reading.** Five saved Wi-Fi networks serve both accounts.
  Existing private accounts retain their route. Tailscale defaults off on
  a fresh card. Disabling it pauses private services. Comparisons and
  browsing start from their reading actions. Known OPDS downloads open
  locally after identity verification.
- **Library and reading.** One shelf spans folders. Home drops Sleep and
  resolves more JPEG jackets, including supported wrappers. The shared
  renderer justifies wrapped paragraphs and keeps word lookup aligned.
  The X4 Pro loads user-supplied TTFs and applies reading defaults unless
  a book has its own settings. Resetting a book restores inheritance.
- **Screen design.** Keep titles, values and actions visible. Leave out
  permanent instruction footers and subtitles that repeat the controls.
  Reserve extra copy for a decision, risk or actionable error.

[Host and firmware checks](parity.md#round-36-validation) passed. The
subsequent device trial confirmed the two bundled faces and returning to
global defaults at the saved passage. Still open are setup migration,
moving between networks, three read-only comparisons on the same EPUB,
opening a known download, mixed-folder pagination and covers. Test a
user-supplied font across reflow, lookup, chapter navigation and wake
while measuring memory with the network active.

**Further typography work.** Compare real books with KOReader before
extending font families and weights, dictionary-based hyphenation,
independent margins and paragraph spacing. Carry the same reading
defaults and overrides to the other hosts as their adapters adopt them.

## Rounds 32–35 · X4 Pro batch before the next device trial

All four rounds are integrated from local main `a5c7a65`. Integration
owned manifests, routing in `daily.rs`, acceptance tests, documentation
and firmware builds. Each round started from the previous tested merge.
Testing used local fixtures. Sync stays manual and catalog credentials
stay separate.

| Round | Scope and owners | Acceptance |
| --- | --- | --- |
| 32 | Networking owns firmware network transport, Library owns portable OPDS Atom parsing, Hardware owns SD staging and discovery. Integration connects setup, catalog screens and the board worker. | Browse BookOrbit and download a validated EPUB under /Sinopia on both routes. Protect existing files, credentials and the reading position. |
| 33 | Library and Home polish with covers and reading statistics | Browse the shelf, resume and verify totals on representative books with and without artwork. |
| 34 | Reading, typography, navigation and dictionaries | Exercise touch and button controls without losing position or inflating reading time. |
| 35 | Performance, memory and daily use | Bound repeated work and run offline stress, build, recovery and regression checks. Prepare one consolidated hardware checklist. |

### Round 35 · Performance and reliability · integrated

Base `a92ee62`. Networking `c9efe27` grouped OPDS writes into 4 KiB
batches. Hardware `ac7e6cf` tested repeated connected jobs, cancellation
and recovery under a file descriptor limit. Reading Statistics `5eda073`
measured 30 offline reading cycles across ten cold boots. Integration
shared the Home thumbnail, kept Home reachable after a rejected catalog
refresh and added host-only allocation checks to CI.

The [results](parity.md#x4-pro-evidence) cover simulated use, three
firmware builds and offline recovery rehearsals. The [combined device
trial](x4-trial.md) found a stack overflow returning Home after changing
books. The Home fix passed the physical retest on `2e0e29f`.

### Follow-up from the X4 Pro trial

These were the acceptance criteria after testing `2e0e29f`. The installed
firmware still has the behavior described in the [trial](x4-trial.md).

- **Show one Library across folders.** A virtual card with 12 distinct
  EPUBs in `/Books` and one in `/Sinopia/Books` reproduced four screens
  of 5, 5, 2 and 1 books. The [portrait view](../platforms/esp32/src/sdcard/library/portrait.rs)
  shows a folder fraction such as `1/2` and restarts page numbers in
  each folder. Fill the five rows across folder boundaries and show one
  page number. Expect 5, 5 and 3 books, in the same order going forward
  and back. Test touch, keys, focus, book actions and resume on both
  sides of the boundary. Keep discovery bounded and avoid opening every
  EPUB to show a page count.
- **Make cover failures diagnosable.** Record a reason without titles or
  paths when Home substitutes a jacket. Distinguish absent or conflicting
  metadata, unsupported encoding, size limits, insufficient memory and
  read errors. Check EPUB 2 and 3, wrapped covers, progressive JPEG, PNG
  and large images. Prioritize new formats using the observed failures.
  Recheck the compiled stack budget and switching books on a cold cache.
- **Give Home one Settings screen.** Make Wi-Fi, Tailscale, OPDS and
  KOReader Sync top-level entries alongside Frontlight & battery. Allow
  setup with no book open. Remove the Home Sleep shortcut and its focus
  and touch targets. Keep Power and sleep in the reading menu.
- **Separate setup from reading.** Home → Browse OPDS books opens the
  catalog. The book menu → KOReader Sync compares the current book on
  request. If setup is missing, link to the relevant settings and return
  to the original task. Keep separate global credentials for the two
  services. Show BookOrbit only where the server type matters in setup.
  Opening a book must not trigger a connection.
- **Share saved Wi-Fi networks.** Both services use one bounded list.
  On demand, prefer the last successful visible network, then other saved
  networks. Allow choosing, updating and forgetting networks independently
  of service logins. Test moving between two networks, returning after
  sleep, changed passwords and no saved network in range.
- **Make Tailscale an explicit device setting.** Default to direct HTTPS
  on new devices. When enabled, use HTTPS over Tailscale for both services
  by default. Connect only on demand. Turning it off retains authorization
  until sign-out. A hostname can validate a choice but must never silently
  change it. If a private service cannot connect, explain why and keep
  it off public DNS. Allow an explicit direct exception for a public
  service paired with a private one.
- **Preserve existing setups.** Migrate saved networks, account choices
  and routes without retyping passwords or repeating enrollment. Test
  direct-only, private-only and mixed profiles. Disabling Tailscale must
  leave private profiles paused until reenabled or explicitly reconfigured.
- **Show which OPDS books are on the device.** Retrying the same download
  took about 68 seconds to report **Already downloaded**. Record a bounded
  association between the catalog source, a stable acquisition identifier
  and the local book after a successful import. Avoid storing credentials
  or signed URLs. Verify the local file still exists before showing
  **On device** and offering **Open** directly from the catalog. Keep
  **Download again** explicit. Do not infer a match from title alone.
  Test removal, changed editions and missing identifiers. Opening a known
  copy should preserve the passage without another download. Keep the
  content check for uncertain matches.
- **Explain sync failures.** Distinguish a private connection timeout,
  an absent server position and a position the EPUB mapper cannot resolve.
  Keep both saves intact and log only the reason. Repeat three identical
  read-only comparisons to measure memory recovery on the same book.

### Round 34 · Reading, type and navigation · integrated

Base `ec88a77`. Reader Experience owns the portable type controls,
Dictionaries owns lookup and definition panels, Hardware owns the
SD session’s local chapter transition. Integration owns the X4 menu,
the shared table of contents hookup, external fixtures and builds.
Confirm that a rejected chapter repaint preserves the last acknowledged
save and that closing an overlay adds no page turn.

Hardware `5a0b33f` shares the acknowledged save path between local jumps
and exact restores. Reader Experience `cff9dda` distinguishes type values
from adjustment buttons. Dictionaries `f333b81` adds a visible word picker,
definition navigation and an explicit way back to the page. The
[daily replay](../tests/conformance/x4_daily.py) compares touch and key
operation, passage saves and turn counts.

### Round 33 · Home and Library · integrated

Base `b95d4ae`. Library owns bounded EPUB cover extraction in core.
Reader Experience owns X4 Home and the portable portrait shelf drawing.
Reading Statistics owns a current-book activity view in the device layer.
Integration owns image decoding, display wiring, saved-book tests and
build verification. Library `5a7f925` added lazy cover access. Reader
Experience `b4c592f` and `c0cb66a` improved shelf titles and Home.
Reading Statistics `0d7bf0e` added a book and session breakdown.
The [mounted-card test](../platforms/esp32/tests/x4_home_activity.rs)
exercises touch and keys, fallback art, low-memory behavior and resume.

### Round 32 · BookOrbit OPDS · integrated

The connected X4 images now offer **Browse OPDS books** on Home, including
on a blank card. The reader reuses a saved network and BookOrbit origin,
asks for separate OPDS credentials and waits for an explicit browse.
Choose a catalog, select an EPUB and confirm **Add to Library**.
See [catalog setup and limits](../platforms/esp32/x4-networking.md#download-books-from-bookorbit).

Networking `e9aa185` streams both routes. Library `738db95` parses Atom
in portable Rust. Hardware `e254498` validates the staged EPUB and
publishes it under its content ID. Integration links the setup, worker,
controls and shelf. A synthetic download went from empty card through
cancel, confirm, page turn, restart and duplicate detection on each route.

## Round thirty-one · X4 Pro sync choices and optional Tailscale · integrated

From local main `1faee3d`, three specialists started at `3a5d4d5`.
The [manual sync flow](../platforms/esp32/x4-networking.md) now opens
on **Check progress** for a saved account. Compare excerpts from the
open EPUB, choose **Use server position** or **Use reader position**,
then confirm which save changes. Cancel is the safe default. The reader
rechecks both positions, sends at most once and verifies the response.
BookOrbit’s timestamp policy stays the same.

Paths are relative to `platforms/esp32/` unless otherwise noted.

| Session | Ownership and acceptance |
| --- | --- |
| Reader Experience | `src/x4/daily/transfer*` and `src/x4/daily/review*`. Present the choice and result screens, separate buttons from information and guard duplicate input, cancellation and failed refresh. |
| Hardware | `src/x4/connect*` and `src/x4/profile*`. Simplify setup and returning-user controls. Show the connection choice independently of server type. Preserve saved credentials and sign-out. |
| Networking | Firmware `x4_board/network*` and `daily/review*`. Choose direct or private transport per form in one native-capable image, bind confirmation to that route and reject fallback. Test both providers and cleanup. |
| Integration | Route and passage interfaces, standalone KOSync accessors, daily router, firmware workflow and external tests, visual review, build, recovery rehearsal and docs. After handoff, Integration owns the final wording and button outlines in the reading menu, setup and confirmation screens. |

Networking `4ed88c9`, Reader Experience `12df9ac` and Hardware `d840879`
landed with the excerpt accessor `6e7ebca` and integration `d80a124`.
The combined image supports ordinary HTTPS without enrollment and
uses Tailscale for short names and MagicDNS addresses. No fallback
between routes. [Host tests and firmware builds](parity.md#x4-pro-evidence)
passed. The offline and direct-only builds remain available.

**Device follow-up.** The [combined trial](x4-trial.md#physical-results)
confirmed a private comparison after unplugged wake without another
sign-in. One other book had no matching passage. Direct HTTPS needs a
separate endpoint. Reserve a confirmed write for an approved disposable save.

## Round thirty · X4 Pro connection reuse and memory stability · integrated

All nine sessions started at `b0b299b` from local main `5419b38`.
The [round 29 trial](parity.md#x4-pro-evidence)
measured 79.15 seconds for a confirmed send and a 2,335-byte internal
heap low point. Integration `cfe5d04` releases the radio while the reader
decides. A confirmed send shares one Wi-Fi association and, on the native
build, one Tailscale tunnel across a fresh comparison, at most one PUT and
a verification GET. Each exchange opens its own verified TLS connection.
An ambiguous write still requires a fresh manual check.

The [physical trial](parity.md#x4-pro-evidence) confirmed reuse across
three BookOrbit sends. The median send took 38.83 seconds. A separate
check still took 24–37 seconds. Measure Tailscale setup first when
investigating the remaining delay.

Round-specific ownership under `platforms/esp32/` included the following
assignments. Integration also owned the native TLS allocator setting.

| Session | Scope and acceptance check |
| --- | --- |
| Networking | Firmware `x4_board/network*` and `daily/review*`. Scope the transport to one worker, count opens and releases in host tests and reject stale or changed routes. |
| Hardware | `tailnet/` native code and probe. Release TLS independently of the tunnel, keep peer verification and bound memory across reconnects. Supply the disconnect ABI to Networking. |
| KOReader | `tools/koreader/kosync/`. Reduce and measure retained transfer state while preserving exact conflict checks and single-write semantics. |
| Reader Experience | `src/x4/daily*` review and transfer UI. Bound redraws during long checks and protect cancellation and confirmation against repeated input. |
| Library | `src/sdcard/` sync restore and tests. Bound working memory and verify repeated restore and failure cleanup. |
| Reading Statistics | `tests/x4_review_time*`. Check repeated slow, cancelled and completed transfers against reading time and turns. |
| Dictionaries | `tests/x4_review_lookup*`. Stress lookup after repeated sync exits and check resource release and passage stability. |
| Kindle | Firmware `x4_board/daily/workflow*` host harness. Exercise repeated transfers and recovery from interrupted sends through the real worker. |
| Web | `tests/conformance/x4_sync*`. Check repeated X4 and Web handoffs with a synthetic peer, including a changed record. |
| Integration | Worker memory instrumentation, trace analysis, cross-feature review, build and recovery checks, documentation and local main. |

**Next physical check.** Repeat the [transfer measurements](../platforms/esp32/x4-networking.md#remaining-physical-measurements)
with an idle sample after network cleanup. Free internal memory at the
result screen fell 848 bytes over three sends. Check for recovery or
continued loss over a longer session. Test sleep and offline reading after
an interruption and verify the passage on a second client.

**Follow-up in round 31.** Replace provider and timestamp jargon with
passage choices and make Tailscale optional in the same image.

## Round twenty-nine · Bidirectional KOReader sync on X4 Pro · integrated

All nine sessions started at `76437f0` from local main `c216f77`.
Integration `1a2be90` passed the [offline checks](parity.md#x4-pro-evidence).
The [firmware guide](../platforms/esp32/x4-networking.md#choose-which-passage-to-keep)
covers both directions. The same build passed a live BookOrbit trial.

**Check progress** stays read-only. **Resume reading** is the safe default.
For the same EPUB and an exact mapping, offer to continue from the
server or send this device's position. Explain which position changes
and require separate confirmation. An empty server can receive a first
save. Never overwrite an unmapped record or guess from a percentage.
BookOrbit requires an explicit decision to set progress now when the
reading time is unknown.

Recheck the file, displayed passage and entire remote record before a
change. A restore must render successfully before saving. Verify a send
with a fresh GET. If delivery is uncertain, ask for another comparison
and never retry a write automatically. Leave ordinary reading offline.

| Session | Round ownership and acceptance |
| --- | --- |
| KOReader Compatibility | Standalone KOSync protocol, owned single-use review, stale checks, canonical PUT recognition and verified read-back for both providers. |
| Networking | Firmware network module and tests. Bound GET and PUT over verified HTTPS on Wi-Fi and native Tailscale. Reject changed destinations and bad framing. |
| Hardware | Firmware daily review worker. Carry one review across disconnected jobs, check the acknowledged anchor and report precise outcomes. |
| Reader Experience | X4 daily transfer menu module. Touch and page-key parity, explicit direction, confirmation and safe defaults. |
| Library | SD session restore and tests. Present an exact target before saving and preserve the previous position on failure. |
| Reading Statistics | X4 review time scenarios. Exclude review and restore time from reading and avoid false page turns. |
| Dictionaries | Constrained X4 lookup and transfer scenarios. Release resources and retain the correct passage after sync. |
| Kindle | Independent firmware workflow tests with synthetic EPUB and service. Exercise confirmation, cancellation and repeated checks. |
| Web | Independent cross-host protocol fixtures under tests/conformance. Compare representative X4 and Web wire behavior for both directions. |
| Integration | X4 daily router and public review interface, combined worker and SD tests, build profiles, documentation and merges. |

**Physical trial.** The X4 Pro reused Tailscale authorization after the
update. A restored passage returned after sleep and wake. The tester
turned one page, sent that position to BookOrbit and saw **Server verified**.
The [measurements](parity.md#x4-pro-evidence) cover one book on USB.

**Follow-up in round 30.** Reduce the 79-second send and protect internal memory.
The three exchanges each started a new connection. Investigate reusing
the authorized connection within one confirmed operation. Keep the fresh
comparison and read-back, verify the destination on each request and
release the radio when finished. Measure repeated checks and interrupted
transfers against the observed 2,335-byte free internal heap minimum.

**Still open.** Verify the uploaded passage on a second client and exercise
more EPUBs. Check battery operation, authorization expiry, revocation,
local sign-out and network time bootstrap on a blank clock. Automatic
sync and physical OPDS import remain separate work.

## Round twenty-eight · X4 Pro connected setup · integrated

All nine sessions started at `3d09cc5` on local base `cb67173`.
Integration `b0bce6e` includes upstream `dc6497a`. See the
[setup guide](../platforms/esp32/x4-networking.md) and
[verification record](parity.md#x4-pro-evidence).

Start with a book, choose **KOReader Sync**, select Wi-Fi,
choose a provider and enter the server name and credentials. Use a full
MagicDNS hostname or a unique short name. Keep the verified HTTPS name
throughout the request. No clock or IP entry, LAN fallback for private
names, automatic checks during reading or remote progress writes.

| Owner | Scope and acceptance |
| --- | --- |
| reading-statistics | Verify connected setup, retries, automatic clock changes and cancelled approval never inflate reading time or modify the local passage. |
| web | Improve KOReader Sync discoverability and password correction in Web settings. Verify accessible show/hide and safe reset on exit, sign-out and retry. |
| reader-experience | Simplify the X4 KOReader Sync form to five fields, provider choice, password reveal and an optional Remember setting. Test touch, buttons, hiding secrets, scan and manual entry. |
| hardware | Speed up keyboard feedback with differential updates, bounded input buffering during display work and full cleanup on sensitive transitions. Test rapid entry, cancellation and panel failure. |
| networking | Obtain time automatically on explicit HTTPS checks after association. Bound the wait, reject bad time, preserve certificate checks and leave Wi-Fi discovery and association tests independent. |
| koreader-compatibility | Support explicit standard KOSync and BookOrbit comparisons. Pin each request path and media type and test incompatible combinations, errors and cancellation. |
| library | Remember non-secret setup fields under /Sinopia only with consent. Validate on load, support forgetting, and test interrupted writes and damaged profiles. |
| dictionaries | Exercise setup with constrained memory and file descriptors, including returning directly to offline lookup after editing, cancellation and retry. |
| kindle | Test the simplified X4 setup from an independent host harness alongside Paperwhite offline handoff. Confirm setup never changes the shared save. |
| Integration | Daily reader, menu and worker routing, native peer lookup, transport wiring, combined replay, builds and evidence. |

**What shipped locally.** Five setup fields, a choice of BookOrbit or
standard KOSync, password reveal and buffered keyboard input. Test Wi-Fi
returns to the draft. The worker checks time after association and resolves
private names against the authenticated peer map. The original Remember option saved
four public fields. The [follow-up](../platforms/esp32/x4-networking.md#what-the-reader-remembers)
adds an explicit **Passwords** option on hardware. The SD record is
reversibly masked and must be treated as sensitive.
On Web, Reading settings → KOReader Sync identifies BookOrbit as the
same-origin provider.

**Device trial · `48f5b8a`.** The X4 Pro completed three live BookOrbit
comparisons over verified HTTPS with one Tailscale approval. The second
check took about 18 seconds and the check after Power wake took about
19 seconds, excluding display refresh. All three showed **Server is ahead**.
See the [physical evidence](parity.md#x4-pro-evidence) and
[Tailscale sign-out instructions](../platforms/esp32/x4-networking.md#tailscale-sign-in).
The earlier connection failure did not recur with the new TLS allocator.

**Next connected-reading checks**

1. Exercise a confirmed restore to a known server passage and verify the
   local save after restart. Keep comparison read-only until confirmation.
2. Verify identity reuse across a cold boot and an app update. Test local
   sign-out, expiry and remote revocation. Check memory over repeated
   connections and preserve the acknowledged passage on failure.
3. Verify network clock setup on a blank reader independently of reading
   a running calendar.

**Round 28 scope.** This earlier firmware compared positions only. Round
29 adds confirmed restore and upload. Neither build syncs on ordinary
opens or closes.

## Round twenty-seven · Native Tailscale enrollment and BookOrbit · integrated

Base `50a13f2`. All nine sessions started at `22a98f5`. The [experimental
reader](../platforms/esp32/x4-networking.md) at `d86a102` requests interactive
approval and compares one saved passage over verified HTTPS. The user
supplies a full `ts.net` hostname for TLS and the peer IPv4 address for
routing. There is no ordinary BookOrbit dialer in this profile. The
daily `x4-fast` profile remains offline.

| Workstream | Delivered and checked |
| --- | --- |
| Reader Experience | A separate peer field, private approval screen and touch or button cancellation. |
| Networking | A bounded, one-use native client. Host tests rejected bad approval links, expired peers and failed shutdown. |
| Hardware | An isolated ESP32-S3 TLS exchange with the original server name, a synthetic progress GET and a rejected hostname mismatch. |
| KOReader Compatibility | Recheck the EPUB and anchor after enrollment before reporting even a missing or unmapped record. |
| Library | Desktop OPDS search and acquisition into a disposable X4 card. A short download and cross-origin redirects leave the shelf intact. |
| Reading Statistics | Delayed approval, dismissal and sleep preserve the passage, reading time and turn count. |
| Dictionaries | Offline lookup and page turns still work after cancellation under a constrained file limit. |
| Web | Discard delayed results after a change of account or origin. Require fresh sign-in after expiry. |
| Kindle | Both simulated Paperwhites recover from expired confirmation and keep the source passage through reflow and offline reopen. |
| Integration | Pinned native build, reader worker, shared route and TLS checks, full touch-to-result host replay and CrossPoint restore rehearsal. |

**Next acceptance check.** On a separately authorized reader, approve a
temporary node, compare an existing EPUB, return to the unchanged page
and remove the node. Record real route, memory, timing and radio shutdown
evidence [in the parity tracker](parity.md#x4-pro-evidence). Reusable
enrollment, OPDS acquisition and applying or publishing a position on
hardware remain open. Automatic sync remains deferred.

## Round twenty-six · Native Tailscale foundations and offline daily reading · integrated

Base `f23b663`. All nine sessions started at `85a5b33`. Keep the daily reader offline. The connected experiment
must preserve the BookOrbit HTTPS name over a private route and stop on
failure. A successful host fixture or Xtensa build alone cannot establish
tailnet reachability. No live service, account, enrollment or physical
network trial this round. Manual sync remains the goal.

| Owner | Scope and acceptance |
| --- | --- |
| Networking | Firmware `x4_board/network.rs` and children. One pinned tunnel peer, verified hostname, no LAN fallback. Test direct and relay fixtures, cancellation and teardown. |
| Hardware | Board `daily.rs`, input, display and offline trace checker. Separate measured timing, cleanup, battery and Power cycles from USB restarts and simulated results. |
| Reader Experience | X4 `connect.rs` and children. Make reachability, one-use setup and cancellation clear on touch and keys. |
| Library | ESP32 `sdcard.rs` and new import module. Stage bounded EPUB downloads on disposable cards. Check cancellation, validation, collisions and shelf visibility. |
| KOReader | `tools/koreader/kosync`. Test confirmed manual transfer in both directions with synthetic senders, exact matches, stale checks and read-back. |
| Reading Statistics | Device history, statistics and tests. Check 50 turns and ten cold sleeps with interruptions, retries and book changes. |
| Dictionaries | Device lookup and dictionary tests. Bound repeated lookup work, cancellation and resume with large or damaged inputs. |
| Web | Browser review and local fixtures. Recover from a competing reader or failed transfer without losing the passage. |
| Kindle | PW5 and PW6 filesystem adapters. Check cross-device passage handoff, reflow, rejected display and restart. |
| Integration | Manifests, SDK and native component feasibility, cross-host checks, CI, docs and all device access. Keep third-party code isolated from offline firmware. |

**Installed offline.** The [daily build](parity.md#x4-pro-evidence)
at `6192e41` includes the simplified shelf, a retry for time-only saves
after an overlay, forward-only dictionary validation and numbered redraw
and battery diagnostics. The physical board reopened a saved book.

**Connected foundations.** The isolated [ESP32-S3 probe](../platforms/esp32/tailnet/README.md)
linked MicroLink and ESP-TLS. QEMU exercised ten disconnected client
lifecycles and real socket binding on a synthetic interface. The separate
Rust host fixtures tested pinned direct and relay streams, expiry,
cancellation and cleanup. The radio build rejects ordinary station
connections to `ts.net`. No reader build includes a tunnel client.

The [manual transfer API](../tools/koreader/kosync/HANDOFF.md) checks
exact passages, consumes an explicit confirmation, rechecks the remote
and verifies a publication. Simulated cards exercised [bounded EPUB staging](../platforms/esp32/src/sdcard/import.rs)
and [X4 to Paperwhite round trips](../platforms/kindle/verify_handoff.py).
Web requires a fresh comparison after competing or interrupted transfers.
Manual changes and OPDS import are still unavailable on the physical X4.

**Next decision.** Establish a safe, revocable identity independent of
CrossPoint storage. Connect the native provider to the Rust adapter on
a separately approved, isolated test tailnet. Verify the same HTTPS
identity over direct and relay connections, an interrupted request,
memory headroom and complete shutdown before considering a trial on
the daily reader. Keep physical validation offline until then.

## Round twenty-five · Connected reading foundations and X4 Pro reliability · integrated

Base `966817d`. All nine sessions started from `3e73e59`.
The first connected operation is **Check BookOrbit progress**
for the open EPUB. Show a read-only comparison, return to the same page
and shut down the radio. Ordinary reading, wake and book selection stay
offline. Keep the installed fast build available for comparison. Remote
writes, automatic sync, OPDS downloads and a native tunnel come later.

| Owner | Round 25 scope and acceptance |
| --- | --- |
| Networking | Firmware `x4_board/network.rs`, its children, module declaration in `x4_board.rs` and SDK defaults. On-demand Wi-Fi and verified HTTPS GET with bounded reads, cancellation, teardown and resource measurements. No persistent credentials. |
| KOReader | `tools/koreader/kosync`. Read-only seekable BookOrbit comparison via the existing sender. Test exact, unsupported, missing, wrong-document and interrupted responses without writes. |
| Reader Experience | X4 `connect.rs` and its children plus module export in `x4.rs`. Session-only connection form and review controls for touch and page keys. Mask secrets and test cancel and submit. |
| Hardware | Firmware `x4_board/differential.rs`, `pins/` and new host checks. Profile refresh costs and reduce safe transfer overhead. Verify every sixth cleanup, error recovery and repeated turns. Keep stock panel voltages. |
| Library | ESP32 `sdcard/library.rs` and children plus shelf tests. Improve finding marked and recent books across folders and paging, preserve selection and avoid rescans on redraw. |
| Reading Statistics | Device history and statistics. Test sustained reading with repeated review interruptions, failed saves, sleep and cold restart. Never count hidden time or phantom turns. |
| Dictionaries | Device lookup and X4 lookup tests. Keep slow or damaged dictionary operations cancellable and verify immediate navigation after dismissal and resume. |
| Web | Accessible manual sync review and offline recovery. Exercise cancellation and failed requests without losing the visible passage. |
| Kindle | Host adapter and tests. Check repeated review, navigation, suspend and resume on both Paperwhite profiles using local fixtures. |
| Integration | Firmware manifest and lock, architecture policy, daily reader and board loop, menu, simulator, cross-host tests and device access. Wire the sender and review UI after their contracts land. |

**Delivered.** The [experimental profile](../platforms/esp32/x4-networking.md)
connects the form, one-shot transport and exact passage comparison
(`1a0f760`). Host fixtures exercise cancellation and returning to the page.
Sharing one copy of each bundled font (`7d7fb87`) brought both release
images within the CrossPoint recovery limit. The offline reader can find
marked and recent books across folders. Tests cover failed cleanup refreshes,
statistics retries, interrupted lookups, Web cancellation and Kindle resume.

**Library follow-up.** The on-device Find and resume check passed, but
the purpose of Find was unclear. The daily Library now shows the page
number between Previous and Next. Long-press a book or hold both page
keys to open Book actions directly. The next-match commands and their
extra recent-ID writes have been removed from this reader.

**Next.** BookOrbit here requires Tailscale. Keep physical tests offline
until native Tailscale is ready. First demonstrate a bounded tunnel with
verified HTTPS, cancellation and teardown on a test setup. Measure memory
and energy before enabling it for readers. Keep manual progress changes
and OPDS imports separate from read-only comparison. The [device tracker](parity.md#x4-pro-evidence)
separates the six-turn battery check from the remaining 50-press test,
ten sleep cycles, light persistence, ghosting and overnight drain.
The 500 ms turn target remains open.

## Round twenty-four · X4 Pro daily reading · integrated

Base `200cc08`. All nine sessions started from `3c4d5a2`. Integration
included concurrent CI fixes through `1abd2e5`. Home is the landing
screen when no book is selected. A saved book reopens directly. The
reader reported a misleading library hint, wasted space below five
rows and every other page press apparently going missing.

| Owner | Assignment and acceptance |
| --- | --- |
| Reader Experience | X4 `daily/home.rs` and children. Accessible Home with a typographic cover, real book totals, touch targets and matching key navigation. |
| Library | Portrait shelf drawing, hit testing and SD browser. Fill the height with legible rows, include an explicit Home target on daily, keep action menus and landscape intact. |
| Hardware | Board panel driver in `x4_board.rs` and new driver modules. Prototype guarded differential turns for identified panels with full fallback and cleanup. Test failure and resync without hardware. |
| Networking | X4 `input.rs`, board `daily.rs` input loop and new input modules. Trace consecutive presses during and after redraw. Preserve holds, reject bounce and avoid phantom turns. Document transport constraints separately. |
| Reading Statistics | Device history and statistics. Verify time and turns across repeated Home, settings, sleep and cold resume. Keep home totals bounded and undated. |
| Dictionaries | Device lookup and X4 dictionary tests. Check held words, cancellation and fresh input after dismissal. |
| KOReader | Seekable manual sync adapter and tests. Exercise interrupted bounded transfers and recovery for a future on-demand device connection. |
| Web | Browser reader and tests. Ensure shelf and reading instructions match the current screen, preserve touch and keyboard access. |
| Kindle | Kindle host and tests. Verify repeated page turns and resume on both profiles, including failed refresh and no double counts. |
| Integration | Daily navigation, menu, shared exports, simulator, conformance, firmware integration and device evidence. Review each branch before merging. |

**Implemented in `e727b6e`.** [Home](simulator.md#try-the-x4-pro-daily-firmware-controls)
pairs a title illustration with per-book reading time, turns, Continue
reading, Library, Settings and Sleep. The Library now fills the portrait
screen with five detailed rows and separate page controls. A shelf tap
opens a book. Only the reading page offers the center menu gesture.

The timed key regression reproduced 25 accepted presses out of 50.
Continuous polling accepted all 50 on that trace. A separate daily replay
matched every page across 50 turns and ten cold wakes. A rejected refresh
did not publish the failed turn. The [fast profile](../platforms/esp32/firmware/src/x4_board/differential.rs)
keeps the previous image in the panel controller and uses a full refresh
after five differential turns. The full-only profile remains available.

The statistics tracker retries a pending turn on a repeated acknowledgement.
A pending dictionary lookup shows the selected word. Both Paperwhite host
profiles passed 100 turns and ten wake cycles. Web puts Continue reading
first and returns keyboard control when the library closes. KOReader
responses can be collected in bounded chunks. The [transport checklist](../platforms/esp32/x4-networking.md)
records remaining Wi-Fi and TLS work. Daily firmware stays offline.

**Device checks.** Measure physical turns against the previous 1.92–1.94 s
full refresh, targeting under 500 ms for ordinary turns. Check repeated
buttons, ghosting, exact resume, frontlight, battery and overnight drain.
See [X4 Pro evidence](parity.md#x4-pro-evidence).

## Round twenty-three · Faster, touch-first X4 Pro reading · integrated

Baseline `344bd36`. The target is one tap to find the reading controls,
faster page turns and the same acknowledged page on Power wake.

| Session | Round ownership and acceptance |
| --- | --- |
| Hardware | Board `pins.rs` and its modules. Use hardware SPI for daily writes only after two QY probes. Keep control bytes, waveform and failure handling. |
| Reader Experience | `platforms/esp32/src/x4/menu.rs`. Shared 480 × 800 touch menu with labeled targets, accessible by key too. Test pixels and hit areas. |
| Library | `platforms/esp32/src/sdcard.rs` and `sdcard/library.rs`. Retry interrupted acknowledged saves before sleep. Check failed writes and unchanged files. |
| Reading Statistics | `sinopia-device` history. Recover turn counts across repeated suspension and restart, avoid duplicate writes and hidden time. |
| Networking | Board `touch.rs` and its modules. Reject stale contacts across refresh and wake without dropping the next fresh tap. No radio. |
| Dictionaries | Device dictionary lookup and X4 tests. Bound unnecessary redraws during lookup, cancel and return to the original passage. |
| KOReader | Seekable sync tests. Ensure offline sleep and cold restart preserve a manually restored passage without network activity. |
| Kindle | Kindle adapter and tests. Exercise touch navigation, failed refresh and cold resume on both host profiles. |
| Web | Web client and browser tests. Make reading controls easy to find by touch and preserve offline resume and keyboard access. |
| Integration | Board parent, timing, `daily.rs`, power, shared X4 exports, simulator, fixtures, cross-host tests and exclusive physical trial. |

All nine sessions started from `968dd02`. The installed daily application
(`a1c1310`) and the [offline simulator](simulator.md#try-the-x4-pro-daily-firmware-controls)
(`fd635a3`) share the reading menu, quick settings and sleep checkpoint.
Tap the center of a page to find the controls. Page buttons remain shortcuts.
The reader retries outstanding saves before sleep and warns if they fail.

On the [physical X4 Pro](parity.md#x4-pro-evidence), switching to hardware
SPI after panel identification cut full refresh time from about 6.2 to
1.9 seconds. The panel cycle now accounts for about 1.7 seconds. A saved
passage reopened at startup. Three page turns by key, a shelf return
and opening a book by touch completed. The host replay checks cold wake
after reflow and a light change, including rejected turns and save errors.

**Next checks.** Compare the visible passage, type and frontlight after
Power wake on the same book. Check repeated turns for ghosting, measure
idle drain and verify the battery indication. Make the frontlight label
clearer on the device. Manual BookOrbit sync remains a separate MVP goal.

## Round twenty-two · Offline daily reading on X4 Pro · integrated

Baseline `21e3f3f`. Open a local EPUB, turn pages, set type and light,
sleep and return to the same passage after waking. Check the book, size,
turn count, battery and physical controls. Ordinary use stays offline.

| Owner | Scope and acceptance |
| --- | --- |
| Hardware | Board `power.rs`. Bounded warm and cool output, deep sleep after card release, wake by Power. |
| Reader Experience | Board `settings.rs`. Readable light and battery panel with touch and button controls. |
| Library | SD reader and shelf discovery. Open an ordinary card and keep every save under `/Sinopia`. |
| Reading Statistics | Board `idle.rs` and device history tests. Ignore boot holds, distinguish short and long Power, sleep after inactivity and exclude hidden time. |
| Networking | Board `touch.rs` and its I²C driver. Read battery and charge state without affecting touch or starting Wi-Fi. |
| Dictionaries | Validate mounted dictionary use, cancellation and recovery without changing other files. |
| KOReader | Exercise offline manual review against interrupted or changed FAT saves. |
| Web | Verify suspended reading and offline resume after storage errors. |
| Kindle | Check sleep and cold resume with interrupted saves on both profiles. |
| Integration | Own firmware entry points and manifest, board event loop and diagnostics, CI, recovery, physical installation and evidence. |

All nine branches landed from `cd40dd2`. The installed app from `674745b`
mounted the existing card, displayed a shelf and acknowledged a book open,
page turn and return to the shelf. The [evidence log](parity.md#x4-pro-evidence)
separates these observations from virtual restart and recovery tests.
Board modules live under `platforms/esp32/firmware/src/x4_board/`.
Only the main session may use the reader. Keep the original app recoverable
and leave the authorized development build installed between trials.

## Round twenty-one · Physical offline reading on X4 Pro · software integrated

Baseline `0b2ace0`. Session base `3c78580`. Integrated implementation
`8f29d55`. The [board builds](../platforms/esp32/README.md#physical-x4-pro)
now connect the Rust reader to SDMMC, the QY display, page buttons and
optional touch. The first physical trial displayed the bundled EPUB
upside down. Integration rotated the physical scan and adjusted the
touch coordinates. The corrected build completed a panel refresh. The
original CrossPoint app was restored and verified. See the
[device observations](parity.md#x4-pro-evidence).

| Owner | Delivered and checked |
| --- | --- |
| Hardware | One-bit SDMMC with power sequencing, a sector read, four bounded attempts and cleanup without formatting. |
| Reader Experience | GT911 polling, Home on release, cancelled contacts and mock corner tests. |
| Library | Bounded discovery on a mounted card. Both EPUBs were found on virtual FAT before any reader state existed. |
| Reading Statistics | Two books, four sessions and five acknowledged turns. Hidden time and a failed refresh were excluded. |
| Dictionaries | Interrupted validation, cold restart, lookup and return to the original passage with a large local dictionary. |
| KOReader | The saved interior passage survived reflow and manual review. A changed EPUB blocked the proposed restore. |
| Networking | Configured BookOrbit made zero connections during ordinary reading, save failures, retries and restart. |
| Web | Two same-title editions resumed independently across offline Chromium restarts. |
| Kindle | PW5 and PW6 recovered the correct passages, sizes and pixels after a rejected turn. |
| Integration | Board profiles, test-card guard, two-key controls, power pause, touch fallback, controller data tests, builds and exclusive physical trial. |

**Remaining acceptance test.** Use a separate FAT card. Inspect the books
without creating saves, then enable writes on the designated card. Choose
the second EPUB, turn twice, enlarge type, revisit the shelf, restart and
confirm the same passage, type and turn count. Check physical touch and Home
against the button results. Measure refresh time and power before adding
deep sleep, frontlight and battery controls. Ordinary reading stays offline.

## Round twenty · X4 Pro bring-up and persistent firmware · integrated

Baseline `01e0da7`. Session base `b72c022`. Integrated implementation
`2604463`. Two independent S3 boots and the desktop simulator showed
the same page after a key turn, tap and type change. The first boot
started on a clean shelf and selected the second EPUB. The second
restored the book from virtual FAT. A cold open left only 96 bytes on
the original stack, so the reader now runs on a dedicated 48 KiB stack
with a test for at least 4 KiB of headroom.

| Owner | Assignment and acceptance |
| --- | --- |
| Hardware | Firmware entry point, manifest, physical X4 Pro board modules and board notes. Compile an opt-in display and page-key loop using verified board data, with bounded failures. |
| Library | Firmware `src/persistent.rs` and submodules, virtual partition and QEMU persistence runner. Mount a disposable filesystem, read a local EPUB, persist changes and prove a second boot. |
| Reader Experience | ESP32 `src/x4.rs` and startup hooks in `sdcard.rs` and `sdcard/library.rs`. Exercise local shelf discovery, input and restart without recording a hidden book open. |
| Reading Statistics | Device history, SD accounting and statistics tests. Check cold restart, interrupted saves and failed presentation without double counting. |
| Dictionaries | Device lexicon and dictionary tools. Verify constrained lookup and recovery across restarts. |
| KOReader | Desktop manual review and KOSync. Use seekable input with bounded memory and check interrupted or changed files. |
| Networking | Shared OPDS and embedded transport boundaries. Test constrained responses and cancellation without a live service. |
| Web | Browser startup and persistence. Verify the same offline passage after restart with failed storage operations. |
| Kindle | Filesystem startup and recovery. Check offline reopen and damaged or replaced files. |
| Integration | Exclusive device and backup access, recovery checks, `x4/panel.rs` reverse scan for Hardware, cross-host evidence, final firmware integration, workspace, CI and docs. |

**Integrated checks.** The host tests also cover history repair across
five processes, interrupted dictionary installation, bounded OPDS reads
and manual sync against an open EPUB. Web can save the reader for offline
startup. Kindle checks the saved passage before showing a book. The
Waveshare build and pin-free seven-step diagnostic remain separate.

**Physical boundary.** The [probe and display builds](../platforms/esp32/README.md#physical-x4-pro)
both rejected the missing panel under emulation. The [recovery check](../platforms/esp32/README.md#crosspoint-recovery-check)
matched two full device reads and the installed CrossPoint build.
The app swap and restore ran on a disposable image. Only the main
session can access the device, with separate approval before writing.
See the [evidence tracker](parity.md#x4-pro-evidence).

**Next on the X4 Pro.** Protect the SD data and confirm the recovery
plan. Verify the actual controller, first page, physical page keys and
return to CrossPoint. Then connect the mounted-card reader to the board,
starting with read-only discovery and a disposable card for save tests.
Retain offline startup and manual BookOrbit sync as the MVP policy.

## Round nineteen · Shared application architecture and X4 Pro foundations · integrated

Baseline `0f0d53c`. Shared interface `98b34bc`. Integrated implementation
`1edc0da`. Desktop folders, Web, Kindle and both SD profiles use the
[same Rust router](architecture.md#application-navigation) for library
opens and returns. Web and SD can resume the reader already in memory.
Desktop folders and Kindle reload the saved passage. Ordinary opens
stay offline. Native controls, storage and presentation remain in the adapters.

| Owner | Scope and acceptance |
| --- | --- |
| Integration | Shared app router, exports at kickoff, cross-host tests, desktop simulator SD panel adapter, CI and architecture evidence. Check bounded state and rejected presentation. |
| Reader Experience | ESP32 SD library and touch routing. Use shared open, return and retained-book decisions with buttons and touch. |
| Library | Desktop library and window. Route local selection and Back through the shared app and preserve shelf focus and filters. |
| Reading Statistics | Reader session in `sinopia-reader/src/lib.rs` after kickoff, device history, SD tools and desktop progress. Share visibility or suspension decisions and prevent duplicate accounting. After the SD shelf merge, guard the public SD button, touch and poll entry points during suspension. |
| KOReader | Reader sync policy, desktop sync example and simulator connected sync. Share manual review decisions and protect local progress on cancellation. |
| Networking | Reader OPDS, desktop networking and simulator connected catalog. Share a bounded catalog operation and its failure policy. |
| Dictionaries | Core dictionary and device lexicon and dictionary UI. Share selection or management policy and exercise missing and damaged slots. |
| Hardware | ESP32 X4 modules, firmware and ESP32 notes. Implement a bounded virtual panel driver with failure injection and validate in the pin-free diagnostic. |
| Web | WASM and browser. Use shared navigation on the accessible shelf and test a return and reopen. |
| Kindle | Filesystem adapter. Use shared navigation for physical-style inputs and test return, reopen and rejected presentation on host. |

The [two-edition replay](../tests/conformance/navigation.py) rejected
the first switch, opened the correct book on retry and preserved the other
book's passage and single turn across restart on all four profiles.
Integration review caught SD shelf and tool input bypassing suspension.
Direct button, touch and dictionary polling now wait for resume.

The [virtual panel driver](../platforms/esp32/src/x4/panel.rs) runs in
the desktop X4 Pro reader and the pin-free S3 diagnostic. Host and QEMU
agreed on seven reader steps and on aborting a row failure and a BUSY
timeout. The diagnostic reads a bundled EPUB. Physical controller commands,
wiring, SD, power and live connectivity remain unverified.

## Round eighteen · X4 Pro firmware and simulator convergence · integrated

Baseline `d006bd6`. Integrated implementation `51a1d50`.
The [X4 Pro simulator](simulator.md#try-sleep-and-wake) and the
[ESP32-S3 diagnostic](../platforms/esp32/README.md#x4-pro-virtual-reader)
run the same Rust reading application. The release firmware booted in
QEMU. Its seven steps matched the host, including a swipe, an ignored
button during sleep, a wake repaint and a rejected page turn. The
simulator reopened the last acknowledged passage from a virtual card.

| Owner | Scope and acceptance |
| --- | --- |
| Integration | `platforms/esp32/src/{lib,x4,sdcard}.rs`, `sdcard/library.rs`, simulator dispatch, CI and cross-host replay. Share presentation, input and sleep transitions. |
| Hardware | ESP32 firmware, `src/x4/input.rs` and ESP32 guide. Build a pin-free X4 Pro diagnostic and compare Xtensa execution with a host trace. Keep the Waveshare build separate. |
| Reader Experience | `platforms/esp32/src/x4/panel.rs`. Stream portrait Mono1 pixels to a virtual landscape panel in bounded rows and verify orientation and errors. |
| Reading Statistics | `platforms/esp32/src/sdcard/tools.rs` and device history. Exclude suspended time, preserve overlay visibility and count only acknowledged turns. |
| Library | Storage and `platforms/esp32/tests/x4_storage.rs`. Check restart and recovery on an interrupted FAT save, stale last-book hint and damaged media. |
| Dictionaries | `platforms/esp32/tests/x4_dictionary.rs` and dictionary implementation. Check lookup and cancellation under bounded SD reads, with no extra turn. |
| KOReader Compatibility | Core EPUB XPointer and KOSync helpers. Resolve both directions from seekable storage with embedded limits and no whole-book buffer. |
| Networking | Simulator connected service and transport tests. Verify no ambient requests on ordinary reading, bounded failure and offline recovery after an explicit request. |
| Kindle | Kindle and `tests/conformance/x4_resume.py`. Independently compare durable passage, presentation failure and fresh restart across X4 Pro and Paperwhite. |
| Web | Web and `tests/conformance/x4_web.test.mjs`. Compare portrait pixels and passage against WASM after matched input and restart. |

**What remains for the X4 Pro MVP.** The [parity tracker](parity.md#x4-pro-evidence)
separates host storage, virtual firmware and hardware evidence. The
diagnostic uses a bundled book and retains memory during sleep. It
exceeded the default 1,500 KiB application slot. The 3 MiB virtual slot
does not establish that the image fits the device. Confirm the board,
partition layout and recovery path before any device write. Physical
display, touch, keys, frontlight, power, SD and networking still need
board integration. Keep manual sync on demand and measure its cost.

## Round seventeen · Bidirectional BookOrbit progress · integrated

Baseline `ef1d2dc`. Integrated implementation `0f793f9`.
Use [Read with sync](bookorbit.md#read-with-sync) on any simulator,
[`sync --read` on Desktop](sync.md#read-on-desktop) or
[BookOrbit progress on Web](../platforms/web/README.md#sync-epub-progress-with-bookorbit).
Sinopia reads and writes supported KOReader passages directly from the same
EPUB. Automatic sync is opt-in. Conflicting saves go to review. A percentage
estimate can move the local reader only after confirmation.

| Owner | Scope and acceptance |
| --- | --- |
| KOReader Compatibility | Core EPUB XPointer conversion in both directions, including non-linear spine and inline Unicode text |
| Reader Experience | Shared percentage, approximate location and excerpt with bounded memory |
| Networking | KOSync EPUB-aware preview, fresh comparisons, scoped writes and undo |
| Reading Statistics | Automatic desktop and simulator sync session with conflict checks, no writes on a silent reopen |
| Library | Desktop synced reading lifecycle, including offline and failed exits |
| Hardware | Simulator opt-in connected reading on SD and Paperwhite, separate from physical networking |
| Kindle | Cross-profile BookOrbit loopback checks for receive, read, send, restart and conflict |
| Web | In-app same-origin progress with separate login, confirmation, touch controls and browser tests |
| Dictionaries | Independent KOReader or crengine validation and reproducible evidence |
| Integration | Core exports and manifests, sync decisions, manual review and simulator sync panel, CI, tests and documentation |

Disposable services exercised receive, turn, send, silent reopen and
conflict handling. The X4 Pro and PW6 simulators exchanged progress in both
directions. Web matched 49 reading locations captured from KOReader’s
crengine on one EPUB. See the [parity tracker](parity.md) for limits.
Broader EPUB coverage, the full KOReader client, live BookOrbit and physical
networking remain unverified. Device firmware is unchanged.

## Round sixteen · Touch-first interaction and navigation · integrated

Baseline `b32eb11`. Integrated implementation `8003ae8`.
The [touch walkthrough](simulator.md#try-the-touch-walkthrough) takes
you from BookOrbit setup to a definition on a virtual X4 Pro using
only the pointer. Web, desktop and all four simulated profiles share
page gestures and word targeting. Hosts handle contacts, scaling and
time. Keyboard, button and accessible browser controls remain available.

| Owner | Scope | Acceptance check |
| --- | --- | --- |
| Reader Experience | Simulator window and worker | Translate a primary touch or mouse contact once, ignoring gutters, cancellation and stale frames |
| Library | Desktop window and library | Open a visible book directly and route reading gestures through WindowView |
| Reading Statistics | Desktop progress and ReadingView | Turn, reflow, visit statistics and dismiss overlays with correct time and saves |
| Dictionaries | Core dictionary and text hit testing, device Tools and panels | Hold a word for lookup. Keep the selection through dictionary loading and dismiss without a turn |
| Networking | Simulator connected/menu/field.rs and touch keyboard | Enter a server, masked credentials and a search using on-screen keys |
| KOReader Compatibility | Simulator connected/menu.rs, panel.rs and review tests | Tap visible rows, scroll long lists and require a separate confirmation for writes |
| Hardware | SD simulator and ESP32 adapter | Portrait and landscape reading, Aa, tools, library and action routing |
| Kindle | Paperwhite simulator and Kindle adapter | Both profiles support shelf, page, Aa and tools gestures |
| Web | Web reader and browser tests | Touch page navigation and long-press lookup with accessible alternatives |
| Integration | Shared gesture and row geometry, device shelf Actions, simulator Key and final shelf hints after handoff, replay, CI and docs | Pointer-only connected reading with disposable accounts, cross-host checks and rejected refreshes |

The [panel replay](../tests/conformance/touch.py) downloaded *The Tide
Clock*, turned one page, enlarged the text and opened the same **Buoy**
definition as the button workflow. All four profiles restored the passage
after changing type and restarting. Dismissing the **Harbour** definition
restored the original page on each profile.

The workspace passed 392 default tests and 268 without default features.
The simulator passed 124 default tests and 42 with networking disabled.
Chromium passed 150 runs across two widths. The portable build, memory
benchmarks, ESP32 and Kindle host frame comparisons and macOS window
replays passed. Linux X11 pointer injection is configured in CI and
was skipped locally. Physical touch drivers, device validation and live
accounts remain outside this round. See [feature parity](parity.md).

## Round fifteen · Discoverability and in-app BookOrbit setup · integrated

Baseline `71f00a4`. Integrated implementation `73cc11c`.
The [default simulator](simulator.md) opens offline and puts **BookOrbit**
on the toolbar and shelves. [In-app setup](bookorbit.md) accepts a server
and separate OPDS and KOReader sign-ins. You can download an EPUB and
compare progress without a feature flag, launch address or shell account.
On Web, **Library → BookOrbit** explains the same-origin requirement
and offers retry and sign-out. See the [parity tracker](parity.md).

| Owner | Scope | Acceptance check |
| --- | --- | --- |
| Reader Experience | Simulator window and input worker | Visible BookOrbit shortcut, actual native typing, no shortcuts while editing |
| Library | Simulator connected/preferences.rs | Remember or forget a validated server on one virtual card, never credentials |
| Networking | Simulator connected/catalog.rs and OPDS transport | Explicit accounts and a read-only catalog check, no ambient account fallback |
| KOReader Compatibility | Simulator connected/sync.rs and sync example | Separate sign-in check and guarded review with explicit session credentials |
| Hardware | Simulator sd.rs and ESP32 SD adapter | Discover BookOrbit from the virtual SD shelf, preserve offline and physical paths |
| Kindle | Simulator kindle.rs and Kindle filesystem | Visible shelf guidance for BookOrbit including the empty library |
| Dictionaries | Simulator connected/menu/field.rs | Reusable text editor, masked passwords and button-only fallback |
| Reading Statistics | Simulator session lifecycle tests | Opening settings, cancelling and resuming never invent turns or alter a saved position |
| Web | platforms/web | Discoverable browser setup and clear connection, privacy and retry states |
| Integration | Defaults, launcher, setup flow, replay, CI, cross-feature fixtures and docs | Fresh setup through import and progress review in a default build |

The desktop package includes networking by default. A window-only
build remains available. A saved address grants no access to shell
credentials. Changing servers signs out both services. A temporary
override leaves the previous address intact. The shared reader and
firmware keep their existing defaults.

**Integration checks passed.** The default and no-default-features
workspaces passed 369 and 256 tests respectively. The simulator passed
104 default and 31 window-only tests. Native macOS replays exercised
setup with two disposable accounts, download, review and offline restart.
The adapter checks included both frame verifiers and seven parity tests.
Web passed 76 Node tests, dictionary conformance and 126 Chromium runs
across two widths. Formatting, Clippy, architecture policy, portable
compilation, memory checks and the local transport suites passed.

**Limits.** Native replays inject keys. The X11 keyboard test is in
Linux CI and was not run on macOS. The standalone desktop reader uses
terminal commands for BookOrbit. Web exchanges progress through files.
Applying or pushing a position still requires a verified map, launch
settings and an explicit choice. Physical devices, live accounts and
automatic synchronization were outside this round.

## Round fourteen · Connected reading through BookOrbit · integrated

All nine sessions started at `e199094` from local `main` at `f211e19`.
The combined implementation landed at `7d91d7d`. Try the
[disposable BookOrbit demo](bookorbit.md). A networking build can now
browse and search OPDS, download an EPUB, open it offline and compare a
saved passage with BookOrbit from the simulator window. Web supports
same-origin browsing and import. See [feature parity](parity.md) for scope.

Paths below are relative to `platforms/desktop/examples/simulator/` unless
qualified. Integration owns the launcher, menu coordinator, search input,
replay, shared API, CI, cross-feature fixtures and documentation.

| Owner | Scope | Acceptance |
| --- | --- | --- |
| Reader Experience | window and connected/panel.rs | C and clickable Connect, readable menus at all four sizes |
| Library | connected/books.rs | Bounded discovery of unambiguous saved EPUBs after rename |
| Networking | connected/catalog.rs and desktop networking | Browse, search and import via a pinned OPDS endpoint with device limits |
| KOReader Compatibility | connected/sync.rs, desktop sync example and KOReader tools | Compare, guarded use, undo and push against local BookOrbit fixtures |
| Hardware | sd.rs and ESP32 SD adapter | Open the exact downloaded or reviewed file in portrait and landscape |
| Kindle | kindle.rs and Kindle adapter | Open exact path on PW5 and PW6, then return to shelf |
| Web | platforms/web | User-initiated same-origin BookOrbit catalog and offline import |
| Reading Statistics | desktop tests/connected_statistics.rs | No synthetic turn or reading interval from reviewing a save |
| Dictionaries | desktop tests/connected_dictionary.rs | Offline lookup survives a reviewed position and preserves that passage |

### Results and remaining checks

The four simulator profiles imported a different book from the one on the
starting shelf, turned a page, compared positions and restarted offline.
The SD and Kindle stores passed restore and immediate undo. Cancellation,
a stale remote record and a failed confirmation display left the original
save intact. Tests kept the catalog and sync credentials separate. Browser
tests covered import, sign-in, failure and preservation of existing books.

Real client mappings and live BookOrbit interoperability remain open.
A percentage alone cannot authorize a write. Sync is manual, and the
simulator uses the host network. Firmware networking, physical testing
and automatic background sync remain outside this milestone.

## Round thirteen · Interactive simulation and confidence · integrated

All nine sessions started at `bdb8e3d` from local `main` at `32d280f`.
The combined implementation landed at `f1fd2fa`. The [device simulator](simulator.md)
runs a sample or a local EPUB through the SD and Kindle filesystem
adapters. Use the window, replay a demo or run a script without a display.
The [parity tracker](parity.md) records which claims each check supports.

These assignments applied only during round thirteen. Simulator modules
are in `platforms/desktop/examples/simulator/`.

| Owner | Scope | Acceptance check |
| --- | --- | --- |
| Reader Experience | Simulator `window.rs` and `window/` | Native resizable window, keyboard and pointer input, bounded delivery, acknowledge displayed frames and cleanly exit. |
| Library | Simulator `card.rs` and `card/` | Isolate virtual Books and Sinopia folders. Provision a sample or import a local EPUB. Preserve existing files and state across restarts. |
| Hardware | Simulator `sd.rs`, `sd/` and ESP32 adapter tests | Drive real card sessions with 480 × 800 portrait and 800 × 480 landscape Mono1. Check failed presentation, bounded validation and restart. |
| Kindle | Simulator `kindle.rs`, `kindle/` and Kindle tests | Run the real filesystem library on both Paperwhite profiles. Exercise keys, presentation failure, restart and persistence. |
| Reading Statistics | Device history and statistics tests | Replay hidden time and failed presentation using controlled clocks. Catch incorrect counts after recovery. |
| Dictionaries | Desktop dictionary tests and core dictionary tests | Exercise repeated lookups and damaged entries under a memory budget. Independently check words and definitions. |
| Web | Web tests | Check a fixed portrait reading scenario against explicit source locations, saves and events. Demonstrate rejection of a wrong expected result. |
| KOReader Compatibility | KOReader tools and tests | Exercise transfer interruption and stale or ambiguous restores with offline fixtures for both services. Verify the displayed passage independently. |
| Networking | Desktop networking tests and networking module | Inject truncated or interrupted local downloads. Check recovery through device discovery and preservation of existing files. |
| Integration | Simulator entry point, scripts, shared expectations, docs, CI | Replay a fixed passage, reflow, repeated lookup, failed presentation and restart. Test deliberate errors and record results per host. |

### Results and remaining checks

The four profiles passed scripted restart, reflow, shelf marks and rejected
refresh checks. Native demos on macOS presented a turn, exited and reopened
with one turn and the expected source position. The replay detects a valid
but incorrect saved offset. A rejected turn used to change the position
used to count the next turn. The statistics fix preserves the last visible
position so a successful retry counts once.

The Linux X11 keyboard, pointer and pixel comparison is wired into CI
and awaits its first run. The portrait X4 Pro simulation uses the shared
SD reader and substitute three-button input. Board compatibility, sleep,
battery life, panel quality and live services remain unverified.

## Round twelve · Offline dictionaries · integrated

All nine sessions started at `bfd2e26` from local `main` at `070c524`.
The shared changes landed at `81e9ce2`. The combined work landed at
`17de721`. Readers can now choose a source, look up several words and
resume the same passage without a page turn. Try the [two sample
dictionaries](dictionaries.md#try-two-dictionaries) with *The Tide Clock*.

These assignments applied only during round twelve.

| Owner | Scope | Acceptance check |
| --- | --- | --- |
| Dictionaries | Core `dictionary/stardict.rs` and its submodules | Prefer exact headwords, then try bounded lowercase and apostrophe variants. Check Unicode expansion, storage errors and memory limits. |
| Reader Experience | Core `dictionary.rs` and desktop `tests/dictionary.rs` | Select returns from a definition to the selected word. Back closes. Show navigation hints and test repeated lookup on a small screen. |
| Networking | `crates/sinopia-device/src/` | Share a four-slot chooser across devices. Validate one set at a time in cancellable batches and recover from damaged files. |
| Reading Statistics | Desktop `progress.rs`, `progress/`, `window.rs` and `library/mod.rs` | Let D cycle sources in the overlay, show the choice and preserve automatic search. Check reading time, saves and event order. |
| Library | Desktop `examples/dictionary/` | Check a set, probe a word or install into an empty numbered device slot. Reject partial or conflicting targets without overwriting files. |
| KOReader Compatibility | `tools/dictionaries/` | Generate two small original offline dictionaries for The Tide Clock. Test reproducibility and safe output. |
| Hardware | `platforms/esp32/` | Exercise SD discovery, physical button mapping, cancellation and repeated lookup in simulation. Document deployment limits. |
| Kindle | `platforms/kindle/` | Verify slot choice, recovery and unchanged reading state on both Paperwhite simulators. |
| Web | `platforms/web/` | Switch, replace and remove tab-local dictionaries under a memory cap. Test cancellation and accessible controls at both browser widths. |
| Integration | Shared scenarios, CI and guides | Exercise the generated dictionaries through real hosts, test the combined tree and merge reviewed commits into local main. |

### Parity after round twelve

| Host | Behavior and evidence |
| --- | --- |
| [Desktop](dictionaries.md#desktop-configuration) | D cycles through up to eight configured sets and automatic search. The library test switched sources on a hit, miss and error. It counted seven seconds of reading outside the overlay, zero turns and no progress writes. |
| [Web](../platforms/web/README.md#look-up-words-in-local-dictionaries) | Add, replace, remove and switch up to four sources in the tab. The 64 MiB file budget includes a pending replacement. Chromium exercised keyboard controls and cancellation at both widths. |
| [Kindle](../platforms/kindle/README.md#look-up-words-offline) | Both Paperwhite profiles recovered from a bad slot. With two installed samples, each choice matched its single-source reference frame. |
| [Waveshare](../platforms/esp32/README.md#offline-dictionaries-on-microsd) | SD simulation exercised four-slot discovery through shared tools, cancellation between 64-record batches, repeated lookup and matching screen contents on return. Only one set stays open. |

The [installation check](../tests/conformance/dictionaries.test.mjs)
compared both sets byte for byte and verified that the desktop command
and WASM agree on `ÉCOLE` → `école` and `Reader’s` → `reader's`.
The [device test](../platforms/desktop/tests/device_parity.rs) compared
every displayed frame at matching geometry. With a 250,000-entry index
and an 8 KiB definition, tools used 28,189 additional host heap bytes
against a 48 KiB limit, excluding the open book, frame, stack and drivers.

**Validation.** The workspace passed 325 default and 244 headless tests.
The installer passed ten tests in each build. All 73 Web Node tests and
102 Chromium runs passed. Both Waveshare firmware variants built and fit
the app partition. The regular image left 29% free.

**Still open.** Measure cancellation latency, stack and heap on real
hardware. Desktop still validates uncached indexes synchronously, as
does the Kindle simulator. Web clears dictionary files on reload.
Support covers [uncompressed plain-text StarDict](dictionaries.md#files-and-limits).
Physical Kindle and X4 Pro bring-up remain separate.

## Round eleven · Tailscale access · integrated

All nine sessions started at `d6eb76d` from local `main` at `3ad917e`.
The integrated implementation and tests landed at `eb41906`. See the
[private shelf guide](tailscale.md) for setup and access limits.

A computer already on the tailnet can publish selected EPUBs and
the Web reader through [Tailscale Serve](https://tailscale.com/docs/features/tailscale-serve).
Another enrolled host can browse and download through OPDS, review KOSync
or BookOrbit progress, or stage validated books for an offline device.
The host owns enrollment, DNS, HTTPS and credentials.
Shared Rust and firmware have no new dependencies.

The following assignments applied only during round eleven. Python paths are
under `tools/tailnet/` and use only the standard library.

| Owner | Scope | Acceptance check |
| --- | --- | --- |
| Networking | Desktop `networking/mod.rs` and `networking/tailscale.rs`. Implement `Client::tailscale`. | Restrict each request to one MagicDNS HTTPS origin and check actual resolved destinations before connection. Retain TLS verification and deadlines. |
| KOReader | Desktop `examples/sync/` and `docs/sync.md`. Add `--tailscale` before the service name. | Run both service profiles through the restricted client. Reject bad origins before authentication and preserve reviewed writes and ordinary sync. |
| Library | `catalog.py` and its tests. Snapshot explicitly selected books and generate Web and OPDS catalogs. | Bound input, preserve EPUB bytes, use generated names, escape titles and exclude other files. |
| Reader Experience | `assets.py` and tests. Stage a complete Web build for the private reader. | Include only required assets, fail closed on missing or linked inputs, exercise a real build and avoid private files. |
| Dictionaries | `server.py` and tests. Provide a loopback-only read-only backend for Serve. | Require allowed host and exact published routes, handle concurrent assets, refuse traversal and keep request details out of logs. |
| Reading Statistics | `test_privacy.py`. Verify the published surface against real reader state. | Keep reading history, positions, credentials, dictionaries and unrelated books local. Test explicit selection, errors and cleanup. |
| Web | `platforms/web/`. Offer an accessible shared shelf from the same origin. | Explicit fetch, no redirects or credentials, bounded sizes, cancel, offline failure, resume and no phantom turns at both Chromium widths. |
| Hardware | `platforms/esp32/`. Exercise a staged download in the SD simulator. | Verify exact content, button-driven navigation and persistence after transfer. Exercise interruption and document the device boundary. |
| Kindle | `platforms/kindle/`. Exercise a staged download in both Paperwhite simulators. | Verify actual reopens, saved progress, offline reading and absence of credentials. Document safe transfer. |
| Integration | `share.py`, CLI wiring, shared contracts, cross-platform tests, guides and CI. | Test a disposable share through the real Web app and both desktop import modes, validate device handoffs, review and merge all nine branches. |

### Parity after round eleven

| Host | What works and what was checked |
| --- | --- |
| [Publisher](../tools/tailnet/README.md) | On a trusted host, stage the Web reader and up to 64 selected EPUBs behind a loopback server for Serve. Fixtures verified exact routes, excluded private files and cleanup after cancellation. |
| [Desktop](networking.md#tailscale-over-the-desktop-host) | `--tailscale-opds` and `--tailscale-device` pin one HTTPS origin. Injected resolver and connector tests rejected mixed address lists, external links and redirects off that origin. |
| [KOReader and BookOrbit](sync.md#review-over-tailscale) | The sync example accepts `--tailscale` before the service name. In-memory tests covered both profiles through authentication, pull, confirmation and an explicit push. Round ten's evidence requirements still apply. |
| [Web](../platforms/web/README.md#open-a-shared-book-over-tailscale) | **Library → Shared shelf** fetches a same-origin catalog on request. At both Chromium widths the real loopback shelf opened a selected book, saved it explicitly and resumed it offline in the loaded app. |
| [Kindle](../platforms/kindle/README.md) and [ESP32-S3](../platforms/esp32/README.md) | A computer stages the book and the reader works offline. PW5, PW6 and Waveshare SD simulations ignored partial copies and reopened a completed transfer after the publisher stopped. |

**Validation.** The [end-to-end check](../tools/tailnet/verify.py)
compared both ordinary loopback OPDS downloads byte for byte before
passing the device download to the simulators. Separate fixtures tested
the HTTPS-only policy. The combined workspace passed 306 default and
228 headless tests, 29 publisher tests, six restricted client tests,
21 networking and 23 sync example tests in each of two builds, 70 Web
Node tests and 90 Chromium runs. The architecture checks, formatting,
Clippy, portable builds, memory benchmarks and host frame checks passed.

**Still open.** Run the [authorized tailnet trial](networking.md#tailscale-over-the-desktop-host)
with real MagicDNS, certificate verification, access denial, reconnects
and direct and relayed paths. Live accounts and physical readers were
not exercised. Firmware and Kindle still rely on the transfer host.
Measure ordinary Wi-Fi and TLS on hardware before the separate
[native ESP32 trial](networking.md#native-esp32-s3-feasibility).

## Round ten · KOReader and BookOrbit progress sync · integrated

All nine sessions started at `46d5bac` from local `main` at `bf9148a`.
The [desktop command](sync.md) and device changes landed at `5ab7a59`.
The combined tree with Web landed at `bd2f312`. Users can compare one
saved EPUB position with a KOReader sync server or BookOrbit and choose
which passage to keep. Credentials and HTTP stay on the computer.

The following assignments applied only during round ten.
Example paths are under `platforms/desktop/examples/sync/`. The example
uses the existing host protocol dependency and the networking feature.

| Owner | Scope | Acceptance check |
| --- | --- | --- |
| KOReader | Standalone KOSync crate and guide. Load a bounded, explicitly client-verified passage map. | Check digest, BookId, exact normalized text and anchor uniqueness in both directions. Reject synthetic fixture files. |
| Networking | Example `transport.rs` and desktop `networking/`. Connect the protocol sender to the bounded HTTP client. | Pin one HTTPS origin or literal HTTP loopback, isolate credentials, refuse redirects and exercise both services offline. |
| Reader Experience | Example `review.rs`. Present the review and prompt for a decision and optional undo. | Show safe local and remote details, only offer applicable choices and default to keep on empty input. |
| Library | Example `local.rs`. Read a bounded EPUB and canonical save, compute the local snapshot and detect changes. | Reject missing or invalid anchors. Check file replacement and both desktop and FAT saves without touching shelf metadata. |
| Reading Statistics | Desktop `progress.rs` test hook and `progress/sync_tests.rs`. Verify a transferred position across a real reader restart. | Check history, idle and turn accounting before and after transfer and the next real turn. |
| Dictionaries | Shared device `shelf.rs` and `shelf/`. Add read-only **Sync info** at action index 7 before Back. | Show the selected BookId and saved chapter and byte, including missing or damaged saves. Preserve focus and avoid writes. |
| Hardware | `platforms/esp32/`. Exercise an offline position transfer and the Sync info screen on the SD host. | Verify button input, FAT saves, actual restart and exact passage with no added turns. Use `Actions::on_fat` for SD backup recovery and document safe card transfer. |
| Kindle | `platforms/kindle/`. Exercise offline transfer and Sync info on both simulated displays. | Verify selection, exact restart anchor, unchanged history and button-only exit. Document the state directory. |
| Web | `platforms/web/`. Import a reviewed position for the open EPUB alongside export. | Match filename and anchor, preview and confirm, cancel safely, preserve history and verify reload in Chromium. |
| Integration | Example `main.rs`, workspace manifests, cross-service tests, documentation and merges. | Recheck both snapshots, test keep, use, undo and push against local servers and run combined platform checks. |

### Parity after round ten

| Host | Workflow and verification |
| --- | --- |
| [Desktop](sync.md) | Close the reader. Review the existing save, keep both positions, restore locally with optional undo, or push once. Tests covered changed files and remote records during confirmation, HTTP 202 and missing evidence. |
| [Web](../platforms/web/README.md#review-a-koreader-or-bookorbit-position) | Download the position, review it on the host and import the resulting file. Check the passage before accepting. Undo lasts until navigation, book replacement or reload. |
| [Kindle](../platforms/kindle/README.md) | Review the simulator's state directory while it is closed. Both Paperwhite profiles showed **Sync info** and reopened the transferred passage without an extra turn. |
| [ESP32-S3](../platforms/esp32/README.md) | Review a mounted card with `--fat` while the device is off. **Sync info** honors FAT backup recovery. The Waveshare SD simulation preserved the exact interior byte, settings and history on restart. |

For both service fixtures, a narrow Chromium window exported chapter 1,
byte 0 of The Tide Clock. The command replaced that file after review.
The browser previewed “sea went missing” and reopened at chapter 0,
byte 54 after reload. The [command regressions](../platforms/desktop/tests/sync_review.py)
use only disposable loopback servers and simulated evidence.

**Validation.** The combined workspace passed 304 default and 227
headless tests. The sync example passed 19 tests and the networking
suite passed 20 in each of two builds. The standalone protocol passed
41 tests, plus six Python compatibility checks and four command tests.
Web passed 65 Node tests and 72 Chromium runs across two widths.
Formatting, Clippy, portable builds, memory budgets and host frame
comparisons passed. Waveshare release images fit the 3 MiB partition
with 29% free normally and 32% with frame dumping.

**Still open.** Capture and check real KOReader XPointers in both
directions at two layouts, then verify a disposable account on each
service. No captured maps ship with Sinopia. A manually attested map
is required for changes. Unknown pointers and percentages alone remain
read-only. No physical panel, X4 Pro transfer, live service, background
sync or device networking was exercised. Reading history remains local.

## Round nine · reading statistics · integrated

All nine sessions started at `99efdc1` from local `main` at `41f4fa4`.
The integrated implementation and tests are at `1c5e229`. Readers can
compare the current session with the book's average and review saved
activity across books on the same host. A rename or duplicate copy
shares the existing book ID. Each session counts once, even after
multiple saves.

| Owner | Scope for this round | Acceptance check |
| --- | --- | --- |
| Reading Statistics | `sinopia-statistics/src/overview_scan.rs` and tests. Stream desktop checkpoints across books. | Bound each advance by directory entries, skip damaged records, never write and avoid loading complete histories. |
| Reader Experience | Desktop `progress.rs` and `progress/`. Show the current session and average session time alongside existing book and week details. | Preserve S and Escape, handle large numbers and verify idle, visibility and reflow accounting. |
| Library | Desktop `library/` and `window.rs`. Open saved reading totals from the folder with S. | Show totals and the last week, poll in batches, cancel and preserve selection, filters and search. |
| Web | `platforms/web/`. Offer book, session and saved cross-book statistics through WASM and accessible controls. | Keep the 64-session history limit per book. Check local dates, multiple books, storage errors, reload and both screen widths. |
| Dictionaries | Device `lib.rs`, `menu.rs` and `history.rs`. Add a session view to the reading tools statistics screen. | Test with real dictionary and statistics transitions. Exclude covered time and retain existing controls and saves. |
| Networking | Device `overview.rs` and its submodules. Implement a bounded offline scan of local FAT statistics. | Count each saved book once with backup recovery, skip corrupt records, support cancellation and never write. |
| Hardware | `platforms/esp32/`. Exercise the All books shelf action on the SD host. | Check simulated button input, cancellation, restart, two books, saved positions and firmware budgets. |
| Kindle | `platforms/kindle/`. Exercise All books on the filesystem simulator. | Verify PW5 and PW6, distinct books, persistence, hidden time and no reader events from the shelf. |
| KOReader | Standalone KOSync tests and guide. Verify statistics isolation during reviewed restores and undo. | Test both services offline, including stale actions, changed anchors and a real turn. |
| Integration | Shared identity and statistics exports, portable overview, device shelf actions, cross-host tests, guides and merges. | Compare totals across hosts and test bounded memory, cancellation and combined builds. |

### Parity after round nine

| Host | Reading statistics and limits |
| --- | --- |
| [Desktop](../README.md#reading-statistics) | **S** while reading opens book totals and the last week. Down shows the session. In a folder, **S** scans saved history across all folders in batches of 16 entries. Escape cancels and restores the filtered shelf. |
| [Web](../platforms/web/README.md) | **This book**, **Session** and **All books** share one panel. The browser retains up to 64 sessions per book, including history for removed shelf copies. Each task examines up to 16 keys and decodes at most one history. |
| [Kindle](../platforms/kindle/README.md#shelf-actions) and [ESP32-S3 reader](../platforms/esp32/README.md#reading-tools) | Down in Statistics opens the session. Up restores book totals. Choose **All books** from shelf actions. Select continues the scan by up to 16 directory entries. Device totals are undated. |

The [shared overview](../crates/sinopia-statistics/HANDOFF.md#saved-activity-across-books)
counts saved books, sessions, turns, active time and average session
duration. Desktop and Web show local dates when available. Unsaved
activity is excluded from All books. Each scan observes records as it
visits them. History stays local to its host.

The [cross-format test](../platforms/desktop/tests/statistics.rs) matched
32 books and 64 sessions across desktop and device storage. The two
scanners together peaked at 4,902 bytes of Rust heap for this fixture,
excluding writes, stack, OS buffers and rendering. The [device trace](../platforms/desktop/tests/device_parity.rs)
checked that navigating between statistics screens hides the reading
page once and returns to the same passage with exactly one turn.
Reviewed KOSync and BookOrbit restores and undo left statistics unchanged.

Local checks passed for 296 default workspace tests,
220 headless tests, 63 Web tests and 60
Chromium runs across two widths and three repetitions. Formatting,
Clippy, memory benchmarks, portable builds, both host frame verifiers,
40 networking cases and 33 standalone
KOSync tests passed. Both ESP32-S3 release images fit the 3 MiB partition
with 29% free in the standard build and 32% in the frame-dump build.

Kindle verification used PW5 and PW6 simulation. X4 Pro coverage remains
host rendering. Physical devices, live services and the Linux native
window check were outside this macOS run.

## Round eight · library exploration and management · integrated

All nine sessions started at `dc6d956` from local `main` at `f3e0e1f`.
The integrated implementation and regression tests are at `9f49828`.
Readers can find a book, favourite it, mark it finished and find it
again after restarting. Both marks are independent, local and reversible.
Neither edits the book, moves its anchor, clears settings or records a turn.

| Owner | Scope for this round | Acceptance check |
| --- | --- | --- |
| Reader Experience | Desktop `library/` and `window.rs`. Add search, finished state and filters alongside existing favourites and sorting. | Cover keyboard focus, rescans, old favourites, copies and saved state. |
| Library | Storage `library/marks.rs`. Harden bounded per-book favourite and finished records for filesystem devices. | Test interrupted writes, invalid state, copies and failure isolation. |
| Dictionaries | Storage `library/search.rs`. Supply the shared Unicode word matcher for Desktop, Web and OPDS. | Match all query words across fields without allocating in portable builds. |
| Reading Statistics | Device `history.rs` and `shelf/details.rs`. Read saved totals from the shelf. | No session, timer or write. Handle missing, damaged and large counts. |
| Networking | Desktop networking, OPDS example, networking tests and guide. Filter the current catalog page locally. | Keep stable acquisition targets, pagination, cancellation and empty results. |
| KOReader | Standalone KOSync tests and guide. Follow reviewed positions through library changes. | Check rename, duplicate and replacement identity offline for both services. |
| Hardware | Waveshare SD library, inputs, tests and guide in `platforms/esp32/`. | Open actions with the tools chord, persist both marks and preserve reader gestures. |
| Kindle | Filesystem adapter, simulator, tests and guide in `platforms/kindle/`. | Open shelf actions with Menu, restore marks after restart and preserve recents on both profiles. |
| Web | `platforms/web/`. Search, filter, sort and persist marks for saved books. | Accessible controls, old records, restart, storage errors and both browser sizes. |
| Integration | Shared exports, device `shelf.rs`, storage shelf cursor, cross-host tests, root docs and merges. | Bound exploration to five new file slots per step. Check both devices, portable builds and combined suites. |

### Parity after round eight

| Surface | How to explore and manage books |
| --- | --- |
| [Desktop](../README.md#desktop-controls) | Press **/** to search titles, authors and filenames. **F** and **X** toggle Favourite and Finished. Combine the **V** and **C** filters with search or change the sort with Tab. |
| [Web](../platforms/web/README.md#find-and-manage-saved-books) | Search saved metadata, sort by recent use, title or filename and filter by favourite, finished or unfinished. Removing a saved file preserves marks and progress for a later re-add. |
| [Kindle](../platforms/kindle/README.md#shelf-actions) and [Waveshare](../platforms/esp32/README.md#read-from-microsd) | Press Menu or hold Up + Down on the shelf. Toggle marks, inspect saved totals or find the next favourite, finished or unfinished book. Continue checks up to five more files. Back cancels without losing the original selection. |
| [OPDS](networking.md#filter-the-current-page) and [reviewed sync](../tools/koreader/kosync/HANDOFF.md#reviews-after-library-changes) | Filter a loaded page locally with **f**. Visible numbers stay stable and hidden choices cannot download. KOSync and BookOrbit fixtures checked rename, duplicate, repackaging, replacement and stale undo. |

The [shared trace](../platforms/desktop/tests/device_parity.rs) checked
that both devices returned to the same rendered passage after marking
a book and viewing totals. The 20-file search fixture with one readable
EPUB peaked at 56,330 host heap bytes against a 128 KiB regression limit.
This excludes fixtures, the framebuffer, stack, OS buffers and a live
reader. See [library discovery and marks](architecture.md#library-discovery-and-marks)
for directory traversal and storage limits.

Local checks passed for 265 default and 204 headless workspace tests,
40 networking cases across two configurations, 31 standalone KOSync
tests, 59 Web tests and 54 Chromium runs across two widths and three
repetitions. Formatting, Clippy, memory benchmarks, the portable target
and both host frame verifiers passed. Both Waveshare release images fit
the 3 MiB partition with 30% free in the standard build and 32% in the
frame-dump build.

Physical hardware, live sync and the Linux native window smoke test
remain outside this macOS run. The Kindle checks use PW5 and PW6
simulation. X4 Pro checks cover host rendering. Marks do not sync
between devices. Collections remain future work.

## Round seven · fonts and customization · integrated

All nine sessions started at `12b340f` from local `main` at `0d208bd`.
The integrated implementation and regression tests are at `e3eadfc`.
Desktop, Web, the Kindle filesystem simulator and the ESP32-S3 reader offer
Liberation Serif (default), Liberation Sans, size, margins and line
spacing. Desktop also accepts local font files. Existing size records
and older desktop and Web preferences remain readable.

| Owner | Assigned files and deliverable | Acceptance check |
| --- | --- | --- |
| Reader Experience | Desktop `typography.rs` and its tests. Offer both bundled fonts in Aa and retain custom files. | Persist stable face names globally and per book. Honor explicit CLI choices and old preferences. |
| Library | `sinopia-device/src/typography/records.rs`. Share bounded per-book settings records across filesystem hosts. | Recover from interrupted saves, unknown faces and legacy size records. Protect unrelated state. |
| Hardware | `platforms/esp32/`. Map full Aa to three buttons and restore SD settings. | Keep the middle tap and hold. Check size limits, repeated gestures, panel failure, reboot and both release builds. |
| Kindle | `platforms/kindle/`. Use full Aa in filesystem mode and persist after display. | Simulate both profiles, restart and failed refresh. Keep the portable adapter independent. |
| Web | `platforms/web/`. Add accessible face and margin choices to reading settings and WASM layout. | Check both formats, old settings, storage failures, reflow, restart and narrow and wide Chromium. |
| Reading Statistics | Desktop `progress/` and `progress.rs`. Exercise actual Aa transitions against session accounting. | Keep the anchor and turn count on apply, cancellation and invalid drafts. Exclude time in menus. |
| Dictionaries | Core dictionary overlay and tests. Adapt definition text to the applied reading size. | Bound the panel, preserve scrolling and selection and verify both faces on small and large screens. |
| Networking | Desktop networking module, networking tests and guide. Extend device staging to check both bundled faces. | Check first-page ink for both within bounded resources. Preserve ordinary imports, cancellation and cleanup. |
| KOReader | Standalone KOSync tests and guide. Exercise reviewed anchors across font, margin and line gap changes. | Check both services offline, including stale undo and valid restore. |
| Integration | Font assets, core controls and metrics, device catalog, CLI, cross-host tests, docs and merges. | Verify matched pages, constrained memory, portable builds and combined suites. |

### Parity after round seven

| Surface | Verified behavior |
| --- | --- |
| [Desktop](../README.md#desktop-controls) and [Web](../platforms/web/README.md#customize-the-page) | Both fonts matched byte for byte on two EPUB pages using the X4 Pro, ESP32-S3 reader, PW5 and PW6 display profiles. Chromium exercised keyboard controls, reload and per-book overrides. |
| [Kindle](../platforms/kindle/README.md#try-the-directory-library) and [ESP32-S3 reader](../platforms/esp32/README.md) | On both hosts we changed all four fields, cancelled a later draft and reopened the same Sans page with one saved turn. PW5 and PW6 also matched desktop after a fresh process launch. |
| [Shared typography](architecture.md#shared-filesystem-reading-tools) | Per-book records supplement the legacy size. A failed display update does not publish a draft. Unusable layouts fall back to the primary face. Both short and long chapter benchmarks peaked at 173.8 KiB of host heap against a 224 KiB limit, excluding static fonts and stack. |
| [Device import](networking.md#stage-an-epub-for-kindle-or-the-esp32-s3-reader) and [reviewed sync](../tools/koreader/kosync/HANDOFF.md) | Device staging checked first-page ink in both faces. Synthetic KOSync and BookOrbit reviews kept the exact source passage across reflow and rejected stale undo. |

Run `cargo test --locked -p sinopia --test device_parity` for the
[shared trace](../platforms/desktop/tests/device_parity.rs). Local checks
passed for 236 default and 182 headless workspace tests, 54 Web tests,
14 Chromium cases repeated three times, 18 loopback networking tests in
each of two builds and 28 standalone KOSync tests. Formatting, Clippy,
portable builds, memory budgets and host reference comparisons passed.

**Packaging changed for the Waveshare ESP32-S3-ePaper-3.97.** The SDK's
default app partition is too small. Use the [offline packaging check](../platforms/esp32/firmware/package_waveshare.py)
and the [3 MiB development partition](../platforms/esp32/firmware/waveshare.csv).
The integrated normal and calibration images were 2,204,304 and 2,125,152
bytes. Both fit. No board was flashed.

Next, measure physical display quality, stack, flash layout and button
latency before deployment. Test real sync clients separately. User-supplied
font files remain desktop-only. The flash diagnostic and portable Kindle
adapter retain size-only controls. The Linux desktop window restart check
was outside this macOS run. Use [AGENTS.md](../AGENTS.md) for future assignments.

<a name="round-six--kindle-and-waveshare--integrated"></a>

## Round six · Kindle and ESP32-S3 reader · integrated

All nine sessions started at `a3e6cf2` and are integrated at `6f2a69d`.
The shared baseline included the ESP32-S3 reader restart trace. Integration also
included the new Kindle process restart check and browser test server.

To replay the [shared scenario](../platforms/desktop/tests/device_parity.rs)
run `cargo test --locked -p sinopia --test device_parity`. On each filesystem
host, open the same EPUB, turn once, inspect statistics, look up a visible
word, return to that passage, adjust size and restart. Only the turn
advances progress. Keep modal time out of reading time, and keep books
readable when statistics or dictionary files are missing or damaged.

| Owner | Round-six scope | Acceptance check |
| --- | --- | --- |
| Reader Experience | Shared reading tools and statistics panel in `sinopia-device/src/menu.rs`. | Navigate and dismiss with three buttons. Check both Mono1 orientations and Paperwhite profiles. |
| Reading Statistics | Per-book accounting and durable checkpoints in `sinopia-device/src/history.rs`. | Replay turns, idle and hidden intervals and restart without double counting. Handle missing clocks and write failures. |
| Dictionaries | Bounded file-backed StarDict service in `sinopia-device/src/lexicon.rs`. | Validate in cancellable batches, retry safely and read only the selected definition. |
| Library | Recent-first browsing in the storage shelf for Kindle. | Preserve five-file windows and all books across renames, duplicate files, stale records and rescans. |
| Kindle | Connect the shelf, reader and shared tools in the filesystem simulator. | Check frame acknowledgement, summary, lookup, return, restart and the portable build. |
| Hardware | Give the existing ESP32-S3 reader button loop access to the same tools. | Preserve Aa and shelf shortcuts. Check input, cancellation, SD recovery, one framebuffer and both firmware builds. |
| Web | Export the current EPUB passage as a device-compatible progress file. | Check exact anchor after reflow, filename, explicit download and no automatic writes. |
| Networking | Optional desktop OPDS import checks for device-bound EPUBs. | Use local fixtures. Reject incompatible books before publication while preserving regular imports. |
| KOReader | Test reviewed restore and undo against the Kindle and ESP32-S3 reader filesystem hosts. | Reopen the actual saved passage on each host and reject intervening turns. Use synthetic evidence only. |
| Integration | Shared tools controller, manifests, CLI, recent shelf adoption and cross-host verification. | Repeat the same trace on both adapters, enforce resource limits, run CI equivalents and merge reviewed commits locally. |

### Parity after round six

| Surface | Verified flow | Next check |
| --- | --- | --- |
| [Shared tools](architecture.md#shared-filesystem-reading-tools) | Both hosts displayed the expected StarDict definition, returned to the same page, recorded one session and one turn, and reopened the enlarged page at the saved anchor. | Measure dictionary validation latency and memory on hardware. Both hosts used undated totals and size-only Aa in round six. |
| [Kindle simulator](../platforms/kindle/README.md#try-the-directory-library) | Up opens tools. The shelf promotes up to four recent books by identity. PW5 and PW6 reopened the renamed book in a fresh process with the same anchor and pixels. | Verify physical input, display and suspend. Allow cancellation while the simulator validates a large dictionary. |
| [ESP32-S3 reader](../platforms/esp32/README.md#reading-tools) | Hold Up and Down together for 0.8 s. Button traces cover staggered releases, cancellation, display failure and SD restart. Both firmware configurations compiled. | Measure button response, SD latency, power loss recovery and panel refresh on the board. |
| [Web](../platforms/web/README.md) and [Desktop](networking.md#stage-an-epub-for-kindle-or-the-esp32-s3-reader) | Download the exact EPUB position from Aa. Stage a device-bound book with `--opds-device` and open it offline. | Transfer is manual. Check larger catalogs and the full range of device layouts. |
| [KOReader and BookOrbit](../tools/koreader/kosync/HANDOFF.md#kindle-and-esp32-s3-reader-filesystem-parity) | Both adapters reopened a reviewed passage after reflow, accepted valid undo and rejected stale undo after a turn. | Verify passage mapping with real clients before enabling live writes. |

Local checks passed for 212 default and 164 headless workspace tests,
51 Web tests, 12 Chromium cases repeated three times, 17 loopback
networking tests in each of two builds and 27 standalone KOSync tests.
Formatting, Clippy, the portable target, memory benchmarks and host frame
comparisons passed. The 250,000-entry lookup fixture used about 28 KiB
of additional host heap. See the [measurement scope](architecture.md#shared-filesystem-reading-tools).
Hardware, live services and the Linux desktop window restart check were
outside this local run.

The first three modules live under `crates/sinopia-device/`. Integration
owns its `lib.rs`, workspace manifests and cross-host tests. Keep future
assignments explicit for these modules and follow [AGENTS.md](../AGENTS.md).

## Round five · close the offline feature gaps · integrated

All nine sessions started at `82dc0b7` and are integrated at `6061dd2`.
The browser restart tests that landed during the round are included.
Use the bundled
EPUB to open, turn, change size, return to the shelf, restart and reopen
at the same passage. Compare the source anchor across layouts. A menu
must never count as a page turn. Keep progress independent of optional
storage, network access and dictionary loading.

| Owner | Deliverable | Acceptance check |
| --- | --- | --- |
| Library | Opt-in IndexedDB book storage and bounded recent ordering for Web. | Reopen bytes offline, deduplicate by book identity, remove, handle failed writes and cap storage. |
| Web | Accessible browser library for adding, reopening and forgetting books. | Use the Library adapter, keyboard navigation and clear empty, disabled and failure states. |
| Reader Experience | Remember Web typography and theme, with per-book overrides. | Respect defaults, reset overrides, preserve the anchor and tolerate bad records or denied storage. |
| Reading Statistics | Bring portable session accounting and a per-book summary to Web. | Count real turns once, exclude hidden and modal time, preserve checkpoints across restart and tolerate storage errors. |
| Dictionaries | Local StarDict import and lookup on the visible Web page. | Use bounded cancellable validation, keep files local, handle Unicode and missing results and preserve the passage. |
| Hardware | Resume a renamed SD book by identity and mark resumable books in the ESP32-S3 reader library. | Avoid path trust, retain old saves and five-file windows, test replacement, failed refresh and both firmware builds. |
| Kindle | Give the simulator a file-backed library and durable progress and type size. | Drive two books with directional input, restart after a rename and compare the resumed frame. Keep the base adapter portable. |
| Networking | Bring OPDS browsing, search and import into the feature-enabled desktop command. | Use the existing bounded transport and loopback fixtures. Verify a downloaded book opens offline. |
| KOReader | Apply and undo a reviewed remote passage through the shared progress store. | Test restart, local changes, invalid anchors, rejected evidence and failed writes using offline fixtures. |
| Integration | Wire Web features, CLI dispatch and workspace dependencies. | Exercise combined flows, compare host frames and run the workspace, WASM, constrained heap and firmware checks. |

### Parity after round five

| Surface | Verified flow | Remaining gap |
| --- | --- | --- |
| [Desktop](../README.md#read-on-desktop) | Local reading, history, lookup and optional terminal OPDS import followed by offline rendering. | Catalog browsing inside the reader window and live sync. |
| [Web](../README.md#read-in-the-browser) | Opt-in recent shelf, per-book settings, local dictionary and seven-day statistics. Chromium reopened the same passage and frame after reload. | Reopening the site still requires its assets. Dictionary files must be selected again in a new tab. |
| [Kindle simulator](../platforms/kindle/README.md) | Five-file shelf, two-book restart and rename with durable size and position. | Recent ordering, statistics, lookup and physical display and input. |
| [ESP32-S3 reader](../platforms/esp32/README.md) | Button-driven shelf, resume indicators, saved size and rename recovery even when another book occupies the old name. | Measure actual SD scan latency, memory, buttons and panel behavior. Add statistics and lookup within those budgets. |
| X4 Pro | Desktop and ESP32 host frame comparison at 480 × 800 in Mono1. | Confirm the board and panel, then run the offline flow on the device. |

The integrated suite passed 164 default and 116 headless workspace tests,
50 Web tests, and ten Chromium cases across two viewport sizes, repeated
three times. Both ESP32-S3 reader firmware configurations compiled. The Linux
native desktop restart job remains a separate CI check.

The [KOReader prototype](../tools/koreader/kosync/HANDOFF.md) exercised
reviewed restore and undo with simulated evidence and local files. Check
the actual passage with a real client before considering live writes.
The temporary Web module assignments have ended. Use the standing
[ownership table](../AGENTS.md) for further changes.

## Round four · shared reader and platform parity · integrated

All nine workstreams started at `568db99` and are integrated at `987c96c`.
The [reader layer](../crates/sinopia-reader/src/lib.rs) translates successful
operations into presentation requests, persistence decisions and ordered
events. Hosts choose limits, input devices and when to resume pending work.
Work quotas count units and do not guarantee wall-clock latency.

### Assignments and acceptance

| Owner | Scope | Acceptance check |
| --- | --- | --- |
| Reader Experience | Adopt shared session and visibility policy in desktop `progress.rs`. | Opening, overlay, occlusion, reflow and turn emit the right events once. Preserve anchors and headless isolation. |
| Library | Extract portable paged selection and navigation from desktop into the storage library. | Reuse in the desktop catalog. Handle changing lengths, empty filters and a large virtual library without allocating one row per item for navigation. |
| Reading Statistics | Bound seven-day aggregation and share the conversion of session events. | Replay many sessions, midnight, undated time and corrections. Compare totals with existing history and preserve old records. |
| Dictionaries | Support resumable StarDict index validation with bounded batches. | Check cancellation, malformed entries at a boundary, identical lookup results and memory bounds. |
| KOReader Compatibility | Extract portable sync review decisions behind the optional sync feature. | Reuse in the host prototype. Preserve stale, ambiguous and unverified review gates and explicit push. |
| Networking | Extract portable OPDS query and search policy behind the optional OPDS feature. | Exercise bounds and encoding without HTTP. Reuse in desktop and preserve origin and credential rules. |
| Hardware | Use shared limits, refresh and persistence decisions on the ESP32-S3 reader. | Preserve physical button mappings, skip no-op refreshes and save after successful display. Test SD recovery and both firmware builds. |
| Web | Adopt shared navigation and bounded indexing in WASM. | Keep chapter jumps, restoration, responsive reflow, text accessibility and browser tests. Distinguish jumps from turns and cancel stale indexing. |
| Kindle | Build a host-testable adapter for Paperwhite profiles with replaceable display and input. | Render a fixture, turn, adjust size, resume and exit. Compare with desktop. Document real-device prerequisites separately. |
| Integration | Own reader contracts, budgets, CLI and cross-adapter regression tests. | Check two Mono1 orientations, shared action traces, constrained heap, bare metal, WASM, desktop and firmware builds. |

### What passed and what remains

Desktop, Web, the ESP32-S3 reader and the [Kindle simulator](../platforms/kindle/README.md)
share the [reading decisions](architecture.md#what-runs-today). Desktop has
the most complete interface. Shared policy alone does not put the library,
statistics, dictionary or sync screens on every platform.

- The integrated workspace passed 164 tests with default features and 116
  without them. Both reader service features compiled for bare metal.
  Offline protocol and loopback tests covered the KOSync and OPDS paths.
- All 14 Web tests passed with real WASM. The browser harness simulates
  the DOM and timers. Check accessibility and resize behavior in a live
  browser before release.
- Both Paperwhite profiles matched desktop exports on open, turn, size
  change and resume in Gray8 and Mono1. All four ESP32 host reference
  frames matched. Both ESP32-S3 reader firmware configurations compiled.
- The [memory benchmark](architecture.md#memory-regression-checks) measured
  174 KiB peak live Rust heap for turn, menu and reflow with both 64 KiB
  and 4 MiB chapters. Verify stack, heap fragmentation, display latency
  and SD recovery on physical hardware before setting device budgets.

**Next parity check.** Repeat the offline milestone on each adapter. Track
the same source passage after reflow and restart, saves after successful
display, and elapsed time spent outside menus. Start with a shared book
fixture and a simulated host wherever physical I/O is unavailable. Keep
real-client sync verification and device rollout separate.

The temporary split of desktop progress ownership has ended. Kindle now
uses the root workspace and lockfile. See [AGENTS.md](../AGENTS.md) for
standing assignments.

## Round three · integrated

All seven workstreams started at `7f8c1e7` and are integrated at `450edc0`.
Try `cargo run --locked -- --book-settings examples` for per-book
typography. In the library, **F** toggles a favourite and **V** filters
the list. While reading, **S** shows the last seven days and **D** looks
up a word. See [desktop controls](../README.md#desktop-controls) for setup.

| Session | Deliverable | Acceptance check |
| --- | --- | --- |
| Reader Experience | Opt-in desktop per-book typography keyed by BookId, with global defaults. | Apply different settings to two books, restart and rename one. Preserve anchors, CLI precedence, missing-font fallback and headless output. |
| Library | Persistent favourites and a favourites-only filter in the desktop library. | Toggle with F and filter with V. Verify focus, ordering, rescan, restart, rename, empty results and recovery after a write failure. |
| KOReader Compatibility | Compute whole-book progress from normalized EPUB text for a local position in the offline KOSync tooling. | Check unequal chapters, Unicode, boundaries, empty content and out-of-range positions. Demonstrate it in a review and keep unverified restores disabled. |
| Reading Statistics | Show a dated seven-day reading summary for the current book alongside all-time totals. | Verify day boundaries, missing dates, no double counting after restart and legibility in both Mono1 orientations. |
| Dictionaries | Search several local StarDict dictionaries in configured order with a bounded fallback chain. | Keep the single-file setting working. Test priority, a miss, a damaged first dictionary, a hit in the second and dismissal without a turn or time charge. |
| Networking | Add OPDS catalog search to the desktop example using advertised search links. | Exercise encoded queries, paginated results, import, unsupported feeds and origin restrictions on a local server. |
| Hardware | Remember type size separately per book on the ESP32-S3 reader's microSD card, using the old global size as a fallback. | Switch books, reboot, rename a file and recover from missing or damaged settings. Preserve progress and the bounded directory window. Build both ESP32-S3 reader configurations. |

### Integration results

- The [desktop restart test](../platforms/desktop/src/reading_flow.rs)
  verifies two book layouts, a renamed EPUB, exact resumed pixels, session
  counts and explicit page selection in both Mono1 orientations.
- [OPDS search](networking.md) and [KOSync progress](../tools/koreader/kosync/HANDOFF.md)
  passed local fixture tests. The whole-book calculation counts normalized
  Unicode scalar values. Live service and real-client passage checks remain open.
- Both [ESP32-S3 reader firmware builds](../platforms/esp32/README.md) passed.
  The host benchmark used 50.3 KiB for a five-file window over 1,000 EPUBs.
  Check per-book size and resume on a physical card and panel before rollout.
- The temporary dictionary assignment for `progress.rs` ended with this
  round. [AGENTS.md](../AGENTS.md) defines ownership for subsequent work.

## Round two · integrated

The desktop library now opens books with shared typography, per-book
statistics and offline dictionary lookup. See the [desktop controls](../README.md#desktop-controls).
The ESP32-S3 reader uses the same list renderer and a five-file directory window.
Both firmware builds passed. Verification on a physical board remains open.

The [OPDS importer](networking.md) runs as an opt-in desktop example.
The [KOSync prototype](../tools/koreader/kosync/HANDOFF.md) has been
tested with the desktop transport against a local BookOrbit fixture.
The interactive reader still keeps progress local. Real-client passage
validation, live interoperability and the tailnet trial remain open.

Round two started at `fe3f502`. Round one delivered the desktop Aa
menu and reflow, a [paged catalog](../crates/sinopia-storage/src/library/mod.rs),
[session accounting](../crates/sinopia-statistics/HANDOFF.md) and an
[offline KOReader probe](../tools/koreader/VALIDATION.md). The ESP32-S3 reader now
has button navigation, microSD EPUB streaming, per-book resume and saved
type size in the [adapter](../platforms/esp32/README.md). Hardware
validation is tracked separately from simulator and host tests.

### Assignments and acceptance tests

| Owner | Round two deliverable | Demonstration before merge |
| --- | --- | --- |
| **A · Reader Experience** | Persist desktop typeface, size, margins and line spacing. Extend Aa and the reusable controls in `sinopia-core`. Preserve the current control API and labels on the ESP32-S3 reader. | Apply and cancel changes, restart, and remove the selected font. The same passage stays visible, with the bundled font as fallback. CLI overrides and headless exports remain predictable. |
| **B · Library** | Open a directory in an interactive desktop library. Use incremental scans, paged navigation, title/author ordering and Continue Reading. Open a book and return to the focused row in the same window. | Open two books, rename one, restart, then reopen the most recent book at its passage. A missing directory or broken book leaves the list usable. |
| **C · KOReader Compatibility** | Validate a real client if available. Implement KOSync request and response handling, file matching, pull-before-push and explicit conflict decisions with a local test server or fake transport. | Exercise both directions, stale and ambiguous positions, offline retry and rejected credentials. Distinguish captured client evidence from synthetic fixtures. Keep writes to real servers disabled. |
| **D · Reading Statistics** | Connect desktop reading events to the statistics store and a per-book summary showing sessions, turns, active time, today and undated time. | Time one reading session across menus, reflow, suspend and close. Restart and verify no double count. A storage error must leave page turns usable. |
| **E · Dictionaries** | Add button-driven word selection, bounded offline lookup in an uncompressed StarDict subset and a dismissible definition view. Use a tiny generated dictionary in tests. | Select a word with punctuation or combining marks. Test missing and damaged entries. Closing the definition restores the passage without a turn or progress write. |
| **F · Networking** | Provide a desktop HTTP(S) adapter, BookOrbit OPDS navigation and validated EPUB downloads. Document host Tailscale access and the feasibility of native ESP32 support. | Use local fixtures to browse two catalog pages, import one book byte-for-byte and interrupt another download. No partial book should appear. Test timeout, access denial and unavailable routes. |
| **Hardware · X4 Pro support** | Continue work on the ESP32-S3 reader's microSD library and physical buttons. Keep scanning and page memory bounded on large cards. | Browse, open, turn, return and resume with buttons. Measure memory, handle missing media and distinguish simulated results from physical checks. |

### Parallel development and handoffs

Use [AGENTS.md](../AGENTS.md) for branch names, ownership of shared files
and the handoff checklist. All specialists start each round in
separate worktrees at the same integrated commit. The orchestrator reviews
and tests completed branches as they arrive. Independent changes can land
while work on other features continues.

For the offline milestone, test directory and single-file startup,
browser and headless output, and ESP32-S3 reader behavior together. For sync,
exchange method, URL, headers, bounded request body and response status,
headers and bytes at the transport boundary. Use a fake sender until the
local service is ready.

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
3. Follow up with collections and an in-reader typography scope selector.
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

| Once hardware provides | Replay on the ESP32-S3 reader |
| --- | --- |
| Display and buttons | Navigate Aa, a sample list and a definition without touch. Check clipping, refresh count and button latency. |
| SD and sleep/wake | Repeat the offline milestone across sleep and reboot, then try missing media, a missing font and interrupted writes. |
| Wi-Fi and HTTPS | Download, sync, disconnect and resume reading. Compare with the offline memory and power baseline. |

Move to the daily-use X4 Pro after the
[board and recovery checks](architecture.md#next-hardware-tests).
