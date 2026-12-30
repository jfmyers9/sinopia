# Paperwhite reader

For a PW5 with KMC and KOReader, see the [no-framework package](device/PW5.md).
The [build and staging guide](device/README.md) also covers an external
foreground launcher on PW5 and PW6.
The normal adapter and offline verifier require no device.

## Connected PW5 package

The no-framework package enables [BookOrbit and powerd](device/PW5.md#sleep-and-wake).
The optional `bookorbit` feature keeps HTTP, rustls, Basic authentication
and the host KOSync client out of the base adapter and offline firmware.
The X4 Pro and PW5 share the OPDS parser, bounded body reader, EPUB validation,
exact KOSync review, wall-clock check and verified publication. Desktop shares
the HTTPS hostname policy. Kindle owns the installed proxy, touch setup,
private files and power events. See the [device build](device/README.md).

One worker runs one requested operation. Each HTTP exchange has a 25-second
deadline with no redirects. Cancellation is checked between protocol steps,
on each 8 KiB copy and during EPUB validation before publication. One feed
is bounded to 64 KiB and 128 entries. Downloads stage up to 32 MiB on disk.
The shared validator walks one page at a time, with a 48,000-byte mono frame,
16,384 page limit and 128 MiB charged read budget. These limits exclude
TLS buffers, publication metadata, decoding and allocator overhead.
A completed import reuses the existing five-book shelf scan and focus path.

Run `cargo test --locked -p sinopia-kindle --features bookorbit` for the
touch scenarios and local CONNECT/TLS fixture. The fixture uses Python 3,
OpenSSL and the desktop conformance peer. It uses no Tailscale account.
`python3 platforms/kindle/verify.py` also drives standby and wake through
the staged host using synthetic power events and padded display memory.

## Touch interface

Both native launchers use the portrait [touch controls](device/PW5.md#read-and-exit).
Preview the same UI in the desktop simulator with a disposable card.

```sh
SINOPIA_TOUCH_UI=1 cargo run --locked -p sinopia --no-default-features --features window --example simulator -- --device pw5 --root target/pw5-touch-demo --book examples/the-tide-clock.epub
```

Add `--script 'tap:600,250 tap:100,1590 back back back' --frames target/pw5-touch-frames`
to capture Home, reading, Contents and the return path in a new directory.
The original button fixtures keep the compact shelf and full-page geometry.
Only the native ARM host supplies clock and battery labels when available.

The shared session still owns visibility, navigation and progress writes.
The toolbar reserves 120 pixels during pagination. Chapter totals use at
most the first 64 pages of lookahead. The Home percentage cache is only
shown when both book ID and saved anchor match. The reader never restores
from that cache. Touch preferences use a separate small FAT record.

The touch Library combines **Continue reading**, **Favourites** and
**Finished** with recent order or filename order (ASCII case folded).
Returning Home restores the featured book and the original directory view.
Marks follow the book ID. Sorting preserves the exact selected path when
it is still visible. Finished books keep their reading positions.

The shared [device views](../../crates/sinopia-storage/src/library/shelf/views.rs)
stream the default shelf. An explicit sort or filter enumerates names once,
up to 512 EPUBs and 128 KiB of path data. A filter checks up to 32 publications
per tap, one at a time. Cancel drops the pending scan. The new view replaces
the old one only when ready. During a switch both views may hold bounded
path tables, plus ID and path references for each collection. These limits
exclude directory traversal, allocator overhead, EPUB parsing and thumbnails.

A shelf window retains at most five 336 × 480 Gray8 thumbnails (806,400
bytes). The synchronous window load tries one copy of each book, one
image at a time. The shared desktop decoder accepts up to 2 MiB encoded
and 3,145,728 pixels here, or up to 12 MiB of decoded output plus codec
scratch. Rejected images use a typeset jacket. Returning Home replays
the directory prefix at most once without decoding intermediate books.
Input resumes after presentation. Under Activity, All time scans at most
32 history directory entries per tap. Leave the tab to cancel. Weeks read
up to seven daily slots and months up to 31 in the same UTC log as X4.
Books keeps an independent five-file window with saved counters and no
extra thumbnails. A page change reads up to five EPUB metadata records and
their saved totals. Rewinding can replay a directory prefix. A tab change
releases that cursor and leaves the library filter and selection intact.

## Host verification

Run from the repository root with the locked dependencies available locally.

```sh
cargo test --locked -p sinopia-kindle
cargo test --locked -p sinopia-kindle --features filesystem
python3 platforms/kindle/verify.py
```

The verifier runs the [paperwhite example](examples/paperwhite.rs) offline
with *The Tide Clock* and desktop's Liberation Serif. It compares open,
next page and Aa +1 px against desktop PGM exports at matching settings,
checks that the Aa draft changed the display, then checks that reopening
with the same in-memory saves reproduces the applied frame exactly. For
Mono1 it unpacks rows independently and checks white padding. Desktop
caching is disabled. The example writes six raw frames to stdout.

The same verifier runs the library simulator over stdin on both Paperwhite
profiles. It opens a book, turns to a passage inside a chapter, enlarges the
type, returns to the shelf and quits. It renames the EPUB, puts a different
book at the old name, and launches a fresh process with the same state.
Reopening the renamed EPUB must preserve the exact passage anchor and match
the reflowed desktop reference pixel for pixel. The verifier marks the
second book in separate processes and checks all four combinations of
Favourite and Finished while preserving recents and progress. It then
turns a page in the second book and checks that fresh processes reproduce
the All books summary and restore the focused shelf row without changing
any saved records. With both readers closed, it replaces the renamed
book's position with a different interior passage saved by a separate
simulator process. Sync info must change on the same shelf row. The
verifier dismisses it, opens that book, checks the exact anchor, pixels
and history, then exits with two Back commands and no turn. This offline
fixture exercises the file handoff without contacting a service.
A second trace applies Liberation Sans with custom
margins and line gap, cancels a switch back to Serif and compares the
result with desktop. Desktop CI runs the verifier on Linux and macOS.
The long EPUB fixture includes right-aligned text with a superscript and
subscript. A [separate launch check](verify_device.py) runs automatically.
It exercises the staged shell command, simulated ARM32 contacts and a
stand-in FBInk executable against the same desktop references.

The dictionary check puts **ÉCOLE** and **Reader’s** on a saved page of
a temporary EPUB. It compares both slots' results for `école` and
`reader's` with frames from single dictionaries containing the exact
spellings. It also checks the selected word after a lookup, the original
page after dismissal, saved files while hidden, and recovery from a
damaged index. All fixtures are generated locally.

| Desktop preset | Pixels | Initial size | Gray8 bytes | Mono1 bytes |
| --- | --- | --- | --- | --- |
| pw5 | 1236 × 1648 | 42 px | 2,036,928 | 255,440 |
| pw6 | 1264 × 1680 | 44 px | 2,123,520 | 265,440 |

## Offline X4 Pro and Paperwhite handoff

Run the [round-trip test](verify_handoff.py) from the repository root.
The simulator requires the `window` feature. These scripts run headlessly.

```sh
cargo build --locked --offline -p sinopia --no-default-features --features window --bin sinopia --example simulator
python3 -B platforms/kindle/verify_handoff.py -v
```

Each profile gets two disposable virtual cards with the same *Tide Clock*
EPUB. The test transfers only the matching `.position` between runs. It
checks the source words, local type settings and turn counts, then compares
each resumed page to a desktop export at that reader's settings. It also
rejects displays and interrupts a staged copy before restarting. This tests
host file interoperability without a network connection or physical reader.

## Manual BookOrbit recovery on the host

Build the default simulator for the [manual review test](verify_bookorbit.py).
It uses a disposable [loopback peer](../../tests/conformance/bookorbit.py)
on `127.0.0.1` and synthetic credentials.

```sh
cargo build --locked --offline -p sinopia --bin sinopia --example simulator
python3 -B platforms/kindle/verify_bookorbit.py -v
```

On PW5 and PW6 the peer accepts the preview, then returns HTTP 401 on
confirmation. The test checks the original save and displayed page before
retrying. The retry must resolve the KOReader pointer to “need the other
key” despite an incorrect percentage. Enlarging the type by one pixel
moves the word to the next page. The offline host must reopen at the
same source byte with no extra turn. Each review uses only GET requests.

The same command checks setup cancellation and retry on independent cards.
The X4 Pro simulator remembers a catalog server while each Paperwhite
sets up a separate KOReader login, restarts, reads offline and forgets its
server. The test checks that passwords and login names stay out of logs
and card files, and that setup leaves each reader's save and turn count
intact. Each reader reaches its passage by turning pages. No saves are
copied in this check.

The desktop `x4-daily` host runs offline. The test uses the X4 Pro
simulator's BookOrbit setup between two Daily boots and compares the
resumed frames. The firmware Wi-Fi and provider form needs separate
verification.

## Paperwhite simulator gestures

The [desktop simulator](../../docs/simulator.md) sends logical framebuffer
gestures and buttons to `Library::run_inputs` on PW5 and PW6. Hosts classify
contacts before sending `Event::Touch`. Cancel contacts that span a refresh
or sleep before forwarding gestures. The adapter discards gestures received
during sleep and accepts the first fresh tap after a successful wake, even
at the same coordinates. The stdin example and command-only `Library::run`
remain available.

* Tap a visible book to open it or hold its row for actions. Tap an action
  to choose it. Swipe up or left to move to the next book, down or right
  for the previous book.
* Tap a footnote or internal link to preview it. This takes precedence over
  the page-turn zones. Tap outside the preview to dismiss it.
* Elsewhere, tap the left or right third to turn back or forward.
  Swipe left to advance or right to go back. In the middle third, tap
  the top quarter for Tools, the bottom quarter for the shelf or the
  center for Aa. A hold sends the word coordinates to the dictionary tool.
* In Aa, tap the left or right half of a setting to adjust it, then
  tap Apply or Cancel. Gestures on an open panel stay within that panel.

## Try the directory library

Use a dedicated, writable state directory. The example overwrites
`screen.pgm` there on every refresh. From the repository root, open the
bundled book, turn, visit both tools, increase size and return to the shelf.

```sh
state=$(mktemp -d)
printf '%s\n' select right up select back up down select back menu right select back back |
  cargo run --locked -p sinopia-kindle --features filesystem --example kindle_library -- pw5 examples "$state"
printf '%s\n' select |
  cargo run --locked -p sinopia-kindle --features filesystem --example kindle_library -- pw5 examples "$state"
```

The second run leaves the resumed page in `$state/screen.pgm`. Replace
`pw5` with `pw6` or `examples` with a local EPUB directory. For interactive
use, omit the pipe and enter one lowercase command per line. On the shelf,
`up`/`down` or `left`/`right` move focus, `select` opens and `back` exits.

### Shelf actions

On the shelf, `menu` opens actions for the focused book. Use `up` and
`down` to move, `select` to choose, and `back` or `menu` to dismiss.
Enter each command on its own line.

| From the shelf | Result |
| --- | --- |
| `menu select` | Toggle Favourite and return to the same row. |
| `menu down select` | Toggle Finished and return to the same row. |
| `menu down down select` | Show Statistics without starting a reading session. |
| `menu down down down down down down select` | Show All books for this state directory. |
| `menu down down down down down down down select` | Show Sync info for the focused book. |

**Sync info** reports the local book ID, zero-based chapter and byte
offset in normalized chapter text. It can also report a missing or
damaged save. It reads the local record without opening the EPUB,
validating the passage or contacting a service. Press `back`, `menu` or
`select` to dismiss it and keep the same shelf row.

**All books** combines saved sessions, turns and active reading time
across book histories in `$state/statistics/`. A rename or a second copy
of the same book shares its history. Each `select` scans up to 16 directory
entries, including unrelated files. Press `select` again if prompted.
Each batch runs synchronously. Between batches or after a result or
error, `back` or `menu` returns to the same shelf row. The reader stays
hidden throughout, so browsing the summary records no turns or reading time.

Choose **Next favourite**, **Next finished** or **Next unfinished** to
move to another book with that status. The search wraps once. Select
**Continue** to check another window of up to five files, or use `back`
to cancel and keep the current row.

Marks are independent and follow the publication ID across copies and
renames. Repeat either toggle to undo it. The shelf shows marks in place
of Saved until both are cleared. Actions leave progress, typography and
recent order alone. A successful toggle saves before the shelf redraws.
A storage failure displays a message that you can dismiss with `back`.

### Reading controls

On a reading page, `left` and `right` turn pages. Use `menu` for Aa and
`up` for reading tools. Inside tools, use `up` and `down` to move and
`select` to choose. Statistics is first, Dictionary second and Back last.
In Statistics, press `down` to see turns and active time for this
session and average session time for the book. Press `up` for book totals.
Use `select` or `back` on either screen to resume the same passage.
Page gestures are ignored while tools are open. Use `back` to dismiss a
tool or Aa. With no return passage, `back` returns to the shelf. EOF keeps the last
frame. Restart to rescan after renames.

In the stdin example, enter `sleep` to checkpoint reading time and pause.
Enter `wake` to present the retained frame again. During sleep the adapter
ignores commands and gestures. A failed wake ends the run without resuming
the clock. Waking on the shelf or under a menu keeps reading time paused
until the page is visible. EOF during sleep closes the book at its last
displayed passage. On a fresh launch, `select` opens the most recent book.

These commands exercise `Event::Sleep` and `Event::Wake` in
`Library::run_inputs`. They simulate host notifications without controlling
device power. The verifier uses a multi-page EPUB, interrupts a history
rotation, and checks the passage, typography, pixels and turn count in
fresh processes on both profiles.

In the touch UI, **Aa** opens [Text and Layout](device/PW5.md#read-and-exit).
The editor borrows up to 2 KiB of visible text for the preview and draws into
the existing Gray8 frame. It does not reopen the EPUB. The full preview shows
the excerpt with the draft margins. Tap anywhere to return to editing.
Applying creates a per-book version 2 record using the X4 packed fields.
Older size and version 1 records are read without migration until Apply.

Tap **Saved** or swipe up for the [Paperwhite saved passages list](device/PW5.md#read-and-exit).
The touch view shows six entries per page with type filters, counts and
chapter labels. **Highlight** starts a two-tap selection with word-by-word
adjustments. The compact button simulator retains four entries per page.

In the button simulator, `menu` or `select` opens Aa. Use `up` and `down`
to move between Size, Font, Margins, Line gap, Apply and Cancel. Use
`left` and `right` to adjust a field. `select` on a field or Apply commits
the draft. `back` or selecting Cancel discards it. For example,
`menu down right select` switches from the default Liberation Serif to
Liberation Sans. The interface keeps the primary font. Margins and line gap
scale with size while both match the proportional defaults.

The example logs acknowledged reading events through `Library::on_event`.
A shelf visit hides the book. Reopening it resumes the session. Displaying
another book closes the previous session and opens the new one. Exit or
failure closes the last displayed book. A failed refresh cannot count a turn
or commit new typography.

The shared tools save per-book totals in `$state/statistics/`.

### Footnotes and internal links

Open **Reading tools → Notes & links** (`up down down select`) for
links on the visible page. Move with `up` or `down`, then press `select`
to preview one. Use `up` and `down` to page through longer notes and
`back` to retrace previews or dismiss. For links inside a note, touch
**Links** or press `menu`. Reading time pauses while the panel is visible.
Previews preserve the original passage, position file and page-turn count.

Where **Go to** is available, `select` follows the destination. A successful
refresh saves that position. Use `back` from the page or **Reading tools →
Return to passage** to retrace the jump, including after a font change.
Jump history lasts until the book closes. Neither action counts as a turn.

The PW5 and PW6 [filesystem tests](tests/filesystem/notes.rs) use
[Northern Reach](../../examples/northern-reach.epub). They cover
direct touch on “tide table”, keyboard selection, simulated sleep with the
preview visible, and display rejection before a jump or return is saved.

### Look up words offline

With the simulator closed, put an extracted [StarDict set](../../docs/dictionaries.md#install-on-a-device)
in `$state/Dictionaries/GCIDE/` or another named folder one level down.
Keep matching `.ifo`, `.idx`, `.dict` or `.dict.dz` and optional `.syn` together.
Numbered sets directly in `$state` take precedence. The first slot uses `dictionary.ifo`,
`dictionary.idx` and `dictionary.dict`. For a second set, use
`dictionary2.ifo`, `dictionary2.idx` and `dictionary2.dict`. Two more
slots use the stems `dictionary3` and `dictionary4`. Use 32-bit offsets and `sametypesequence=m` or `h`.

In the [Paperwhite touch reader](device/PW5.md#offline-dictionaries), hold
a word to open a sheet opposite the selection. Tap another source to
compare definitions or **Highlight** to start a draft at that word.
The command simulator below uses the shared button controls.

To try both [sample dictionaries](../../tools/dictionaries/README.md)
with *The Tide Clock*, start in the repository root. These commands
create a fresh state directory, choose Dictionary 2 and show its entry
for **Harbour** in `$state/screen.pgm`.

```sh
state=$(mktemp -d)
python3 tools/dictionaries/sample.py "$state"
printf '%s\n' select up down select down select down select |
  cargo run --offline --locked -p sinopia-kindle --features filesystem --example kindle_library -- pw5 examples "$state"
```

From a reading page, enter one command per line.

| Commands | Result |
| --- | --- |
| `up down select` | Open Tools → Dictionary. A single installed set opens directly. |
| `down select` | In the chooser, open the second available set. |
| `up` or `down` | Move between words, or scroll a long definition. |
| `select` | Look up the highlighted word. Press again to return to that word. |
| `back` | Close the tool and return to the same passage. |

For example, after choosing a set, `down select select up select back`
looks up the second word, then the first, and resumes reading. A lookup
does not turn the page or save a query. If a set fails to load, use
`back` and reopen Dictionary to choose another set. Close the reader
before replacing damaged files.

The simulator draws the loading panel, drains validation
batches synchronously and redraws on completion. It reads the next command
after validation finishes, so Back can cancel menu selection or dismiss
the result but cannot interrupt a blocking check. Tools, shelf and book
reuse one frame. Tool state and validation buffers are additional memory.

### Storage and limits

The optional `filesystem` feature uses the shared five-file EPUB shelf.
The simulator refreshes marks and progress labels for up to five rows when
entering the shelf or changing pages. Moving focus with `up` or `down`
redraws only the actions menu in the existing frame, without rereading
marks or progress. Opening Sync info or dismissing a panel redraws the
shelf too. The host acknowledges the full frame after each visible change.
After a successful first frame, the simulator remembers up to four book
IDs in `recent.ids`. The current shelf keeps its focus. On the next launch
the most recently displayed books come first, even after a rename, followed
by native directory order. Finding those IDs can require reading every
EPUB package once. Missing history falls back to ordinary browsing.
The shelf skips hidden files and subdirectories, groups
copies within a window and checks identity again on open. A window change
reads metadata for up to five EPUBs under embedded limits. A backward step
can revisit names from the start, and filtering can walk the whole directory.
Opening tries up to five copies under the caller's EPUB limits, one at a
time. A saved passage opens its chapter directly, so damage to an earlier
chapter need not block resume. If decoding the target fails, the shelf
tries another copy with the same publication ID or reports the error on
the same row. A direct `open_book` request only tries the requested file.
Cancellation is between commands. The reader and shelf share one frame.

Unmarked books with existing positions show Saved. Positions use
`FileProgressStore`. Stale or malformed positions open at the beginning
and stay untouched until a real turn. Only the primary `.position` file
is authoritative. Size and typography can use their last committed
`.bak` records if interrupted, and ignore staged `.new` files.
After a changed layout reaches the display, the reader
writes the legacy per-book size in `sizes/`, then passes the full settings to
`sinopia_device::typography` under the same publication ID. When no supplementary
settings are available, the legacy size still applies. An unusable layout
falls back to the primary face at the legacy size, then the profile default,
without rewriting preferences.
Use one process per state directory. A display error or a failed reader save ends the run.
The filesystem tests use Python 3 to repack a second local fixture.

### Stage a private shelf book for offline reading

Use a computer already enrolled in the tailnet. Replace the example
hostname with the HTTPS MagicDNS name of your [private shelf](../../tools/tailnet/README.md).
From the repository root, browse the catalog and choose a book and
local filename. Wait for [device validation](../../docs/networking.md#stage-an-epub-for-kindle-or-the-esp32-s3-reader)
to finish and quit the catalog.

```sh
stage=$(mktemp -d)
cargo run --locked -p sinopia --no-default-features --features networking -- \
  --tailscale-device https://books.example.ts.net/opds.xml "$stage"
```

With the reader closed, copy just the completed EPUB to a new `.part`
file in the books directory. Compare the bytes before renaming it to an
unused `.epub` name. If interrupted, leave the partial file unpublished
and retry from the complete download. Keep the staging directory separate
from books and state. Never transfer account files, keys, reading history
or another reader's state with a book.

Restart `kindle_library` with the books directory and its local state.
The simulator can open, turn and resume offline. It has no native
Tailscale client, DNS setup, OPDS download or background sync.

For a local check with an unchanged download of **The Tide Clock**, pass
its absolute path to the verifier. Use the filename chosen above.

```sh
python3 platforms/kindle/verify_tailnet.py "$stage/The Tide Clock.epub"
```

The verifier reads only the named download and uses disposable copies.
PW5 and PW6 ignore interrupted copies, save a real turn and reopen the
same passage with matching desktop pixels. The check uses no network,
credentials or physical device.

### Review KOSync or BookOrbit progress on the host

Use the exact EPUB and the same `$state` directory you passed to
`kindle_library`. Turn a page once to create `$state/<BookId>.position`.
Return to the shelf with `back` and check **Sync info** for the ID and
saved passage. Press `back` to dismiss it and `back` again to exit. Keep
the simulator closed until the review finishes. Give the host exclusive
access to the save. A rename is fine if the EPUB bytes are identical.

From the repository root, choose `kosync` or `bookorbit` for the service.
Set `origin` to the service's HTTPS origin, `epub` to the local EPUB path
and `map` to a client-verified passage map for that file.

```sh
service=kosync
cargo run -p sinopia --no-default-features --features networking --example sync -- \
  "$service" "$origin" "$epub" "$state" "$map"
```

For a sync service reached through Tailscale, use its bare HTTPS MagicDNS
origin, for example `https://sync.example.ts.net`. Put `--tailscale`
before `kosync` or `bookorbit`. The private shelf has no sync endpoint.
Use a separate [sync service and account](../../docs/sync.md).

```sh
cargo run --locked -p sinopia --no-default-features --features networking --example sync -- \
  --tailscale "$service" "$origin" "$epub" "$state" "$map"
```

Omit the final `"$map"` argument if you have no verified map. Keep the
local position when a passage is unknown or ambiguous. A percentage
alone cannot establish an exact match. Omit `--fat` for this simulator,
which uses `FileProgressStore::new`. The [host review](../../tools/koreader/kosync/HANDOFF.md)
handles credentials and network access. Keep both out of the simulator
and its state directory.

After review, restart the simulator, check **Sync info** against the
reviewed passage, then dismiss it and select the same book. Only the
matching `.position` file belongs in a position transfer. Leave history,
marks, recents and typography in place. Opening a book can update recents
and accrue normal reading time. Resuming a passage does not count as a turn.

## Host contract

`Profile::run` takes a random-access EPUB, font, reader limits, synchronous
`Display`, `Host` implementing `ProgressStore`, and an iterator of shared
`Command` values. Left/right navigate or change size. Menu or Select opens
the size-only Aa menu, even when the filesystem feature is compiled in.
Up/down move focus and Select applies or cancels. Back dismisses Aa,
then exits from reading. End of input also exits. The caller retains the
display and store and can timestamp events.

A successful presentation precedes events and saves. Only a turn saves the
anchor and only a changed Apply saves size. Both use the current publication
ID. Legacy migration and durable storage belong to the host. Errors stop
input. Once opened, the session reports Close at the last displayed anchor
even on failure. A failed write may leave that page unsaved.

The adapter reuses one fallibly allocated frame. The table covers pixel
payload only. Budget EPUB windows, layout and glyph scratch space, fonts,
allocator overhead, transfer buffers and the verifier's captured frames
separately. EPUB limits apply independently. There is no background index.
The caller can stop between commands. Restore, reflow and backward turns
can paginate through a chapter synchronously, and turns can skip empty
spine items. I/O and rendering have no time bound.

## Device trials

The [foreground reader](examples/kindle_device/main.rs) uses an
external FBInk CLI. The PW5 KMC build discovers touch automatically.
The [staging guide](device/README.md)
lists the prerequisites, exit gesture and outstanding hardware checks.
PW5 and PW6 in this document remain host-tested profiles.
