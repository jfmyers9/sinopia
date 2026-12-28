# Combined X4 Pro trial

**Installed.** The `x4-tailnet` build at `2e0e29f` combines rounds 31
through 35, the reading footer from PR #19 and the Home fix. The checks use the owner's
private BookOrbit server. Direct HTTPS and generic KOSync need separate
endpoints and should be tracked separately.

## Physical results

### Corrected build · `2e0e29f`

The 3,205,984-byte app has SHA-256
`b1349159813e693ece04bedc8465bbe90946e392aca09882c3999851a6e8ab80`.
The original trial slot matched before replacement. A fresh settings
backup verified against flash. After installation the full updated slot
matched, and settings, bootloader, partition table and selector were
unchanged. With USB connected the reader reached ready in 2,565 ms,
including a 2,068 ms full refresh. The card mounted and the hardware
clock, touchscreen and frontlight were available.

**Home passed.** The owner returned Home from the affected book,
switched books and repeated the check on the original. Home worked each
time. The monitor recorded no overflow or restart during these checks.
The lowest reported unused reader stack through the turn test was 9,692 bytes.

**Eight turns passed.** The log recorded eight consecutive turns (steps
17–24). Seven partial refreshes took 1,034–1,044 ms, with a median of
1,038 ms. The sixth turn used a full refresh of 2,061 ms. The median
whole step for partial turns was 1,517 ms and the full step took 2,526 ms.
The owner reported clear pages and matching footer and settings battery
readings. USB was connected, so this does not measure discharge.

**Navigation and type passed.** The owner opened and backed out of
Contents by touch and by key, cancelled a size change and applied one
without losing the passage. Reading totals advanced by eight turns.
The navigation steps added no turn events. Chapter jumps were not part
of this check. No dictionary was installed, so definition lookup,
changing words and returning from a definition remain untested.

**BookOrbit over Tailscale had mixed results.** One check found the
peer, then spent 40 seconds waiting for the connection. The station
closed after 55.923 seconds without a logged HTTP response. The next
check returned HTTP 200 in a 31.414-second station window. USB monitoring
dropped for 2.19 seconds during setup and reattached before the response.
The reader showed **No matching passage** on this book. The monitor
cannot distinguish a missing server pointer from an unsupported one.
The previously synced book compared successfully on the same reader.

The following measurements cover the station lifetime, excluding menu
refreshes and passage processing after disconnect. Memory values are
bytes at the `sync-released` checkpoint, before the worker exits.

| Station time | HTTP status | Free internal | Lowest free internal | Largest internal block | Free PSRAM | Unused worker stack |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 55.923 s | No response observed | 147,867 | 41,315 | 31,744 | 8,250,432 | 33,236 |
| 31.414 s | 200 | 147,103 | 31,831 | 31,744 | 8,250,432 | 33,220 |
| 25.346 s | 200 | 139,815 | 31,467 | 31,744 | 8,198,712 | 33,240 |
| 18.174 s | 200 | 140,979 | 19,199 | 31,744 | 8,198,712 | 32,056 |

The largest released block stayed constant. The books and operations
varied, so this is not a three-cycle memory stability test on one book.

**OPDS over Tailscale.** The catalog opened and the owner confirmed
Cancel. Two passes returned HTTP 200 for all six requests. Each request
started its own connection. The four feed windows took 24.708, 31.718,
18.368 and 24.548 seconds. The first EPUB transfer used 47.352 seconds
of station time, followed by 18.16 seconds to worker completion.
Retrying the same EPUB used another 47.956 seconds of station time,
18.01 seconds of local work and about 2.14 seconds to display the result.
The reader showed **Downloading book** and then **Already downloaded**.
The [importer](../platforms/esp32/src/sdcard/import.rs) checks the book's
content ID after download and validation. The owner confirmed a single
Library copy at the same page and an intact sync profile.

**USB sleep and wake.** The card closed before sleep. The monitor
reattached and recorded a Power wake and a return to ready. No stack
overflow, panic or allocation failure was logged during the corrected
trial. Serial monitoring ended before unplugging for the battery test.

**Battery-only wake passed.** With USB disconnected, the owner used
Power to sleep and wake. The page and frontlight level returned.
The previously working book compared again without a new sign-in.
This is an owner observation, with no serial timing.

