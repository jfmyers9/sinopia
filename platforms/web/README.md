# Reading in the browser

## Read by touch

Tap the left or right third of the text to turn one page. Swipe left to
advance or right to go back. Tap the center or **Aa** to see type settings
and shortcuts to **Library**, **Dictionary** and **Statistics**. Tap the
bottom center to go straight to **Library** or the top center to bring the
shortcuts into view. Tap outside settings to dismiss them. Scroll shelves
and dialogs vertically to reach more items.

Hold a word still for at least half a second and release. **Dictionary**
opens on that word and looks it up in the active local dictionary. If
you have none loaded, choose the matching StarDict files to finish the
lookup. Holding blank space leaves the page alone. Dragging away and back,
adding a second touch or changing pages cancels a pending hold.

The page buttons, arrow keys and Page Up and Page Down still turn pages.
Use **Reading settings (Aa)**, **Library** (L), **Reading statistics** (S)
or **Dictionary** (D) for the same controls. Choose **Word on this page**
and **Look up** for a keyboard or button-only lookup.

## Read EPUB footnotes

Tap an underlined reference, or choose **Aa → Notes** (P) for the
current page. Select an entry with Tab and Enter. Scroll inside the note,
choose another link or use **Back** to retrace a preview. Escape, **Close**
and a tap outside the panel return to your page. Previewing a note pauses
the reading clock and leaves your place and turn count unchanged.

Choose **Go to passage** to move and save the linked position. The return
arrow beside the page number or the **[** key goes back. Use **]** or the
forward arrow in **Aa** to revisit it. The trail lasts until you open
another book or reload the tab. Only internal, readable EPUB links are
eligible. External addresses never open.

## Start the reader offline

1. While connected, open **Library** (L) and choose **Save reader offline**.
   Wait for **Reader saved**. If the download fails, retry while connected.
2. To keep a book in this browser, open it and choose **Library** →
   **Add current book**. Saving the reader alone only caches the application
   and its bundled samples.
3. Revisit the same reader address in the same browser profile. Choose
   **Library** and open the saved copy. The reader restores your saved
   passage and type settings without contacting a catalog or sync service.

If a position write fails, the tab keeps up to 64 unsaved positions in
memory. The next turn or jump tries to save again. Restarting restores
the last successful save. Changes to type settings can also last only
for the current visit if browser storage fails.

Offline startup requires HTTPS or localhost, service workers, browser
storage and the complete static build including `offline.js`. Use the
reader directory URL or `index.html` without extra query parameters.
The worker installs a fixed set of public files together. It ignores
catalogs, downloads and sync requests. The browser may check for worker
updates when online or evict cached files under storage pressure. Keep
your original books. A host that omits the worker can still serve the
reader for local reading while the host is reachable.

## Find and manage saved books

Open **Library** (L) and choose **Continue reading** to return to your
open file without reloading it. From the default text preview, this opens
the most recently saved or opened library copy, even after an offline
restart. Search, filter and sort leave this shortcut unchanged.

Open a local EPUB or text file, choose **Library** (L), then **Add current
book** to keep an offline copy in this browser. Search accepts up to 64
characters. Each word can match part of the title, author or filename.
For example, `clock sinopia` finds *The Tide Clock* by Sinopia.

Filter by **Favourites**, **Finished** or **Unfinished**, and sort by
recent use, title or filename. Searching and sorting leave recent order
intact. Clear the search and choose **All books** to see every saved copy.
Tab moves through the controls. In the list, use Left and Right to choose
an action, Up and Down to move between books, and Enter or Space to act.

Opening a saved book stays offline. Select the current book again to
resume the live session, even if the browser couldn't save your latest
turn. **Close** or Escape also returns to the reader and cancels a pending
open. If a saved copy fails to load, you can retry or choose another book
without losing your place in the current one.

**Favourite** and **Finished** are independent. Press either again to undo
it. Neither changes your passage, settings or reading statistics. **Remove**
deletes the saved copy from this browser. Your original file stays in place.
Adding the same book again restores its marks, even after a rename.

