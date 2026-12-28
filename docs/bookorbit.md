# Connected reading with BookOrbit

The X4 Pro simulator uses your computer's network. The `x4-fast` build
stays offline. The [round 31 firmware](../platforms/esp32/x4-networking.md)
offers manual comparison and confirmed transfers over ordinary HTTPS
or native Tailscale in the same `x4-tailnet` build.
[Home → Catalog](../platforms/esp32/x4-networking.md#download-books-from-bookorbit)
downloads EPUBs directly on the connected X4 Pro firmware.

## Use BookOrbit on your reader

On desktop, choose **Catalog** or **Sync** in the wide library toolbar.
**O** and **K** open the same panels from the keyboard. Choose **Quick
setup: BookOrbit** to configure both addresses. The catalog and sync
logins stay separate. Opening a configured catalog fetches its first feed.
Opening sync settings stays offline.

Use the arrow keys to select a row or change pages. In wider windows the
preview shows the selected book and author. Click a book or press Enter
to see download options. Back restores the selected row in the cached
parent feed. The progress review shows the local and remote excerpts
when available. Confirm any upload separately. Small windows keep the
compact keyboard list.

On [X4 Pro](../platforms/esp32/x4-networking.md#download-books-from-bookorbit),
use the page buttons or swipe horizontally. On
[Paperwhite](../platforms/kindle/device/PW5.md#bookorbit-over-tailscale),
swipe vertically. Both readers keep one feed and up to twelve paths
including the root. Paging through loaded rows is local. Returning to a
parent section fetches it again. Catalog jackets use the title and make
no artwork requests.

## Connect a simulator to your own server

From the repository root, start any simulator profile. The standard build
includes networking and makes no request at launch.

```sh
cargo run --locked -p sinopia --example simulator -- --device x4-pro
```

1. Click **BookOrbit** or press **C** and select **Set up BookOrbit**.
   Type the trusted HTTPS server address, such as `https://books.example.org`,
   and press **Enter**. Leave out paths and credentials. Sinopia adds
   `/api/v1/opds` for books and `/api/v1/koreader` for progress.
2. Check the address. **Use for this session** keeps it in memory.
   **Remember server** saves just the address on this virtual card in
   `Sinopia/bookorbit.origin`. Neither choice contacts the server.
3. Choose **OPDS · Sign in** for the catalog or **KOReader · Sign in** for
   progress. Enter the username and password for that service, then move
   down from **Cancel** to **Test and sign in**. Each check is read-only.
   Use BookOrbit’s dedicated OPDS credentials for books. You can skip
   sign-in for a public catalog or wait until prompted.
4. Select **Done · Browse or review** or press **Esc**. Choose **Browse
   OPDS** to download a book. Use the same EPUB bytes as KOReader.
   Downloading opens the book offline. Return to **BookOrbit** to sync.

## Manual sync

Open books from the shelf to read offline. On the X4 Pro simulator,
signing in does not change how the shelf opens or closes books.

1. Choose **BookOrbit → Review KOReader sync** and select a book with
   a local save. For a new book, turn a page first to create a save.
2. Compare the passages. Choose **Use remote** to restore an exact
   passage locally, or **Keep** to leave both saves alone.
3. To send progress after reading, return to **Review KOReader sync**.
   With an in-app login, choose **Set BookOrbit to local now** and
   confirm only if the local passage should replace the server position.
   There is no remote undo.

See [Browse and review](#browse-and-review) for approximate positions
and [Read with sync](#read-with-sync) for optional single-session sync.

## Read with sync

1. Choose **Read with sync** and tap the book. You can select a fresh
   download before turning a page. If prompted, sign in to KOReader.
2. Check the result and tap **Continue**. With no local save, an exact
   remote passage opens automatically. The same applies if the local
   save is still at the last agreed passage. If both sides already have
   different saves with no such agreement, use **Review KOReader sync**.
3. Read normally. Return to the library or open BookOrbit to see the
   result. A clean exit also ends the synced session. A changed, exact
   local position is sent only after rechecking the server. Sinopia reads
   back the result. Reopening and closing without moving sends nothing.

This choice applies to **one opening of one book**. Select **Read with
sync** each time you want to sync. Opening a book directly from the shelf
keeps it offline. If sync fails, your local save stays on the card.
Compare both sides before retrying a send.

Tap any visible row to choose it, swipe vertically for more choices and
tap the footer to go back. Text fields open a keyboard with **Shift**,
**Sym**, **Delete**, **Cancel** and **Done**. Try the [touch walkthrough](simulator.md#try-the-touch-walkthrough)
with disposable credentials. Keyboard users can use the arrows and
**Enter** to select, **Esc** to go back and **Backspace** to correct text.
For button-only entry, click **Tools** on SD or **Menu** on Kindle to
pick characters. C, M and Q are ordinary letters in a field.
The server field accepts up to 160 ASCII bytes so the trust screen can
display the whole address. HTTP is limited to a loopback IP with a port
for tests.

**Account settings** lets you test the catalog, change servers, sign out
or forget a saved address. Trying a different server for this session
keeps the old address for next launch. Choose **Remember server** to
replace it. Logins are separate, stay in memory and clear
when you quit, sign out or change servers. Forgetting the server keeps
books and progress. A remembered address never loads shell credentials.
You can always read offline.

## Try it without an account

From the repository root, build the simulator and launch
a disposable catalog on this computer. Python 3.10 or newer is required.

```sh
cargo build --locked -p sinopia --example simulator
python3 -B tests/conformance/bookorbit.py --play x4-pro
```

1. Press **C** or click **BookOrbit**. Choose **Browse OPDS**.
2. Select *The Tide Clock*. Move down from **Cancel** to **Download and
   open** and press **Enter**. The new book opens immediately.
3. Before turning a page, click **BookOrbit → Read with sync**, select
   *The Tide Clock* and continue. The sample server has a position in the
   opening paragraph.
4. Turn a page, return to the library and check the sync result. Reopen
   the book through **Read with sync**. Quit with **Q**.

The demo ignores your Sinopia credentials, uses a loopback HTTP server
and discards its card on exit. It has one catalog item and one simulated
remote position. Substitute `waveshare`, `pw5` or `pw6` for a different
profile. To verify writes on disposable data, run
`python3 -B tests/conformance/bookorbit.py -v`. Only the automated tests
simulate verified client captures.

## Browse and review

Opening **BookOrbit** closes the current reading session before the menu
accesses the card. Reopening a book begins a new session. Use a private
[virtual card](simulator.md) with one writer at a time. Closing the window
requests cancellation. An in-flight request may take time to finish.

**Catalog.** Select sections and paging links with the arrows. On feeds
that advertise search, choose **Search catalog** and type up to 32 bytes
or use the on-screen keys. Press **Enter** to submit. **Esc** goes back.
The simulator pins requests to the configured
origin, including downloads. It uses the [device import checks](networking.md#stage-an-epub-for-kindle-or-the-esp32-s3-reader)
and gives each EPUB a new filename under `Books/`. The book stays on the
card for offline reading. Avoid downloading duplicate editions that share
a saved position.

**Review.** Choose **Review KOReader sync** for a book with a local save.
The picker checks up to 256 directory entries and 64 EPUBs of up to
64 MiB each. Duplicate copies sharing a save can make the choice ambiguous.

- **Keep** leaves both copies alone.
- **Use remote** replaces the local save after confirmation. **Undo** is
  available immediately.
- **Jump near this % locally** appears for an unsupported pointer. Read
  the excerpt before confirming. It is an estimate and cannot authorize
  an upload.
- **Set BookOrbit to local now** records the chosen local passage as a
  new event at confirmation time. This replaces the server position and
  has no remote undo. It requires an exact local location and either an
  empty server record or a mapped remote passage.

## Optional launch settings and verified writes

For scripted use, `--bookorbit` takes precedence over the saved address
for this launch and enables the shell credentials below. Build the
simulator as shown in the demo first. Replace the example origin.

The example below uses macOS zsh prompts in a subshell. The two passwords
are hidden during entry. Use **dedicated OPDS credentials** for the catalog
and the **KOReader sync account** for progress. Omit the sync variables for
catalog-only use. The simulator reads them only when you choose a service.

```zsh
(
  read "SINOPIA_OPDS_USER?OPDS username: "
  read -s "SINOPIA_OPDS_PASSWORD?OPDS password: "
  echo
  read "SINOPIA_SYNC_USER?KOReader username: "
  read -s "SINOPIA_SYNC_PASSWORD?KOReader password: "
  echo
  export SINOPIA_OPDS_USER SINOPIA_OPDS_PASSWORD
  export SINOPIA_SYNC_USER SINOPIA_SYNC_PASSWORD
  target/debug/examples/simulator --device x4-pro \
    --root "$HOME/Sinopia-BookOrbit" --bookorbit https://books.example.org
)
```

**Manual review from a launch account.** The simulator can derive
supported passages directly from the book. To use separately checked
locations instead, supply `--bookorbit` and `--passages /path/to/verified.tsv`.
This overrides conversion for manual review only. See the [sync guide](sync.md).
**Push local** uses `SINOPIA_SYNC_DEVICE_ID` and `SINOPIA_SYNC_MODIFIED`
for an existing reading event. The in-app login offers a separate
confirmed **Set BookOrbit to local now** action without these variables.

## Web library

Serve the reader and BookOrbit from the same trusted HTTPS origin.
Use **Library → BookOrbit → Browse catalog** for OPDS. Open the EPUB,
tap the center and select **KOReader Sync**. Enter the separate
KOReader credentials and choose **Sign in and compare**. Review the
excerpts or enable **Automatic sync in this tab**. Use **Finish reading
and sync** before leaving. Closing a tab does not send progress. See
[Web setup](../platforms/web/README.md).

## Limits

The simulator runs on the computer's network. This does not establish
Wi-Fi, Tailscale or sync support on a physical X4 Pro or Kindle.
The [desktop commands](networking.md) remain available for staging and
[manual review](sync.md) with standalone KOSync or BookOrbit.
