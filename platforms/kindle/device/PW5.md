# Sinopia on Paperwhite 5

This is a first device trial for the 11th-generation Paperwhite in portrait
mode. The package includes a static ARM reader, a sample EPUB and two KMC
scriptlets. It assumes **KOReader (no framework)** already works and
`koreader/fbink` is executable. It leaves KOReader's files, KPM registration,
settings and launchers alone. The physical touchscreen, panel, power events
and UI restart still need verification on your firmware.

## Copy and check

1. Close KOReader. Keep a backup and make sure you can restart the Kindle.
   Unzip the Sinopia PW5 archive on the computer. If you already have
   `extensions/sinopia` or either Sinopia scriptlet, preserve them before
   proceeding. Never replace the whole Kindle `documents` or `extensions`
   directory.
2. Copy only the **sinopia** subfolder into the Kindle's **extensions**
   folder and both **Sinopia** scripts into **documents**. Keep the empty
   `sinopia/state` directory. Make sure both scripts and `kindle_device`
   are executable. Safely eject and unplug.
3. Open **Sinopia Check** from the Kindle library. This step leaves the
   Kindle UI running and does not grab touch, draw or open books. Check
   `extensions/sinopia/last-run.txt` over USB for **PW5 check passed**
   and **Sinopia exit 0**. If the check failed, keep that report. Another
   launch replaces it. The check cannot verify a physical refresh or a
   successful UI restart.
4. Eject and unplug. Open **Sinopia (no framework)**. It repeats the check,
   stops the Kindle UI, grabs touch, and displays the shelf. The first launch
   can take a few seconds. Keep USB disconnected and avoid sleep or closing
   the cover while Sinopia is open. Exit before changing readers.

## Read and exit

Tap **Open book** on Home to try *The Tide Clock*. Use **Library** for
covers or a list. Swipe for another page of books. Hold a book or tap its
three dots for actions. **Activity** shows saved totals and a UTC calendar.
In **Settings** you can reverse edge taps, make either edge go forward,
justify text, hide the toolbar or change the library view.

* Tap either side to turn, the center for typography or the top center for
  tools. Hold a word for lookup. Tap bottom center above the toolbar to
  return to the shelf.
* Tap **Contents** or the chapter name to jump. A downward swipe starting
  away from the top edge also opens Contents. The page count is for the
  current chapter and the percentage is for the book.
* Tap **Highlight**, tap the first and last words on the page, then **Save**.
  Tap **Saved** or swipe up to add a bookmark or revisit a passage. Hold a
  saved entry for removal. Use **Aa** to preview and apply changes to size,
  face, margins and line spacing.

Tap **Exit** from a shelf screen to close Sinopia.
**Swipe down from the top edge** to go back. Start in the top tenth
and swipe past the middle. Repeat to close panels, return to the shelf
and exit. The launcher requests a Kindle UI restart on exit. Wait for
Home to return. Reopen Sinopia and tap the sample to check your last page.
Try the normal KOReader launcher afterwards.

Add DRM-free EPUBs directly under `extensions/sinopia/books` while closed.
Keep `extensions/sinopia/state` for progress, typography, bookmarks and
history. Desktop's offline Kindle exchange uses this same layout.
Amazon purchases and KOReader sidecars are separate.

## Recovery and removal

With no recognized gesture the reader exits after three minutes. If touch
fails, wait for that timeout. A crash of the launcher itself or a failed
UI restart may require restarting the Kindle. After reboot inspect
`last-run.txt`. If an interrupted launch left an empty `.running`
folder inside `extensions/sinopia`, remove that lock only after confirming
Sinopia has stopped. To uninstall, close Sinopia, back up books and state,
then remove the two Sinopia scriptlets and the Sinopia folder only.