**Remaining coverage.** The optional live write was not part of the
retest. Both Library action gestures and the fallback jacket still need
individual confirmation. Dictionary lookup requires an installed set.
The unresolved book and the first connection timeout remain open.

### Original trial · `22316aa`

The 3,206,016-byte application has SHA-256
`3815f72a5b0a9c8c4adbf7e270ad7a92883ef32b75a44e3db8afff16b2f18cbb`.
The full round 30 app slot matched before installation. The settings
backup verified against flash. After the app write the full slot matched
the expected image, and settings, bootloader, partition table and selector
were unchanged. The CrossPoint restore rehearsal was offline.

With USB connected, the card mounted and the hardware clock, touch and
frontlight were available. Startup took 3,085 ms from reader open to ready,
including a 2,050 ms full refresh. The owner confirmed the saved passage,
chapter and book progress, battery, Home, cover and reading totals.

**Home failed after switching books.** The owner opened another book
and tried to go Home. The serial monitor recorded five stack overflows
with the same backtrace and five restarts. Each restart reached reader
ready. The trace ends in the allocator and does not identify the caller.
The original Xtensa cover lookup used a 29,472-byte stack frame. Two
nested JPEG Huffman functions use another 10,064 and 7,920 bytes. Those
three frames alone leave just 1,696 bytes of the reader's 48 KiB stack.

**Offline follow-up · `2e0e29f`.** The new build checks the compiled
frames. It rejects the original ELF and accepts a separate constructor
of 29,344 bytes and a lookup frame of 256 bytes. The release soak passed
30 cycles over ten simulated boots. The 3,205,984-byte candidate passed
the offline slot replacement and recovery rehearsal.

## Before the trial

The main session alone handles USB, backups and installation after
explicit approval. For a routine app-only update on the same reader,
follow the [update checks](../platforms/esp32/README.md#routine-x4-pro-updates)
and reuse the verified CrossPoint recovery baseline. Protect existing SD data
separately. A flash backup excludes the card. Leave partitioning, settings
and other firmware's files alone. Use a test book with a known passage.

## On the reader

1. **Start offline.** Reopen the saved page. Tap the Home pad, inspect the
   book title and jacket, then tap the reading totals and go back. Check a
   book without artwork as well. Open Library and hold a title for actions.
   Try both page buttons together. Cancel each time.
2. **Read.** Turn six pages one at a time. Check for skipped turns, ghosting
   and the full refresh. Check the chapter count and progress line, then
   turn two more pages and check the battery against light settings.
   Open the center menu. Try Contents by touch and
   by key, cancel a size change and then apply one. Hold a word and drag
   each handle. Tap a handle and move it one word with a page key. Cancel
   and check the same page returns. Repeat and choose Highlight, then
   check the range under Bookmarks. With a dictionary installed, hold a
   word and tap Define. Try Change word and Back to book. Confirm
   only actual page turns changed the count.
3. **Compare.** Reopen [KOReader Sync](../platforms/esp32/x4-networking.md).
   Expect the saved login and Tailscale route for the private host. Check
   progress, read both excerpts and cancel. Check again without signing in.
   Stop if the route or account changed unexpectedly.
4. **Acquire.** Choose **Home → Browse OPDS books**. Use the separate
   catalog login. Try cancel first, then add one EPUB. Confirm one Library
   entry, retry the same download and verify the existing copy and reading
   position survive. Open the book offline. Check the sync login is intact.
5. **Wake.** Disconnect USB. Set brightness, sleep with top-right Power,
   wait for Sleeping, then wake using Power. Verify the page and light.
   Repeat the comparison after wake to check the saved authorization.
6. **Optional write.** Only with permission on a disposable live save,
   choose a different server passage and confirm **Replace reader position**.
   Verify the page after wake, advance a page, compare, choose the reader
   position and confirm **Replace server position**. Expect **Position saved**.
   If uncertain, compare again before considering any resend.

## Record the result

Record the build hash, pass or failure at each step, refresh and download
times, and any unexpected sign-in, reset or low-memory event. For three
comparable connected cycles, compare available internal heap, largest
free block, PSRAM and worker stack headroom where available. Keep logs
and credentials private. Separate USB-powered observations from the
unplugged wake check. Update the [parity tracker](parity.md#x4-pro-evidence)
only with observed results.
