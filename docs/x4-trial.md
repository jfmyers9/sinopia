# Next X4 Pro trial

**Pending.** Round 30 is the last installed build. One later `x4-tailnet`
trial covers rounds 31 through 35. The checks below use the owner's
private BookOrbit server. Direct HTTPS and generic KOSync need separate
endpoints and should be tracked separately.

## Before the trial

The main session alone handles USB, backups and installation after
explicit approval. Check the current app, settings backup and CrossPoint
recovery files against the intended slot. Rehearse the replacement and
recovery offline for the exact candidate. Protect existing SD data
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
   by key, cancel a size change and then apply one. Long-press a word with
   an installed dictionary. Try Change word and Back to book. Confirm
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
