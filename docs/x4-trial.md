# Combined X4 Pro trial

**Installed.** The `x4-tailnet` build at `22316aa` combines rounds 31
through 35 and the reading footer from PR #19. The checks use the owner's
private BookOrbit server. Direct HTTPS and generic KOSync need separate
endpoints and should be tracked separately.

## Physical results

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
the offline slot replacement and recovery rehearsal. Retest Home on the
same book, then switch books and repeat to force a fresh cover load.
Reading controls, live comparison, OPDS, unplugged wake and the optional
write are still open for this trial.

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