The existing IndexedDB library holds up to 64 books and 256 MiB of file
data, subject to browser quota. Listing reads the catalog and one mark
record per saved identity. Each marked identity keeps a separate record
until both marks are cleared, including after removal. Search checks up to
five entries per task and stops between batches if you change the search
or close the library. These operations read only metadata.

## Import from BookOrbit

Choose **Library** (L) → **BookOrbit** to see setup instructions before
contacting a catalog. The reader uses only its own server. Open Sinopia on
a trusted HTTPS site that serves BookOrbit's `/api/v1/opds` directly on
the same host and port. There is no separate server field. On unsupported
sites the setup screen explains how to connect and leaves browsing off.
You can always use **Open file** and the local library without an account.

1. Check the displayed address. **Browse catalog** sends the first
   request. If prompted over HTTPS, use the dedicated credentials from
   **BookOrbit Settings → OPDS**. Keep your KOReader sync login separate.
   Tab between fields and press Enter to sign in. The reader uses HTTP
   Basic in memory for this visit. **Clear sign-in** returns to setup
   without a request. **Back to library**, Escape, a successful import
   or leaving the page also clears the credentials from the reader.
2. Choose a section, **Next page**, **Previous page**, **Up one level**
   or **Catalog home**. Up, Down, Home and End move among results.
   **Cancel** stops a download. **Retry** repeats the selected request.
3. Choose **Import** on a title to download and save that EPUB. Sinopia
   checks the publication and lays out its first chapter before saving.
   The library opens with the new copy selected. An existing book with
   the same identity stays intact. Opening a saved copy uses local
   progress and works without the catalog once the reader is loaded.

The default local Web build has no catalog. The HTTP test server on
`127.0.0.1` permits anonymous browsing only. If a catalog is missing,
check that the server serves the OPDS path without redirects. **Retry**
repeats the request. **Back to library** returns to your saved books.
**Shared shelf** keeps its separate host and path restrictions.

Importing a book does not sign you into progress sync. With an EPUB open,
choose **Reading settings (Aa)** → **KOReader Sync** for the separate
sync account. **Download reading position** and **Import reading position**
remain available for manual file exchange.

Requests use only this origin, omit cookies and referrers, reject redirects
and time out after two minutes. Sinopia sends no reading state. It accepts
UTF-8 OPDS 1 Atom feeds with subsection and page links under the OPDS
path, numeric pagination, and EPUB acquisitions at `<numeric-id>/download`
with optional numeric `fileId` and `variant=original`. Other formats,
external or signed URLs and search templates are skipped. Feeds using
DTDs or `xml:base` are rejected. Only the EPUB file, named by book ID,
and its own metadata enter the saved library.

Each request counts decoded bytes as it streams. A feed can contain up to
512 KiB, 8,192 elements, 256 entries and 256 actions. An EPUB can contain
up to 64 MiB. A missing length or compression reserves the full buffer.
These limits exclude browser transport, XML DOM, WASM and File copies.
Cancellation is checked between chunks and before queuing the atomic
library write. Parsing and first-chapter layout run synchronously.

## Open a shared book over Tailscale

Open the reader at the publisher's HTTPS Serve address on a device already
connected to the tailnet. The address takes the form
`https://machine.tailnet.ts.net`. The **Shared shelf** action is also
available on the publisher's IPv4 loopback test server, `127.0.0.1`.
Enrollment and access rules belong to the host.

1. Choose **Library** (L), then **Shared shelf**. This requests the
   publisher's catalog. The local library works independently.
2. Tab to a title or use Up, Down, Home and End in **Shared books**.
   Press Enter or Space to download and open just that EPUB. **Cancel**
   stops a pending request. **Retry** repeats it. **Back to library** or
   Escape leaves the shelf.
3. To keep a copy, choose **Library** and **Add current book**. Once the
   reader is loaded, that copy opens even if the shelf is unavailable.
   Open the reader at the same origin to find its local library and
   reading history. A local file with the same book ID shares your place.

