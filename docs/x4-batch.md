# X4 Pro combined trial · rounds 37–42 and interface pass

**In progress.** The interface build at `95f636d` is installed. Both font
transfers succeeded. Touch recovery still needs a device check.
Only the main session handles USB, after explicit approval for
the write and verification of the installed slot and CrossPoint recovery
files. The flash backup excludes the card. Keep writes under `/Sinopia`.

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
