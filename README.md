# Sinopia

Sinopia is a general-purpose, cross-platform e-reader for reflowable EPUB and
UTF-8 plain text. Its shared `no_std` Rust core opens books, lays out text,
paginates and renders pages. Each platform handles its own input, display and
local storage.

You can read in a native desktop window or in a browser via WebAssembly, and
export pages from the desktop CLI without opening a window. To try the
[device simulator](docs/simulator.md) with a sample EPUB, run

```sh
cargo run --locked -p sinopia --example simulator -- --device x4-pro
```

**Tap or click directly on the page.** Turn pages at the sides or
swipe horizontally. Tap the center for typography, above it for tools
or below it for the library. Hold a word for half a second, then release
to look it up. [Try a touch walkthrough](docs/simulator.md#try-the-touch-walkthrough)
with a disposable catalog and two dictionaries.

Keyboard controls still work. Use **Down** to advance, **Enter** for
typography, **M** for tools, **Esc** for the library and **Q** to quit.
On X4 Pro, press **S** to sleep and **W** to wake.
[Compare the simulator and firmware](docs/simulator.md#try-sleep-and-wake)
without connecting a device. Other profiles are `waveshare`, `pw5` and `pw6`.
For an 11th-generation Paperwhite with KMC and KOReader, build the
[Sinopia no-framework package](platforms/kindle/device/README.md).
The launch and recovery tests use simulated hardware. For the X4 Pro,
see the [offline reader](platforms/esp32/README.md#reading-on-the-x4-pro-with-x4-daily),
[USB font installation](docs/usb.md) and
[experimental native Tailscale check](platforms/esp32/x4-networking.md).

In the simulator, click **BookOrbit** or press **C** → **Set up BookOrbit**. Enter the
server address, then sign in to OPDS for books or KOReader for progress.
Choose [**Review KOReader sync**](docs/bookorbit.md#manual-sync) to
receive or send progress manually. **Read with sync** is optional for
one opening.
[Connected reading](docs/bookorbit.md) is included in the standard build.
Reading offline needs no account. To explore with a disposable catalog
instead of your own server, run

```sh
cargo build --locked -p sinopia --example simulator
python3 -B tests/conformance/bookorbit.py --play x4-pro
```

The [Web library](platforms/web/README.md#import-from-bookorbit) can
also import from a BookOrbit catalog on the same origin.

The ESP32-S3 reader runs on the Waveshare ESP32-S3-ePaper-3.97. Put EPUBs in `/Books` on a
[FAT32 microSD card](platforms/esp32/README.md#read-from-microsd). Use
**Down** to advance and **Up** to go back. Tap **Middle** for Aa.
While reading a card book, hold **Up + Down** together inside Aa to
cycle through size, font, margins and line gap. Tap Up or Down to
adjust the highlighted value. Tap Middle to apply or hold it to cancel.
Hold **Middle** while reading to open the library. Browse with Up and
Down, tap Middle to open a book, or hold Middle to return to the current
page. The card keeps typography and reading position separately for each book.

## Find and manage books

On the Waveshare shelf, hold **Up + Down** for about 0.8 seconds.
In the Kindle directory simulator, press **Menu** on the shelf.
Use Up and Down to move and tap Middle or press Select to choose.

- **Favourite** and **Mark finished** toggle independent marks. Repeat
  the action to undo it. Finishing a book keeps your saved passage.
- **Statistics** shows the last saved totals without opening the book.
- **Next favourite**, **Next finished** and **Next unfinished** find
  another matching book, wrapping to the start. Choose **Continue**
  to check another five files. Hold Middle or press Back to cancel
  and keep the original selection.

On Desktop, use the arrow keys or click a book’s **ⓘ** in a wide library
window to inspect its cover, progress and saved passage. Open the book or
change its marks from the side panel. Narrow windows put these actions
under **…**. Clicking the cover opens the book at either size.

Desktop, [Kindle](platforms/kindle/device/PW5.md#read-and-exit) and
[X4 Daily](platforms/esp32/README.md#reading-on-the-x4-pro-with-x4-daily)
all offer **Continue reading**, **Favourites** and **Finished**.
Marking a book finished removes it from Continue reading and keeps
your saved position. Copies with the same book ID share these marks.

On Desktop, press **/** in a folder. On Web, open **Library** and
use the search field. Enter words from a title, author or filename
in any order. Every word must match. Marks stay local to each host.
The [OPDS browser](docs/networking.md#filter-the-current-page) also
supports local filtering with **f**.

### Share selected EPUBs over Tailscale

The [private shelf guide](docs/tailscale.md) shows how to publish selected
EPUBs and the Web reader through Tailscale Serve. Open **Library → Shared
shelf** on the hosted site, or use the desktop command with
`--tailscale-opds` or `--tailscale-device`. Kindle and ESP32 can read a
checked copy offline. Use a separate sync service for reading positions.

## Reading statistics

| Platform | Current book and session | All books |
| --- | --- | --- |
| Desktop | Press **S** while reading. Press **Down** for this session and **Up** for book totals. | Press **S** in a folder outside the search field. Press **Esc** to cancel a scan or return to the list. |
| Kindle Paperwhite | Open **Activity → Books** and tap a title to see its sessions and average. | Tap **Week**, **Month** or **All time**. Swipe between periods or tap a day. |
| X4 Pro Daily | Choose **Stats → Books** and select a title with touch or the page keys and Middle. | Tap the reading totals on Home, then choose **Week**, **Month** or **Books**. |
| Web | Choose **Statistics** and switch between book and session. | Choose **All books** in the same panel. The browser keeps up to 64 sessions per book. |
| Kindle simulator | Press **Up** while reading and select **Statistics**. Down shows the session and Up returns to book totals. | Open **Menu** on the shelf, then choose **All books**. Select **Continue** for each additional batch. |
| ESP32-S3 reader | Hold **Up + Down** while reading, then tap Middle on **Statistics**. Use Down and Up as on Kindle. | Hold **Up + Down** in the library and choose **All books**. Tap Middle to continue or hold it to cancel. |

**All books** covers saved history on this host, including books no
longer on the shelf. It ignores library filters. Average session time is
total active time divided by the number of recorded sessions. Hidden
time is excluded and inactivity is capped at five minutes. Desktop and
Web can show seven local dates. In a wide desktop window, click
**Statistics** in the library. Select a bar with the mouse or Left and Right.
While reading, use the **Book** and **Session** buttons beside the same chart.

Paperwhite and X4 Daily use the current UTC week starting Monday or a calendar
month. They retain up to 64 days of dated activity separately from lifetime
totals. Best streak counts consecutive reading days within the displayed
period. The daily average excludes empty days. Desktop dates active time.
Readers with a valid clock also count a day with a page turn. On Desktop, [reader exchange](#reader-exchange) adds imported
activity to lifetime totals for each title and the whole library.
[How the statistics work](crates/sinopia-statistics/HANDOFF.md)

### Reading tools

To see per-book statistics or look up a word, hold **Up + Down** together
for about 0.8 seconds on the [ESP32-S3 reader](platforms/esp32/README.md#reading-tools)
or press **Up** while reading in the [Kindle simulator](platforms/kindle/README.md#try-the-directory-library).
Choose **Statistics** or **Dictionary**. You can [install up to four
offline StarDict sets](docs/dictionaries.md#install-on-a-device) in the
card's `/Sinopia/` folder or the simulator's state directory. Choose a
dictionary if prompted. Use Up and Down to choose a word, then Middle or
Select to look it up. Press again to pick another word. Hold Middle or
press Back to return to the page.

To compare definitions of **Harbour** in the opening of *The Tide Clock*,
[try two sample dictionaries](docs/dictionaries.md#try-two-dictionaries)
on Desktop, Web or either filesystem reader.

## Install the desktop app

### macOS app bundle

With Rust, Python 3 and Apple's Command Line Tools installed, run this from
the repository root on a Mac.

```sh
python3 platforms/desktop/macos/build.py
open target/release/Sinopia.app
```

The script prints the actual bundle path if you use a custom Cargo target
directory. For daily use, copy **Sinopia.app** to `~/Applications` in
Finder. Double-click the copy or run `open ~/Applications/Sinopia.app`.
You can launch the installed app without Cargo. Rebuilding the project
leaves an installed copy unchanged until you replace it. The local build
is ad hoc signed and has no Developer ID signature or notarization.
Choose **Open With → Sinopia** in Finder for an EPUB or UTF-8 text file.
The app uses one window. Opening another file closes the current reading
session. When multiple files arrive together, it opens the first.

On a fresh launch, choose a library folder, open a book or try **Read The
Tide Clock**. The app remembers a chosen library folder. The shelf has
its own toolbar and **Library** menu. Opening a book switches to reading
controls. The File menu also offers OPDS from a library.

| Shortcut | Action |
| --- | --- |
| ⌘O / ⇧⌘O | Open a book / choose a library folder |
| ⌥⌘A | Add a copy of the open book to the library |
| ⌘1 / ⌘2 | Show covers in a grid / switch to a list |
| ⌘U / ⌘J / ⇧⌘I | Continue Reading / Collections / Book Details |
| ⌘E | Exchange passages or import statistics from a reader while in the library |
| ⌘, | Show Settings. Pick System, Paper, Sepia or Dark and a maximum reading width. |
| ⌃⌘F | Enter or leave full screen |
| ⌥⌘T / ⌥⌘P | Show or hide the toolbar / reading progress |
| ⌘[ / ⌘T | Go back / show contents |
| ⌘P | Show [Illustrations & Links](#illustrated-epubs) in the current EPUB chapter |
| ⌘F | Find in Book, or Search Library on the shelf. Use ⌘V to paste a search or collection name. |
| ⌘G / ⇧⌘G | Next / previous match |
| ⇧⌘J | Go to Page or Percentage. You can also click the progress bar or percentage in the footer. |
| ⌘N | Open the [Notebook](#desktop-notebook) on the shelf or edit a note while reading |
| ⇧⌘E | Export the current notebook results or the open book’s Saved Passages as Markdown |
| ⌘B / ⇧⌘B | Toggle a bookmark / show bookmarks and highlights |
| ⌘C / ⇧⌘H | Copy / highlight selected text |
| ⌥⌘[ / ⌥⌘] | Previous / next location in the open book |
| ⌘L | Edit advanced typography for all books or just this one |
| ⌘D / ⌘I | Look up the selected word or open the dictionary / show reading statistics |
| ⌘K / ⇧⌘K | Open KOReader sync settings and review / open the OPDS catalog |
| ⌘S or R | Retry a failed position save while reading |
| ⌘W / ⌘Q | Close the window / quit |

The footer shows the current page in the chapter and its page count when
known. The bar and percentage use the same passage as the shelf. Both
measure the share of text before that passage, rounded to the nearest
percent and capped at 99%. A dash means the estimate is still being
calculated or the book exceeds the scan limits.
Changing the page width reflows text around the saved passage. Appearance,
width and bar visibility are saved in `appearance-v1` in the settings
directory. Fixed panel previews and exported images keep their original
geometry and grayscale values. Use `--card cover` for calibration.

### Mac reading settings and accessibility

Open **Sinopia → Settings…** with **⌘,**. The app keeps private copies of
installed files in its settings folder. You can disable an item, then
select its **(off)** entry and enable it again. Disabled copies still count
toward storage limits. Select **Remove…** to free the space, or choose
**Replace…** to update the copy under its existing name and keep its
enabled or disabled state. Both actions ask for confirmation. Your source
files stay unchanged. Reopen lookup to use a changed dictionary. Quit and
reopen Sinopia to refresh fonts already in use.

- **Fonts** · Choose **Install…** and select a TTF or OTF file. In a book,
  press **A** to choose the new face in Aa.
- **Dictionaries** · Choose **Install…** and select a StarDict `.ifo`
  beside its matching `.idx`, `.dict` or `.dict.dz` and optional `.syn`. Press **D** in a
  book to look up a word. Press **D** again to switch sources. See the
  [dictionary guide](docs/dictionaries.md#desktop-configuration) for limits.
- **Reopen the last book at launch** · Turn this on and quit with a book
  open. Sinopia verifies the edition and loads your latest saved position.
  Returning to the shelf or Welcome clears the target. Turning the option
  off removes the `reopen-v1` record. It is off by default.

A file opened from Finder takes priority. If the remembered file is
missing, unreadable, replaced or a text file over 16 MiB, the app stays
on your library or Welcome. You can still open a larger text file directly.

With VoiceOver, interact with the Library group and press a book button
with **VO-Space**. The reading group contains the visible text in page
order. The selected paragraph contains the current reading position.
Use **Previous page** and **Next page** in the VoiceOver Actions menu
(**VO-Command-Space**) on the shelf or in a book. Text across a page
break is exposed one page at a time.

Press **⌘F** to search. Type in the focused field and press a result with
**VO-Space**. In a book, **T** opens Contents and **D** opens lookup.
Interact with each group to read the choices, definition or preview.
Press **N** to edit a note and **M** to review saved passages. You can
export from that list or from the library Notebook with **⇧⌘E**.
If a save fails on exit, choose **Retry save** or **Keep reading** to
preserve the position while you fix the problem. Device reviews expose
both positions and the available decisions. In native recovery sheets,
review the affected books before confirming a restore.

### Command-line installation

With Rust installed, install Sinopia 0.1.0 from crates.io and open an EPUB.

```sh
cargo install sinopia --version 0.1.0 --locked
sinopia book.epub
```

See the [v0.1.0 GitHub release](https://github.com/jfmyers9/sinopia/releases/tag/v0.1.0) for release notes.

## Read in the browser

Run these setup commands once from the repository root using the pinned Rust toolchain.
The CLI version must match the binding crate in `platforms/web/Cargo.toml`.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.129 --locked --root target/web-tools
```

Build the static site and serve it over HTTP.

```sh
./platforms/web/build.sh
python3 -m http.server 8044 --bind 127.0.0.1 --directory target/web
```

Open the [EPUB sample](http://127.0.0.1:8044/?sample=epub) or the
[plain text sample](http://127.0.0.1:8044/). Choose **Open file** or drop
a local EPUB or UTF-8 text file onto the page. Files stay in the browser.
Use the arrow keys, page buttons, taps on either side of the text or swipes
to turn pages. Use the EPUB chapter menu to jump directly to a chapter.
The page count, percentage and slider apply to the current chapter. The
slider becomes available after indexing.

| Control | What it does |
| --- | --- |
| **Library** or **L** | Choose **Add current book** to keep a local copy. Select a saved book to reopen it. Search, filter and sort saved books or toggle Favourite and Finished. Removing a copy keeps its progress and marks. |
| **Aa** | Choose a face, size, spacing and page color. Advanced layout includes individual margins, paragraph spacing, indent, weight, alignment and hyphenation. Enable separate settings for a book to override your defaults. Turn it off to return to the defaults. |
| **Aa → Download reading position** | [Transfer the current EPUB passage](platforms/web/README.md) to the Kindle simulator or the ESP32-S3 reader's microSD card. |
| **Statistics** or **S** | See active time, turns and a seven-day summary for this book. Hidden tabs and open menus pause the timer. |
| **Dictionary** or **D** | Choose matching StarDict `.ifo`, `.idx` and `.dict` files together. Switch among [up to four tab-local sets](platforms/web/README.md#look-up-words-in-local-dictionaries), pick a word and select **Look up**. |

Press **Escape** to return to the page. Reloading opens the sample.
Reopen a saved book from the library or select the original file again.
The library uses IndexedDB for up to 64 books and 256 MiB of files,
subject to browser quota. Progress, preferences and the most recent
64 sessions per book use local storage. Clearing site data removes these
copies and records. Keep original files elsewhere.

Rebuild after editing Rust or web assets. The files in `target/web` can be
served together from any static directory with the `application/wasm` MIME
type. To compare the compiled module with the desktop renderer, run
`node --test platforms/web/*.test.mjs` after building (Node 22.7+).

To run the browser end-to-end tests, build the web site as above and run
these commands from the repository root. Playwright serves `target/web`
and runs the reader in Chromium at wide and narrow viewport sizes.

```sh
npm --prefix platforms/web/e2e ci
npm --prefix platforms/web/e2e exec -- playwright install --only-shell chromium
npm --prefix platforms/web/e2e test
```

The tests reopen a renamed EPUB after a reload, check the saved passage
and canvas, exercise the library, statistics and local dictionary, and
verify that a damaged file leaves the open book readable.
CI saves screenshots and traces when a test fails.

## Read on desktop

Install Rust with rustup. From the repository root, try the included short
story or pass a path to your own EPUB or plain text file.

```sh
cargo run --locked
cargo run --locked -- examples
cargo run --locked -- examples/the-tide-clock.epub
cargo run --locked -- --epub examples/the-tide-clock.epub --chapter 2
cargo run --locked -- examples/the-tide-clock.txt
cargo run --locked -- --text examples/the-tide-clock.txt --font-size 28 --page 2
cargo run --locked --no-default-features -- examples/the-tide-clock.txt --page 2 --output target/page.pgm
```

Running `sinopia` with no arguments opens your remembered library folder
(`library-v1` in `SINOPIA_SETTINGS_DIR`), or shows the welcome launcher to pick
a library folder, open a book or open calibration cards. You can also drag and
drop a folder, EPUB or UTF-8 text file onto the window at any time; dropping or
switching a folder remembers it without clobbering explicit CLI directory runs.

Turn pages with **←** and **→**, the scroll wheel or trackpad, horizontal swipes
or a tap on the left or right third of the page. In the middle third, tap the
center for Aa, the top for statistics or the bottom to return to the folder.
Hold a word to look it up. In a folder, click a cover or row to read.
The **…** at the top right opens library options, including **Switch
library folder…**. In a fixed panel preview tap the heading or footer.
Search accepts keyboard text. **Esc** closes a panel, returns to the
library or quits. Resizing reflows the page at native display scale while preserving your passage; pass `--profile` or `--frame-budget` to lock a fixed e-ink panel preview instead. The window title shows the page within the current EPUB chapter.
Use `--chapter N` to jump directly to a linear XHTML spine item. Use
`--page N` for a page across the whole book. Sinopia reuses available
chapter indexes and paginates the remaining text as needed. Both start at 1. Pagination depends on the font, size and profile.

The bundled fonts are Liberation Serif (default) and Liberation Sans.
Use `--typeface serif` or `--typeface sans` to choose one. For a custom
outline font use `--font path/to/font.ttf`. The default em
size is 24 panel pixels on X4 Pro and the ESP32-S3 reader, 42 on PW5 and 44 on PW6.

### Desktop library

**Reopen a book from Finder.** Use **File → Open Recent** on Mac to
resume an EPUB or text file even if it lives outside the library. This
menu uses macOS recent documents and respects your Mac's history settings.
**Clear Menu** clears that menu. Your shelf, saved passages and marks
stay intact. If the original is unavailable, reconnect its drive or
open the file at its new location.

**Keep a copy.** While reading, choose **File → Add Book to Library…**
(⌥⌘A). Choose a destination if you haven't set up a library yet. Sinopia
checks the open book, copies it into the main folder and leaves the
original open at the same passage. Use **⌘[** to return to the shelf.
The copy shares the original's reading position. Identical files in the
main folder are reused. A different book with the same filename gets a
separate name. A different EPUB archive with the same reading key needs
manual review. Add Book accepts files up to 64 MiB. It counts EPUB and
TXT files in the main folder, including hidden copies. A folder with
16,384 books can still reuse an identical visible copy. The window
shows how many entries have been checked. Choose **File → Cancel Adding
Book** to stop before the new copy is published.

**Watch folders without copying.** The shelf checks the main folder
automatically. Choose **Library → Watch Folder…** to include another
folder, or **… → Watched folders** on the resizable shelf. Each library
remembers up to 16 additional folders. **Include Subfolders** applies
to all of them, including the main folder. It starts off. Scanning skips
symlinks and hidden subfolders. **Stop Watching Folder** removes that
source from the shelf and leaves its files in place. A book may still
appear through another watched folder. The main folder and all watched
folders share limits of 16,384 book files, 4,096 folders and 16 MiB of
paths. If a scan exceeds one of these limits, narrow the watched folders
or turn off **Include Subfolders** and rescan. The previous complete
shelf stays available. If another window changed the watched folders,
reopen the library before editing them. Sinopia preserves the saved
folder list when it cannot read or verify it.

Changes refresh in batches while the shelf is visible and idle. Return
from reading or close a panel to pick up changes. Use **⌘R** on the Mac
shelf to rescan immediately, for example after replacing a file while
preserving its timestamps.

The resizable window opens in a grid and remembers your choice of grid
or list. **Continue Reading** shows available books you’ve opened and
haven’t marked finished, including titles beyond the 64 most recent.
It checks for older saved positions in the background. **All** clears
the filters. Click **Recent** to cycle through recent, title and author
order. Type a title, author or filename to narrow a shelf or collection.
Matches appear in batches. Press **Esc** to clear the search.

When the shelf groups multiple copies of one book, you can search by
any of their filenames. If the first copy disappears, the shelf and
Notebook try another copy and verify its identity before opening it.

Right-click a book, hold it or click its **…** to open **Book details**.
See its cover, author, filename, format, size and saved passage when
available. Progress estimates the fraction of text before the saved
position. **Mark finished** displays 100% and keeps your reading place.
The library uses a title jacket when an embedded cover is unavailable.
Large books and unverified saves may have no percentage.

Choose **Edit collections** in Book details to add or remove the book.
**New collection** here includes that book. To start an empty collection,
use the shelf’s **Collections** tab. Click **…** beside a collection to
rename or delete it. Deleting a collection leaves books and progress
intact. Collections are local to this desktop profile. The count includes
members in other folders, while the shelf shows books in the current library.

### Reader exchange

In the Desktop library, select an EPUB and press **⌘E** on Mac or **E**
in a resizable window. **Library → Exchange with Reader…** works offline.
It uses Sinopia’s files on the X4 Pro or Kindle extension. It cannot read
Amazon’s Kindle library or synchronize Amazon reading positions.

1. Close Sinopia on the other reader before mounting its storage. An
   offline copy works too. Changes then stay in that copy.
2. Choose the X4 Pro card’s `Sinopia` folder or the Kindle extension’s
   `extensions/sinopia/state` folder. Desktop remembers one folder per
   reader locally. On later visits, use **Reconnect**. Reselect the
   folder if a remount changed its identity. **Forget saved path** removes
   the shortcut and leaves the files intact.
3. Use **Transfer EPUBs** if the book is missing. Send the selected
   EPUB, send missing books or receive missing books. Check the proposed
   destination and counts. **Choose books** lets you include or skip
   individual titles. Go back and choose **Copy** to confirm.
   Desktop prepares oversized JPEG or PNG covers for the X4 Pro as separate
   images that fit 480 × 800 pixels and 384 KiB. The X4 Pro uses them in
   Library, Home and Book cover sleep mode. Both copies of the EPUB retain
   their original bytes.
4. Open **Compare reading positions** for the selected Desktop EPUB.
   Check the chapter, excerpt and percentage on each side. Choose which
   position to use, or keep both unchanged. A position received on
   Desktop appears in Continue Reading. Open the book to resume there.
5. Review **Bookmarks and highlights** and **Review reading statistics**
   separately. Use **Back** to return to the reader choices. Eject
   mounted storage after the last transfer finishes.

Selecting a folder never writes to the reader. Each transfer needs a
separate action. Use the same EPUB edition everywhere. Exchanging
positions or marks works with a state-only backup and does not install
the corresponding book. A changed or damaged save needs a new review.
If Desktop has a pending recovery, reopen that book and retry saving
first. If the card has an interrupted save, recover it on the X4 Pro
before exchanging positions.

**Books.** On X4 Pro the transfer checks `Books` beside `Sinopia` and
`Sinopia/Books`. It uses the first existing folder in that order or
creates `Sinopia/Books` on confirmation. Kindle requires the extension’s
`books` directory beside `state`. Reader folders are scanned one level
deep. Desktop checks the main folder and all watched folders, including
nested books when **Include Subfolders** is on. Each edition is offered
once. Sends report any watched folders skipped because they were offline.
Reconnect those folders before receiving books so Desktop can check for
duplicates. Received books go into the main folder. New copies retain the
original bytes under a portable book-ID filename. Existing files are
never replaced. Matching content is counted as unchanged. Different
archives with the same book ID, damaged books and books that exceed
the reader limits are rejected. **Back** requests cancellation. Completed
files remain available and can be skipped by the next review.

**Passages.** Merge both ways or copy new marks in one direction.
A bookmark and highlight at the same start count separately. Matching
ranges keep their captions. Desktop remembers which passages were shared
with this folder after a confirmed exchange. If one later disappears,
use **Review individual deletions…** to restore checked passages and
remove unchecked ones from both copies. Check the totals in **Review
choices…** before applying. You can also restore or delete the whole
group, or leave both copies unchanged. Personal notes stay on Desktop.

Confirm the shared passages again after upgrading from path-only history
or if the folder identity changes. In that first review a passage found
on only one side is treated as an addition. The exchange list
holds up to 32 marks per book. Choose which ones to include in the
[Desktop notebook](#desktop-notebook). On the Kindle extension, hold a saved passage or press Right
on it to review removal.

**Statistics.** Review all titles, including how many are new, updated,
unchanged or rejected, then import the reviewed changes. Press **S** on
the shelf for combined totals. Imports are cumulative and undated, so
the seven-day breakdown shows Desktop activity only. Keep using the same
reader choice for its backups. Desktop rejects a folder already credited
to the other reader and matching counters across slots. The files contain
no hardware ID. Two genuine readers with identical counters can be
rejected, and a moved copy with changed totals can evade detection.
Changes are committed per book. Repeat the review after an interruption.

**KOReader.** With networking enabled, **Local and KOReader positions**
shows the last confirmed passage for the signed-in account alongside
the local save. This is a cached comparison. Choose **Open KOReader
review** to check the server. [Automatic sync](docs/sync.md#sync-in-the-desktop-app)
remains optional.

### Illustrated EPUBs

Open [Northern Reach](examples/northern-reach.epub)
in Desktop to try the following controls.

1. Click the map or its **Map of the northern coast** description. Click a point to
   magnify it, then use the arrows to pan. Enter cycles through zoom levels
   up to 16×. Use **Fit** to see the whole map or **Done** to return.
   Viewing a map pauses reading time and leaves your position unchanged.
2. Click **tide table** to preview the footnote. Press **Esc** to close
   it without moving. Open it again and choose **Go to** or press **Enter**
   to read at the destination. Press **[** to return to the original
   passage or **]** to go forward again.
3. Press **T** and choose **Ridge Road**. It shares a chapter with
   **The harbour**. Each entry takes you to the named heading.

Press **P** or choose **Reading → Illustrations & Links** on macOS to
browse the chapter with the keyboard. The list includes packaged images
without descriptions. Use ↑ / ↓ and Enter to open an item. On a page
with a single illustration and no text, **P** opens the image directly.
Esc returns to the book.
In the viewer, Cmd/Ctrl and +, − or 0 zoom in, zoom out or fit the image.

Desktop fits up to four illustrations on a reading page. It supports
packaged JPEG and PNG images, raster layers in simple SVG wrappers and
static SVG diagrams in XHTML or packaged as images. Click a diagram to
enlarge it. The standard Desktop export includes the illustrations.
An explicit `--profile` uses the portable text layout for panel comparisons.

Illustrations can change page breaks. Text offsets, image descriptions
and highlights keep their original meaning. Desktop can reopen an
image-only XHTML chapter locally. Transferring a passage to a text reader
requires a position that maps to text in the book.

A note in a supplementary
XHTML file can be previewed even when it falls outside the book’s reading
order. Only passages in that order offer **Go to**. External links stay
offline. See [footnote controls on each platform](docs/parity.md#round-44--footnotes-and-internal-navigation).
Run `python3 examples/build-reference-epub.py` to rebuild the sample.

### Desktop notebook

1. Select text by dragging or press **V** to start with the first word.
   Use **Shift + ← / →** to extend or shrink the selection across pages
   in the same chapter. **H** saves a yellow highlight immediately.
2. Press **N** to annotate the selection. With no selection, **N** adds
   a note at your reading position. Type or paste your note, use **↑ / ↓**
   to choose yellow, green, blue or pink, and **Tab** to switch between
   **Local only** and **In exchange list**. Press **Enter** to save or
   **Esc** to cancel. **⌘U** clears the note field.
   Drag or hold **Shift** with **← / →** to select text. Add **Option**
   to move by word. Use **⌘A**, **⌘X**, **⌘C** and **⌘V** to select all,
   cut, copy and paste. **⌘Z** undoes edits and **⇧⌘Z** redoes them
   while the draft is open.
3. Press **M** for this book’s saved passages. **Tab** cycles through
   **All**, **Bookmarks** and **Highlights**. In a wide window, click a
   row to preview its excerpt, color, note and exchange status alongside
   the list. **↑ / ↓** selects a row and **← / →** changes pages.
   Press **N** to edit or **Enter** to go to the passage. **Delete** asks
   for confirmation. **Export all** includes the whole book’s notebook
   regardless of the current filter.
4. Return to the library and press **N**. Use **/** or **⌘F** to search by
   title, quotation, personal note, color or location. Choose a match with
   **↑ / ↓**, use **← / →** to read long passages and press **Enter** to
   open the book at that position. Books outside the current library
   remain searchable under their book IDs.
5. On macOS choose **File → Export Notebook…** or press **⇧⌘E**. Save a
   `.md` file with the matching passages, titles, chapter and byte
   locations, colors and private notes. Export from **M** for one book.
   Highlights saved by Desktop include the full quotation. For older or
   imported highlights, Sinopia tries to recover it from the matching
   book and labels any remaining short previews.

For large libraries, you can start typing while the Notebook loads.
Changing the search cancels the previous scan. Once it finishes, export
uses the matching passages you saw, even if the source notes change
later. Narrow the search if the matches exceed 512 MiB or 1,048,576
entries. Library exports run in the background. Follow the count in
Notebook and keep browsing the results. Press **Esc**, click **Stop
export** or choose **File → Cancel Notebook Export** to stop. Changing
the search or closing Notebook also cancels the export. Sinopia keeps
the previous file until the export succeeds. If another app changes
that file, choose a destination again. Exporting from the current book’s
**Saved Passages** still waits for the book’s quotations to be read.

Desktop saves up to 4,096 entries per book within an 8 MiB file. Quotes
can contain up to 64 KiB of normalized text and notes up to 4 KiB of
UTF-8. The first 32 marks are eligible for reader exchange by default.
Additional marks stay local. To swap a passage into a full list, edit
one of the 32, choose **Local only**, save, then edit the new passage.

Only a confirmed [reader exchange](#reader-exchange) transfers marks.
Devices receive the text positions and short captions. Notes, colors
and full quotations stay on this computer. Removing a previously shared
mark from the exchange list can appear as a deletion at the next review.

### Recover notes and back up reading data

On macOS, close the book and use the **File** menu from the library or
welcome screen. Wait for any progress upload to finish.

**Recover Notes…** checks for interrupted edits. You can also choose
**Recover…** when the library notebook reports unreadable books. Compare
the saved and interrupted versions with the current exchange list.
Conflicts appear first. Use **Previous** and **Next** to check each
passage. Sinopia suggests the version with more personal information,
preferring the interrupted edit when the two have equal detail.

- **Keep Saved** and **Keep Interrupted** retain the selected note, color
  and quotation. A missing shared mark stays private.
- **Use Mark Only** keeps just the current shared caption and position.
  **Remove** drops the passage from this Mac and its exchange list.
- **Review…** shows totals before **Recover Notes** applies the choices
  for that book. **Cancel** leaves the current book alone. Each confirmed
  recovery saves the originals under `progress/notebook-v1/recovered-…`
  and displays the actual folder path. Reader storage stays untouched.

Recovery needs a readable exchange list and at least one surviving
passage. The final report identifies unreadable books by ID. If the
files are too damaged, keep the originals and try an earlier backup.

**Back Up Reading Data…** saves a new `.sinopia-backup` file. The report
counts positions, notebooks, shared marks, library organization, history
and preferences, plus skipped items. **Keep this file private.** It is
unencrypted and includes personal notes and local paths. Save books and
any custom fonts and dictionaries separately. Accounts, credentials,
sync records, reader connections, caches and local rollback copies are
excluded. Keep a Markdown export as well if you want human-readable notes.

**Restore Reading Data…** checks a trusted backup before offering
**Restore**. For a new Mac account, start Sinopia and restore from the
welcome screen before opening a book or changing settings. The destination
must be empty of reading data or contain only identical records from the
backup. Conflicts block the restore. If interrupted, review the same
archive again to finish. Quit and reopen Sinopia to load the restored
profile. Reconnect folders if their paths changed, reinstall resources
and sign in separately. Pending position recovery still requires the
original progress folder path.

### Desktop controls

| Key | Action |
| --- | --- |
| Arrows / Enter | Move through covers and open the selection. In list view use ↑ / ↓ to select and ← / → to page. Page Up / Down changes pages in either view. |
| 1 / 2 / G | Grid / list / toggle the layout in a resizable window. |
| I / J / U on the shelf | Book details / collections / Continue Reading. In Collections use → on a name to rename or delete it. |
| Tab / R | Cycle sort order / rescan the folder and refresh previews. |
| / | Search the folder. Enter or Tab returns focus to the results. Ctrl+U or Cmd+U clears the field. Esc clears the search. |
| F / V | F toggles a favourite. V filters by favourites. |
| X / C | X toggles Finished. C filters by finished books. Combine with V and search to narrow the list. |
| A | Open typography. Use ↑ / ↓ to focus a setting, ← / → to adjust it, then Enter to apply or Esc to cancel. |
| L | Open Advanced Typography. Use ↑ / ↓ to choose a row, ← / → to change a value and Enter to apply. |
| J while reading | Go to a book page, chapter page or percentage. In an EPUB, `5:3` means chapter 5, page 3. Enter confirms and Esc cancels. |
| / while reading | Find text across chapters. ↑ / ↓ selects a result, Page Up / Down skips a screen, Enter opens it, Esc cancels. G goes to the next match. |
| N | On the shelf open the notebook. In the reader or Saved Passages add or edit a note. |
| B / M | Toggle a bookmark / open saved passages. Tab changes the filter. Enter opens the selected passage. A click opens it directly in compact windows. Press Delete or Backspace then Enter to remove it. |
| Drag across words / V | Select text on the page. V starts at the first word. Move with arrows, extend with Shift + ← / → and clear with Esc. |
| Cmd/Ctrl+C / H | Copy the selection / save a highlight. On macOS the footer also offers both actions. |
| [ / ] | Go back / forward after following a link or jumping to a page, percentage, heading, match or saved passage. |
| P | Show illustrations, footnotes and links in the current chapter. |
| T | Open the table of contents. Use ↑ / ↓ to choose a destination, ← / → to change pages, Enter to jump, or T or Esc to close. |
| Cmd/Ctrl + +/= / - / 0 | While reading, increase or decrease font size by 2 px, or reset to the default size while preserving your reading position and saving typography. |
| Scroll wheel / trackpad | Turn reading pages or library pages cleanly (ignored while searching or dragging). |
| Drag and drop | Drop a folder to switch and remember your library, or drop an EPUB/TXT file to open it directly. |
| S | Show [reading statistics](#reading-statistics) for this book or, from the folder, all saved books. Set `SINOPIA_STATISTICS_DIR` to an empty string to keep history in memory only. |
| D | Look up the selected word. With no selection, choose a word with the arrows and press Enter. Enter returns to the word. D switches sources and Esc closes. [Configure one dictionary or up to eight in search order](docs/dictionaries.md#desktop-configuration). |
| O | Open **OPDS catalog** (requires the `networking` feature) from a library or while reading to browse, search and download EPUBs from any OPDS 1 Atom feed into your library folder. Also reachable from Library options (**OPDS catalog…**). Feed URL is saved in `SINOPIA_SETTINGS_DIR/opds.url`; optional Basic Auth logins remain in memory only. Includes an optional 1-step **Quick setup: BookOrbit…** preset. |
| K | Open [KOReader Sync](docs/sync.md#sync-in-the-desktop-app) for Standard KOSync or BookOrbit. Review an EPUB, sign in or enable automatic progress sync. Requires the `networking` feature. |

### Navigation and lookup

Find ignores case and collapses whitespace. Queries can use up to 256 UTF-8
bytes. Desktop matches “café” whether the accent is part of the letter
or stored separately. “Cafe” still has a different spelling. The result
selects the book’s original text for copying or highlighting.
Keep moving through results
to load more. For example, “Match 256 of 256+” means there are more results.
Next and Previous wrap at the ends of the book. Going backwards across
batches can take a moment on a long book. Esc cancels a pending search.

Choose **Reading → Go to Page or Percentage…** on Mac or press **J** while
reading. In an EPUB the Mac sheet starts on **Chapter page**, the same
unit as the footer. Typing the current page again keeps your exact spot.

| Destination | What to enter |
| --- | --- |
| Page in this chapter | Choose **Chapter page** and enter `3`, or type `c3` in the keyboard panel. |
| Page in another chapter | Type `5:3` for chapter 5, page 3. |
| Page from the start of the book | Choose **Book page** and enter `12`. The keyboard panel uses book pages for bare numbers. |
| Percentage of the text | Enter `72%` or choose **Percentage** and enter `72`. Whole numbers from 0 to 100 are valid. |

Page counts start at 1 and can change with text size and window width.
Percentages follow the text across chapters. Use **[** to return to
your original passage even after resizing.
The last 32 jumps stay available until you close the book. Page turns leave
that history alone.

Drag over a word and press **D** or choose **Look Up** in the Mac footer.
For several selected words, Sinopia uses the word where you finished
dragging or extending the selection. While the dictionaries load you can
press **Esc** to cancel, change the word or switch sources. A late
definition cannot replace a newer selection.

The progress folder holds private records in `notebook-v1` and the
device-compatible exchange list in `annotations`. Highlights follow the
passage through font changes and reopening.

Press **A** for basic typography or **L** for advanced layout. The desktop
window previews the current passage beside the controls in a wide window and
above them at the initial portrait size. Small windows keep the compact menu.
Use the mouse or arrow keys to adjust the draft. The preview uses a short
plain-text excerpt, so illustrations and publisher styling can differ on the
actual page.

In **Advanced Typography**, choose **Defaults** or **This book** on the
first row. Adjust each margin, paragraph gap, indent, weight, alignment
and hyphenation. Applying **This book** also saves its current Aa settings.
Later Aa edits then apply to that book. Choose **Use reading defaults**
and apply to remove the override. **Esc** discards pending changes.
Settings live in `layout-v1` under the settings folder or its
`books/<BookId>` subfolder. The older `--book-settings` flag still works
with separate basic Aa records when supplied on launch.

```sh
cargo run --locked -- --book-settings examples
cargo run --locked -- --typeface sans --font-size 26 --margin 28 --line-gap 8 examples/the-tide-clock.epub
```

Use `SINOPIA_SETTINGS_DIR` to choose a settings directory. Put TTF or OTF
files in its `fonts` subdirectory before launching. Command-line typography
overrides apply to this run until you save them in Aa. Headless exports
ignore stored typography and do not record reading activity.

You can also set the advanced options on the command line. Explicit flags
override the saved values for this run. Applying changes in the editor
saves the resulting settings.

```sh
cargo run --locked -- --profile x4-pro --margin-left 24 --margin-right 24 --margin-top 28 --margin-bottom 54 --paragraph-gap 6 --indent 12 --bold --hyphenate --justify examples/the-tide-clock.epub
```

The [daily X4 simulator](docs/simulator.md#try-the-x4-pro-daily-firmware-controls)
also offers the cover grid, bookmarks, highlights and reading tap zones.

### Preview 1-bit text

The desktop simulator defaults to antialiased Gray8. Pass
`--pixel-format mono1` to draw directly into a packed black-and-white
frame. An X4 Pro frame then uses 48,000 bytes, saving 336,000 bytes.
Switching formats preserves wrapping, page breaks and saved positions.

```sh
cargo run --locked -- --profile x4-pro --pixel-format mono1 --frame-budget 48000 examples/the-tide-clock.epub
```

## Local reading progress

Sinopia saves your place when you turn a page or jump within a book.
Reopen the book to resume at the same passage, even after changing the font
or display size. A renamed copy with the same content shares the position.
Editing the text can give the book a new identity.

- **Desktop** saves a small file per book. Set `SINOPIA_PROGRESS_DIR` to
  choose a directory. Otherwise Sinopia uses `$XDG_STATE_HOME/sinopia/progress`
  when set, then `~/Library/Application Support/Sinopia/progress` on macOS or
  `~/.local/state/sinopia/progress` elsewhere. In a window, `--page` or
  `--chapter` sets a new saved starting point. Use `--page 1` to start over.
  Sinopia also reads progress from the previous Rustle directory and honors
  `RUSTLE_PROGRESS_DIR` as a fallback. PGM exports ignore progress.
- **Web** stores a book identifier and position in this site's `localStorage`.
  Use the same browser profile, hostname and port to resume, including when
  upgrading from Rustle. Clearing site data removes these records.

### Recover a Desktop position

If you see **Position unsaved**, you can keep reading. Check that the
progress folder is available and writable. Press **R** or choose
**File → Retry Saving Position** (⌘S on Mac). Sinopia retries temporary
write failures after one second and again three seconds later. Turning
another page updates the pending passage. A retry never counts as a turn.

Returning to the shelf, opening another book or quitting normally tries
once more. If that fails, choose **Retry save**, **Keep reading** or
**Leave without saving**. Escape keeps the book open. A conflicting or
damaged record is protected. If another copy of Sinopia saved a different
passage, leave without saving and reopen to use that copy’s position.

After a temporary write failure, Sinopia tries to keep a small recovery
record under `recovery-v1` in its state folder. It contains a book ID,
positions and a checksum. After an interruption, reopen the same book
with the same progress directory. Sinopia retries only if the previous
save still matches and the passage can be displayed. If both locations
are unwritable, only the open window holds the new position.

Reading stays local by default. To pick up an EPUB from KOReader,
open **BookOrbit → Read with sync** in the simulator and choose the
same file. If both readers have different saves, use **Review KOReader
sync** to compare the passages. On Web, choose **Reading settings →
KOReader Sync** on a trusted BookOrbit HTTPS site. On Desktop, press
**K** and choose **Set sync server** or **Use BookOrbit**. Sign in
and choose **Review** for a single comparison. To enable [automatic
sync](docs/sync.md#sync-in-the-desktop-app) across Mac launches, first
remember the server, then **Save login in Keychain**, then turn on
**Automatic sync**. The next EPUB you open will check for progress.
For a title with several EPUB copies, choose the file used on the
other reader. BookOrbit transfers progress without a cable. Use the
same KOReader account and EPUB on each reader. After an interruption,
choose **K → [Pending sync](docs/sync.md#recover-an-interrupted-upload)**
in the library to retry one or all saved positions. Supported EPUB
locations work without a mapping file. [Try a disposable server](docs/bookorbit.md#try-it-without-an-account).

On Desktop, use [`sinopia --opds URL DIRECTORY`](docs/networking.md)
to browse, search supported catalogs and import EPUBs into an existing folder.
Use [`--opds-device URL DIRECTORY`](docs/networking.md#stage-an-epub-for-kindle-or-the-esp32-s3-reader)
to check the book with the embedded reader before saving it for transfer.
If storage is unavailable, you can continue reading. When older EPUB saves
exist, opening a book without a new save can require a one-time scan of its
chapters to recover the old position. Subsequent opens use the new key.
The updated sample EPUB has a new book identity because its author credit changed.

## Local EPUB cache

Sinopia caches normalized text, heading styles and page indexes as you read.
Reopening the same EPUB can jump directly to cached passages. A different
font or screen size reuses the text and calculates new page breaks. You
still need the original EPUB. Clearing the cache leaves your progress intact.

- **Desktop** enables caching in the window by default. The file
  `sinopia-epub-v1.cache` uses up to 48.75 MiB in `$XDG_CACHE_HOME/sinopia`,
  `~/Library/Caches/sinopia` on macOS or `~/.cache/sinopia` elsewhere.
  Set `SINOPIA_CACHE_DIR` to choose a directory, including for headless
  exports. Set it to an empty string to disable caching. Close the reader
  and delete the cache file to clear it. `RUSTLE_CACHE_DIR` still works as a
  fallback.
- **Web** keeps a bounded cache in memory by default. Under **Aa**, enable
  **Cache EPUB text on this device** to retain text between visits in
  localStorage. Turning it off clears this site's saved cache entries.

Cached text is readable on the device. Sinopia skips missing or damaged
records and continues from the original file. Cache capacity is shared
across books, so older passages can be evicted.

## Reading support

The reader wraps left-to-right text with one selected face at a time. Plain text preserves line
breaks and blank lines and treats a tab as four spaces. Use one logical line
per paragraph for reflow.

Sinopia reads the text of reflowable EPUB 2 and 3 books with UTF-8 or byte-order-marked UTF-16 XHTML.
Each XHTML document in the linear reading order counts as a chapter.
Empty documents keep their number and are skipped during page turns.
Desktop uses the publisher’s EPUB 3 navigation or EPUB 2 NCX entries
when available. The chapter list remains available as a fallback.
The reader enlarges headings, separates paragraphs, shows list bullets and
uses image descriptions when available. Run `python3 examples/build-epub.py`
to rebuild the included three-chapter book.

The reader honors emphasis, strong text, superscripts and subscripts.
It reads `font-style`, `font-weight`, super/subscript `vertical-align` and
block `text-align` from inline declarations, head styles and local EPUB
stylesheets. Simple element, class and ID selectors can be combined.

The shared EPUB renderer also reads `text-indent`, vertical margins and
padding, including shorthand and logical block sides. It accepts zero and
nonnegative px, pt, em and rem lengths. Negative lengths and percentage-based
vertical spacing are unsupported. Adjacent block spacing uses the larger gap.
Lengths are bounded to keep small screens usable. Empty paragraphs,
repeated line breaks and section boundaries retain a visual break without
changing the text used for saved positions. On the X4 Pro, **Advanced
layout → Indent → Auto** adds one em to ordinary paragraphs without a
publisher rule. **Book spacing** controls the CSS spacing and indent rules.

On macOS, Core Text supplies missing glyphs and shapes complex runs
within a line. See [illustrations and internal links](#illustrated-epubs)
for diagram and footnote controls.

Limitations include advanced CSS, publisher fonts, fixed-layout spreads,
vertical writing and paragraph-level bidirectional layout. Sinopia
cannot open DRM-protected books.

Desktop reads selected ZIP entries from disk. The browser
keeps the compressed archive in WASM memory. Both stream EPUB chapters
in 4 KiB blocks and keep the visible page plus a sliding text window.
A cache miss beyond that window can require decoding from the start of
the chapter. Sinopia checks the ZIP checksum when decoding reaches the end
of each chapter.

The default safety limit is 8 MiB per expanded XHTML document. Adjust it with
`--chapter-limit BYTES` on desktop or the optional second argument to
`new EpubBook(bytes, chapterLimit)` in the web adapter. The streaming
reader also limits individual markup tokens to 8 KiB and normalized text
on a page to 32 KiB. These limits apply independently of chapter size.

### Test an EPUB against embedded limits

Use `Publication::with_limits(source, EpubLimits::embedded())` on a device
or pass `--embedded-limits` to the desktop simulator. Panel selection and
the frame budget are independent. Desktop and web use the default limits
unless the host opts in.

```sh
cargo run --locked -- --embedded-limits --pixel-format mono1 --frame-budget 48000 examples/the-tide-clock.epub
cargo bench --locked -p sinopia --no-default-features --bench memory
```

The benchmark uses Python 3 to generate disposable EPUBs and measures peak
live Rust heap on the host. See [memory limits](docs/architecture.md#memory-limits)
for the limits, measurement boundaries and remaining device checks.

## Calibrate the display

Pass `--card cover` or `--card resolution` (or choose **Calibration cards** from
the welcome launcher) to switch between the cover and resolution cards with
arrow keys, clicks or scrolling. Inspect single-pixel patterns at the original
size or export the image.

```sh
cargo run --locked -- --card cover
cargo run --locked -- --profile pw6 --card resolution
cargo run --locked --no-default-features -- --profile x4-pro --frame-budget 384000 --output target/cover.pgm
cargo run --locked --no-default-features -- --profile waveshare --card resolution --output target/lines.pgm
```

The headless build omits the window dependencies. Output is binary PGM
(P5, maximum value 255). Pass `--output -` to stream it to stdout.
Mono1 exports expand one row at a time to black and white PGM samples.

| Profile | Simulated geometry | Gray8 bytes | Mono1 bytes |
| --- | --- | ---: | ---: |
| `x4-pro` (default) | 480 × 800 | 384,000 | 48,000 |
| `waveshare` | 800 × 480 | 384,000 | 48,000 |
| `pw5` (Paperwhite 11th gen) | 1236 × 1648 | 2,036,928 | 255,440 |
| `pw6` (Paperwhite 12th gen) | 1264 × 1680 | 2,123,520 | 265,440 |

Profiles set geometry and default text size. The simulator does not model
panel waveforms, ghosting, touch controllers or timing. The optional frame budget caps the
pixel payload before allocation. It excludes allocator overhead, OS window
buffers and the rest of the program.

## Verify the ESP32-S3 sample

Run `python3 platforms/esp32/verify.py` with stable Rust to compare the
host build of the adapter with the desktop simulator. The [firmware guide](platforms/esp32/README.md)
covers the headless QEMU build, [ESP32-S3 reader buttons and calibration](platforms/esp32/README.md#full-refresh-on-the-waveshare-esp32-s3-epaper-397)
and checking each 48,000-byte frame from UART against desktop.

## Develop

Rustup selects the same [pinned toolchain](rust-toolchain.toml) for local
development and CI. Run the CI checks from the repository root before
merging changes.

```sh
cargo fmt --all --check
cargo fmt --manifest-path platforms/esp32/firmware/Cargo.toml --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo test --locked --workspace --no-default-features
cargo test --locked -p sinopia-reader --all-features
cargo test --locked -p sinopia-esp32 --features sdcard
cargo test --locked -p sinopia-kindle --features filesystem
python3 platforms/esp32/verify.py
python3 platforms/kindle/verify.py
rustup target add thumbv7em-none-eabi
cargo check --locked -p sinopia-core -p sinopia-reader -p sinopia-storage -p sinopia-statistics -p sinopia-esp32 -p sinopia-kindle --target thumbv7em-none-eabi
cargo check --locked -p sinopia-reader --all-features --target thumbv7em-none-eabi
```

- [sinopia-core](crates/sinopia-core/src/lib.rs) holds the platform contracts,
  Gray8 and Mono1 frames, EPUB loader, text reader and calibration views. It uses `no_std` with `alloc`.
- [sinopia-reader](crates/sinopia-reader/src/lib.rs) coordinates redraws,
  progress saves, visibility events and indexing budgets across hosts.
- [sinopia-statistics](crates/sinopia-statistics/src/lib.rs) records reading
  sessions and computes per-book totals and seven-day summaries.
- [sinopia-device](crates/sinopia-device/src/lib.rs) shares the reading
  tools, statistics checkpoints and StarDict files across filesystem hosts.
- [sinopia-storage](crates/sinopia-storage/src/lib.rs) provides reusable filesystem,
  browser and memory adapters. The memory store works with `no_std` and `alloc`.
- [sinopia-web](platforms/web/src/lib.rs) exposes the shared engine through
  WASM. The [browser host](platforms/web/public/reader.js) handles input and Canvas.
- [sinopia](platforms/desktop/src/main.rs) runs the native window
  or exports a frame without opening a window.
- [sinopia-kindle](platforms/kindle/src/lib.rs) drives the Paperwhite
  simulator and an optional foreground reader with FBInk and touch input.
- [sinopia-esp32](platforms/esp32/src/lib.rs) runs the sample with embedded
  limits. The [ESP-IDF host](platforms/esp32/firmware/src/main.rs) checks
  memory placement and records heap and stack usage.
- [Architecture and validation](docs/architecture.md) records the choices,
  deferred dependencies and next hardware tests.

## License

Sinopia is available under the [MIT License](LICENSE). The bundled Liberation
Serif and Liberation Sans Regular 2.1.5 fonts are available under the
[SIL Open Font License 1.1](crates/sinopia-fonts/fonts/LICENSE).
