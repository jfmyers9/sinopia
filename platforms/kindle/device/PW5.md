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
   can take a few seconds. Keep USB disconnected. Check that tapping Exit
   brings Home back before trying standby or networking. Exit before changing readers.

## Read and exit

Tap **Open book** on Home to try *The Tide Clock*. Use **Library** for
covers or a list. Swipe for another page of books. Hold a book or tap its
three dots to see its progress, change its marks or open **More actions**.
Tap **All books** or **Recent** to choose a filter and file order together,
then tap **Show books**. For larger collections, tap **Continue search**
after each 32 files or **Cancel** to keep the current shelf. Above 512 EPUBs
or 128 KiB of paths, use **All books** in **Recent** order. Returning Home
clears the filter and sort. The choice of covers or list is saved.

Open **Activity** for the UTC week. Swipe right for an earlier week, left
to go forward, or tap **Month**. Tap a bar or date for its time and page
turns. Longer bars mean more time spent reading. The streak and average
cover the displayed period. **Books** shows five titles per page. Tap a
title for its session count and average without opening it. **All time**
includes saved history even for books you have removed. Tap **Load more
activity** to continue a partial count.

In **Settings** you can reverse edge taps, make either edge go forward,
justify text, hide the toolbar or change the library view.

* Tap either side to turn, the center for typography or the top center for
  tools. Hold a word for lookup. Tap bottom center above the toolbar to
  return to the shelf.
* Tap **Contents** or the chapter name to jump. A downward swipe starting
  away from the top edge also opens Contents. The page count is for the
  current chapter and the percentage is for the book.
* Tap **Highlight**, then tap the first and last words on the page.
  The arrows beside **Start** and **End** move either end by a word.
  Tap **Save** to keep the selection or **Cancel** to discard it.
* Tap **Saved** or swipe up to bookmark this page or start a highlight.
  Tap **Bookmarks** or **Highlights** to filter the list. Swipe left
  or right to page through six entries at a time. Tap an excerpt to
  jump. Hold a row or tap **Remove…** to review it before confirming.
  A bookmark and highlight at the same place are separate entries.
* Tap **Aa** to edit this book. **Text** controls the face, size, weight,
  line gap, common margin and alignment. **Layout** controls the four edges,
  paragraph gap, first-line indent and hyphenation. An **Auto** edge follows
  the common margin. Step back to the common value to restore **Auto**.
* The excerpt updates as you edit. Tap **Full preview** to hide the controls
  and tap the page to return. **Revert** restores the values you opened with.
  **Cancel** discards the draft. **Apply** saves this book’s settings after
  the page displays. Its alignment then takes precedence over the default
  chosen in Settings.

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

## Offline dictionaries

While Sinopia is closed, copy a plain-text, uncompressed StarDict set into
`extensions/sinopia/state`. Use `dictionary.ifo`, `dictionary.idx` and
`dictionary.dict` for the first set. Up to three more sets can use the
stems `dictionary2`, `dictionary3` and `dictionary4`. Keep each trio
together and preserve any existing files.

Hold a word and tap a dictionary if asked. Tap another numbered tab to
compare meanings. Swipe up or tap **Next** to page through an entry.
**Full entry** fills the screen and **Summary** restores the passage.
Use **Change word** to select another word on this page. **Highlight**
opens the selection editor. Adjust the end if needed, then tap **Save**
or **Cancel**. **Back to book** closes lookup.

## Sleep and wake

Start with the sample book. Turn one page, open **Tools**, briefly press the
power button, then wake the Kindle. The same menu should come back. Close it
and check the page. Try the magnetic cover separately if you use one.

Sinopia listens to powerd while the Kindle UI is stopped. It requests sleep
after 15 minutes without a gesture. The Kindle can initiate standby earlier.
Standby checkpoints reading time, ignores touch and shows a cached cover or
the Sinopia landscape. Wake refreshes the exact last screen before the clock
can resume. Neither event counts as a turn or starts a sync. A transfer in
progress is cancelled at the next safe point. A request already sent may have
reached the server. Check progress again before sending another update.

## BookOrbit over Tailscale

1. Enable Wi-Fi and confirm that KOReader's Tailscale plugin is signed in
   and working in userspace mode. Check the Kindle clock. Close KOReader.
   Use your BookOrbit server's full HTTPS Tailscale Serve name, such as
   `books.example.ts.net`. You can include a port. Short names, IP addresses,
   paths, self-signed certificates and redirects are rejected.
2. In Sinopia tap **BookOrbit → Server and accounts**, or hold the lower
   left corner. Enter the server first. Enter your BookOrbit KOReader sync
   username and password. For downloads, enter the OPDS credentials separately.
   Use **Done** for each field. Changing the host clears both passwords.
   The touch keyboard supports printable ASCII, up to 192 characters per field.
3. Entries last until exit by default. **Remember on this Kindle** explicitly
   saves a plain-text copy in `/var/local/sinopia/bookorbit` with owner-only
   permissions, outside USB storage. Use it again after changes to replace
   that copy. **Forget accounts** removes Sinopia's saved copy and clears
   the active fields. Sinopia never imports KOReader logins.
4. Tap **Back → Test sync login**. On the shelf, **Browse catalog** opens
   the BookOrbit OPDS feed. Six rows show folders or EPUBs with title
   jackets and authors. Swipe up or down for another page, or tap **Next**
   or **Previous**. These actions stay offline. Tap a folder to fetch a
   section. Swipe right or tap **Back** to reload its parent at the same
   page. Select an EPUB, then confirm at the bottom of the preview.
   Sinopia checks it before adding it to the library. Files are limited to
   32 MiB and existing destination files are preserved.
5. Open a book. Hold the lower right corner or choose **Tools → BookOrbit
   → Check reading progress**. Compare the chapter numbers and excerpts, choose which passage to
   use and confirm. **Use BookOrbit position** changes this Kindle. Use
   **Return to passage** in Tools to undo the jump. **Set BookOrbit to this
   page** publishes the Kindle passage using the current time and checks
   the result. If a passage cannot be matched, try the same EPUB edition.

Only manual reading progress and catalog downloads are supported. Bookmarks,
highlights and notes remain local. Opening a book, turning pages and closing
the app never send progress. Back out of a review to leave both positions alone.

Connections use KOReader's local HTTP proxy at `127.0.0.1:1056`. If it is
absent and no tailscaled process exists, a requested connection can start
the installed daemon with its existing private identity and running preference.
Sinopia leaves it running for KOReader. It never enrolls a node, changes the
VPN preference, or retries over a direct connection. If a connection fails,
check Wi-Fi and the proxy in KOReader. Local reading remains available.

## Recovery and removal

If powerd fails to enter standby within ten seconds of an idle sleep
request, Sinopia exits to the launcher. A failed power-event listener
also ends the session. If touch stops responding, try a sleep/wake cycle.
A crash or a failed UI restart may require restarting the Kindle. After reboot inspect
`last-run.txt`. If an interrupted launch left an empty `.running`
folder inside `extensions/sinopia`, remove that lock only after confirming
Sinopia has stopped. If a download was interrupted by a crash, remove a
leftover `books/.sinopia-import.tmp` only while Sinopia is closed.
Before uninstalling, use **Forget accounts** if you saved credentials.
Close Sinopia, back up books and state, then remove the two Sinopia
scriptlets and the Sinopia folder only.
