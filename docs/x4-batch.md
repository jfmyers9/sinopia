# X4 Pro daily-driver trial · round 43

**Installed · `7b23116`.** The owner confirmed the unplugged baseline
and enabled recording. Continue at step 2. Keep this build for the week.
The earlier trials verified both regular fonts, cover art and the light
toggle across sleep. Touch after a transfer still needs a retest. Only
the main session may flash after approval. Keep the verified app and
CrossPoint backups. They exclude the microSD card. No live sync or account
changes are needed.

## One week of ordinary reading

1. **Baseline.** On the new build, keep recording off. Open the current
   book, turn a page and use Power to sleep and wake on battery. Check the
   passage, light and cover. Then open **Settings → Device & USB →
   Diagnostics** and enable recording. Sleep and wake once for a fresh start.
2. **Read unplugged.** Over several days, use both page keys and touch,
   switch between two books and visit Home. Try a custom font, a chapter
   jump and a bookmark. Aim for at least 50 turns and ten sleep/wake
   cycles in normal use. Include one inactivity sleep. Note any missed
   input, unexpected restart, lost passage, ghosting or long pause.
3. **Check overnight drain.** Record the percentage and approximate time
   before sleep and just after Power wake on two nights. Keep USB unplugged
   throughout. Note light use and any charging separately. Compare the
   recorded sleep and wake samples. Missing gauge or clock data stays
   unknown. A charged USB trial cannot establish battery drain.
4. **Export.** Before the rolling history fills, or soon after a fault,
   [export diagnostics](usb.md#export-diagnostics) to a new private file.
   Check for the expected turns, start and sleep pairs, memory samples,
   and any touch or save failures. Check that the same page remains after
   export. Turn recording off, wake again and verify it stays off. Clear
   the history once the private copy is safe. Check that progress, marks
   and reading totals are intact.
5. **Retest touch after USB.** Enable recording again for the font test
   below. If touch stalls, compare the page keys and Home pad and note
   how it recovers. Export this run separately and turn recording off.
   Do not induce a reset, remove the card or interrupt a real save to test
   recovery. Use simulated faults for those checks.

**Pass criteria.** Every acknowledged page reopens at the expected
passage. No unexplained reset, persistent touch loss, failed save or
uncommanded wake. Compare timing and memory for the same book and
settings. Report battery change and elapsed time separately. Investigate
any sustained degradation before treating this as a reliability pass.
Keep raw CSV files private and record only aggregate results in the
[tracker](parity.md#round-43--daily-driver-reliability).

## Round 44 · After the diagnostics week

On a later approved build, open [Northern Reach](../examples/northern-reach.epub)
and tap **tide table**. Check that the panel is legible and no page turns.
Try **Links → Return to the bell**, then back out. Use the page keys to
open **Notes & links** from the menu. Choose the note and **Go to**.
From **Field notes**, use page center → **Jump back**. Sleep and wake to
confirm the original passage. Record any slow response or missed tap.

## Earlier combined trial · rounds 37–42 and interface pass

1. **Check touch after a font transfer.** Check the saved page and installed
   fonts first. Keep Bookerly and Literata. Close the monitor before a
   [USB transfer](usb.md). Test a duplicate rejection, then tap Back and
   Home. For a successful transfer use a distinct permitted TTF if desired.
   Try the preview, Done and Home. Confirm the selected font survives sleep.
   Reopen the monitor only after the sender exits. If touch stops, compare
   page keys with Home and check for touch retry and recovery messages.
   In **Device & USB → Sleep screen**, check a known cover and the Minimal
   fallback with a coverless book. Install a custom image, choose **Use for
   sleep**, then confirm the image and passage survive a power sleep and wake.
   Return to Book cover. Check the monitor for memory and stack warnings.
2. **Try the layout.** Check the sample and Preview in Reading defaults.
   Choose Advanced layout. Change one margin and the paragraph gap. Try
   indent, bold, justification and hyphens on a paragraph. In the book,
   cancel a change, apply one, then use reading defaults. Switch from Book
   page to Quiet page and back. Check that the footer disappears and the
   same lines stay on screen.
3. **Browse covers.** From Home check the current book, progress and reading
   totals. Choose Settings → Library → Cover list. Open Library and try File
   A–Z. Use the top-right button to compare Cover list (five books), Compact
   list (eight) and Cover grid (four). Check page totals and the final page.
   Check that tapping **…**, holding a title and holding both page keys each
   open Book details. Open a book and compare the jacket on Home. Sleep and
   wake, then check that the grid, book and sort order survived. Try
   Favourites or Finished, then return to All books.
4. **Save a passage.** Note the turn count. Add a bookmark and highlight two
   or more words via the reading menu. Turn once and use Saved passages to
   go back. Change size, sleep and wake. Check the highlight, then test
   Cancel and Remove on a new mark. Try the footer chapter controls. Only
   the page turn should increase the turn count. Compare Week, Month and
   Books on Home. Check a nested Contents list where available.
5. **Check input and stability.** Under Settings → Device & USB, change Tap
   zones and Page buttons separately and restore them. Check auto sleep and
   refresh choices. Check side buttons, swipe and dictionary hold with
   lookup enabled and disabled under Dictionaries. Try Full entry, Change
   word and Highlight. Check both frontlight sliders. Switch books and
   return Home several times. Check the monitor for resets, stack and heap
   warnings. With USB disconnected, check Power sleep, wake, light level and
   passage.
6. **Optional manual comparison.** If desired, compare a known working save
   and the previously unmatched EPUB, then cancel. Check the percentages and
   the chapter numbers when rounded values tie. No upload, replacement or
   enrollment is required for this checklist. Stop at any unexpected prompt.
7. **Optional setup checks.** Check the saved and nearby Wi-Fi lists. Verify
   the shared Tailscale switch, then test both service logins separately.
   Leave sign-out and all prompts alone.
8. **Optional catalog check.** Open Home → Catalog. Check a recognized
   download via In Library → Open. Tap + Add on another book, then Cancel
   and check the same catalog page returns without a download.

Record physical results separately in the [parity tracker](parity.md#x4-interface-validation).
Keep private book text, sign-in links and raw logs out of Git.