Shelf requests use only `/shelf.json` and the selected numbered
`/books/NNNN.epub` on this origin. The reader omits credentials and
referrers, refuses redirects, and sends no reading state. The catalog
limit is 64 KiB with up to 64 books, 200 UTF-8 bytes per title and
512 MiB of books in total. Each EPUB download must match its listed
size and fit in 64 MiB. Requests time out after two minutes. A failed
download leaves the open book available.

## Look up words in local dictionaries

1. Open **Dictionary** (D) and choose **Choose files**. Select the
   matching StarDict files together. For GCIDE, unpack the archive and
   select `stardict.ifo`, `stardict.idx`, `stardict.dict.dz` and
   `stardict.syn`. Keep the DictZip file compressed. Uncompressed
   `.dict` also works. The optional `.syn` adds alternate headwords.
2. Select **Word on this page** and press **Look up**. Select another
   word and repeat without leaving the dialog. Tab to the definition
   and use Page Down to read longer entries.
   Escape returns to the same passage without counting a page turn.
3. Choose **Add dictionary** for each additional set. **Dictionary source**
   lists up to four numbered filename stems. Switching sources keeps the
   word selected and clears the definition. Press **Look up** to check
   the selected source.
4. **Replace files** changes the selected source after validation.
   **Cancel import**, Escape or a failed import keeps the previous set.
   **Remove** releases the selected dictionary and leaves its files intact.

Files, words and definitions stay in this tab. Closing the dialog keeps
the dictionaries available across books. Reloading or leaving the reader
clears them. The dictionary uses neither browser storage nor network requests.

Use StarDict 2.4.2 or 3.0.0 with 32-bit offsets. The reader accepts
plain UTF-8 or HTML definitions (`sametypesequence=m` or `h`) and displays
both as text. A lookup reads only the needed DictZip chunks. The reader
keeps the validated indexes in memory for subsequent lookups in this tab.

The 64 MiB file budget includes every loaded set and one pending import,
including the old set during replacement. Remove a set first if space is
tight. Per-file limits are 8 KiB for metadata, 8 MiB each for the main
and synonym indexes and 32 MiB for the data file as selected. Each index
supports up to 250,000 entries with headwords up to 255 UTF-8 bytes.
An individual definition can contain up to 128 KiB before markup removal.

The importer reads up to 256 KiB at a time and checks up to 1,024 index
records per batch. Cancellation frees the pending WASM job and discards
late reads. The file budget excludes sparse index offsets, DictZip chunk
tables, temporary buffers, browser and allocator overhead, and the reader.

## Check reading statistics

Press **S** or choose **Reading statistics**. Tab between views, press
Enter or Space to select one, and press Escape to resume reading.

- **This book** shows active time, page turns, session count, average
  session time and the last seven local days. It includes your current
  activity and keeps up to 64 sessions per book.
- **Session** shows time and turns since you opened this book. Changing
  the layout keeps the session. Switching books or reloading ends it.
- **All books** combines saved history in this browser, including books
  removed from the library and files you never added. Renaming a file
  keeps the same book identity. The average divides total active time by
  the number of sessions across those books.

Opening the dialog pauses reading and saves any activity as usual. Changing
views leaves your passage, page turns and saved data intact. Hidden time is
excluded and idle time counts for up to five minutes. The week uses the local
date when the dialog opened. Time without a date counts toward overall totals.

If saving fails, the book and session views still show activity in memory.
**All books** flags unsaved activity and counts only saved checkpoints. It
reports skipped damaged records and offers **Retry** if storage is unavailable.

The scan checks up to 16 local storage keys per task and decodes at most
one book's statistics (64 records of up to 4 KiB each). It keeps the running
totals and one ID per history to prevent double counting. It never reads book
files. Switching views or closing the dialog cancels the next batch. Another
tab can change saved values during a scan. Select **All books** again to
refresh the totals.

## Customize the page

Open **Reading settings** (Aa) to adjust EPUB or plain text. **Font**
offers Liberation Serif and Liberation Sans. Both ship with the reader
and work offline. **Margins** adds space inside all four edges of the
reading area. Narrow keeps the original layout, while Medium and Wide
add more space. The three insets are 1, 12 and 24 CSS pixels respectively.
You can also change text size, line spacing and page color.

Expand **Advanced layout** to adjust each edge independently. **Use preset**
follows the main **Margins** choice for that edge. Set the first-line
indent and paragraph gap in CSS pixels, or choose **None**. Bold text,
hyphenation and paragraph justification can each be switched on separately.
All advanced settings start off or inherit the preset.

Use Tab to move between controls and Escape to close settings. Each
choice applies immediately and keeps your place, even when the passage
moves partway down a page. Changing settings never counts as a page turn.

Changes normally apply to all books in this browser. Check **Use separate
settings for this book** before changing a single title. Choose **Use my
defaults** to remove that override. Older settings retain their previous
size, spacing and color with Serif and Narrow margins. If the browser
blocks storage, changes last for the current visit.

## Move an EPUB reading position to another reader

1. [Open the web reader](../../README.md#read-in-the-browser) and choose
   the EPUB. Wait for your passage to appear.
2. In **Reading settings** (Aa), choose **Download reading position**.
   Keep the filename, including all 16 hexadecimal digits and the
   `.position` extension. Remove any duplicate-download suffix such as
   ` (1)` before copying.
3. Stop the destination reader. Back up its existing position file if
   you want to keep that place. Copy the download to the directory below,
   replacing the same-named file only if you want to resume at the web position.

| Destination | Where to put the position file | Where to put the matching EPUB |
| --- | --- | --- |
| [Kindle filesystem simulator](../kindle/README.md#try-the-directory-library) | Directly in the state directory passed to `kindle_library` (`$state`) | The simulator's EPUB directory |
| [ESP32-S3 reader](../esp32/README.md) | `/Sinopia/` on the microSD card, with the board powered off | `/Books/` on the same card |

Start the reader and select the same EPUB. The file contains only the
chapter index and UTF-8 byte offset in normalized chapter text. The book ID
in the filename matches the EPUB even if you rename the book. Changing type
size or screen width can move the passage partway down the page.

Downloads are manual and local. Export leaves the browser's saved position
unchanged. Plain text files do not offer this action.

## Sync EPUB progress with BookOrbit

Open the same EPUB bytes on both readers. The Web reader and BookOrbit
must share a trusted HTTPS origin. The sync service must serve
`/api/v1/koreader` directly. HTTP loopback, other origins and redirects
are blocked for progress, even where anonymous catalog browsing works.

1. Open **Reading settings (Aa)** → **KOReader Sync**. Check the
   BookOrbit server. Enter your KOReader username and password, separately
   from OPDS. Choose **Show** to check or correct your password and **Hide**
   to mask it again. Switching tabs also masks it. Choose **Sign in and
   compare** to read the saved position. Submitting or closing clears the
   password field.
   Sign-in keeps the username and reusable password digest in memory
   for this tab. **Sign out**, a reload or leaving the page clears them.
   A delayed reply applies only to the login and HTTPS origin that
   requested it. If access expires, sign in again and review a fresh
   comparison. Your local passage remains available offline.
2. Review the chapter, byte and excerpt on each side. **Back to reading**
   dismisses the review. **Compare again** reads the current record.
   A percentage by itself cannot identify a word. An **Approximate**
   preview requires **Use approximate position** and confirmation.
   An estimate never authorizes an upload.
3. Choose **Use remote** → **Confirm local restore** to save the reviewed
   passage here. **Undo local restore** returns to the previous passage
   until you navigate, import another position or open another book.
   Undo works locally and leaves the server alone.
4. **Push local** → **Confirm push** sets the server to this exact passage
   as a new event now. There is no remote undo. A push requires a pointer
   that resolves back to the same byte. An unmapped record blocks a push.
   The reader checks the current local save and fetches the server record
   again before writing, then reads the position back to verify the push.
   These requests are separate. Another device can still write between
   them. If the outcome is unknown, compare again before retrying.

If another reader changes the BookOrbit record before confirmation or the
recheck fails, Sinopia discards the decision and keeps your local passage.
Choose **Compare again** beside the warning to review the latest record.
Restoring or pushing requires a new choice and confirmation.

### Return to reading offline

While comparing or rechecking a local restore, choose **Cancel and read
offline** or press Escape. The reader keeps your local passage and ignores
late replies. If the connection fails, choose **Back to reading**. When
connected, reopen **KOReader Sync** and choose **Compare again** or
sign in again if prompted. A new comparison requires a new decision.

Once a push starts, **Stop waiting and read offline** ends the wait.
The server may already have accepted the change. Compare again before
deciding whether to push.

### Optional automatic sync

After signing in, select **Automatic sync in this tab**. Opening an EPUB
with **Open file** or drag and drop checks BookOrbit. Saved books opened
from **Library** stay offline until you request sync through **Reading
settings (Aa)** → **KOReader Sync**. An exact passage can resume
automatically with no local save, or if the local anchor still matches
the last agreed passage for that book and login. A changed local passage
and a different remote passage require review. The reader remembers up
to 64 agreed anchors in memory. No server record means there is nothing
to restore.

When done, choose **Reading settings (Aa)** → **Finish reading and sync**.
This can send a newly saved turn or jump from an agreed or initially empty
record, using the reading event time. It checks that the remote record
has not changed, verifies an exact pointer and reads the result back.
Reflow, opening a panel, leaving the tab and switching books never push.
Use Finish before switching books. Closing the tab does not run a final
upload. Without a connection you can still return to local reading.

The browser sends a KOReader document fingerprint, position and device
metadata, never the EPUB. The device ID is random per login. Requests use
the KOReader authentication headers without cookies or referrers, time out
after 15 seconds and limit each JSON body to 16 KiB including decoded
responses. Only an explicit empty object is an empty record. The reader
compares scalar fields regardless of JSON key order. The fingerprint samples
at most 12 KiB of the shared archive. Whole-book percentage and XPointer
conversion run synchronously in WASM. A restore owns one additional layout
and yields between batches of up to eight pages, targeting 6 ms per batch.

## Review a KOReader or BookOrbit position

For a standalone KOReader server or a separate BookOrbit origin, use the
desktop host and manual position files. This workflow needs no sync login
in the browser.

1. Open the exact EPUB you will use on the host. In **Reading settings**,
   choose **Download reading position**. Back up the download, then put a
   copy named `<16 lowercase hex digits>.position` in a private `STATE_DIR`.
   Close the reader and any other tabs reading this book before host review.
2. From the repository root on the desktop host, run the following command
   with your own paths. Use `kosync` or `bookorbit` for `SERVICE` and your
   trusted service origin for `ORIGIN`. Supply the optional client-verified
   passage map as the final argument when available. Omit the brackets.

   ```sh
   cargo run -p sinopia --no-default-features --features networking --example sync -- SERVICE ORIGIN EPUB STATE_DIR [MAP]
   ```

3. Review the host's local and remote passages before choosing a direction.
   Keep your local position when a passage is ambiguous or unverified.
   A percentage alone cannot identify a passage. Wait for the host to exit.
4. If you chose a remote position, reopen the same EPUB in the browser.
   In **Reading settings**, choose **Import reading position**, then
   **Choose position file**. Select the reviewed file from `STATE_DIR`.
   Compare the current and proposed chapters and byte offsets, then check
   the passage. **Cancel** or Escape keeps your place. **Use position**
   saves the exact byte in this browser and shows its page.

For one-step undo, reopen **Import reading position**, select **Undo last
import**, review the previous passage and choose **Use position**. Undo is
available until you navigate, switch books or reload. Import and undo
leave reading history intact and count no page turns.

The reader checks the exact filename and canonical EPUB record (up to
33 bytes), then verifies the spine item and UTF-8 boundary in the open
book. The filename carries the identity, so keep the original name and
check the passage even when it matches. A preview uses one extra layout
of the shared EPUB and indexes up to eight pages per task. Selecting a
different file or closing the dialog cancels pending work.

The browser rechecks the active layout and local save before applying.
If another tab changed the save, reopen the book and review again.
Storage errors leave the current passage in place. Keep a single writer
because browser storage cannot make a cross-tab check and write atomic.
