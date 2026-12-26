# Connected reading on the X4 Pro

Round 36 brings both services and the network controls to **Home → Settings**.
Use the [full X4 Pro app](README.md#physical-x4-pro) for offline reading,
direct HTTPS and optional Tailscale. The installed rounds 31–35 firmware
still has the older combined setup form and an extra **Check progress** step.

On round 36, tap **page center → KOReader Sync** in a book to compare with
your saved server. A comparison leaves both saves alone. Opening and
closing books stays offline.

## Download books from BookOrbit

Choose **Home → Catalog**. With a saved account this opens the catalog
directly. Each page shows up to five entries. Select a folder to browse
or tap a book marked **+ Add**. Choose **Cancel** to return to the list
or **Add to Library** to download. Open it later from **Library** offline.

For recognized downloads, choose **In Library → Open** to resume the local
copy. **Download again** is a separate action. A small index records new
imports and confirmed duplicates by server, acquisition and edition.
Downloads from earlier builds, unknown links and missing index entries
can still require a download to verify the copy. A title alone never
identifies a match.

This client reads OPDS 1 Atom under `/api/v1/opds` on the configured
server. It follows supported relative links and rejects redirects.
Search and arbitrary server paths are unavailable. Each feed can contain
up to 64 KiB and 128 entries, with 24 KiB for returned text and paths.
The list shows the first plain author name when supplied. Titles are
limited to 256 UTF-8 bytes. Names over 128 bytes are omitted, as are all
names if needed to stay within the 24 KiB budget. Jackets use the title,
so browsing doesn't request artwork. **Prev** and **Next** page through the
loaded entries without contacting the server. A **Next page** folder
requests a new feed. Back retains up to twelve paths and fetches the
previous feed again.
EPUBs up to 32 MiB stream to a temporary file in `/Sinopia/Books`.
From round 35, the reader groups network fragments of up to 512 bytes
into 4 KiB writes. It checks cancellation between fragments, around
writes and during validation. It writes a final partial batch only after
the entire response and connection teardown succeed. Only complete books that pass the embedded reader's
checks appear on the shelf. A slow transfer can hit the connection
deadline before reaching the size limit.

## First setup

1. Open **Home → Settings → Wi-Fi → Add network**. Tap the network field
   to scan or choose **Enter manually**. Enter the password and tap **Save**.
   **Test Wi-Fi** is optional. [Anyone with the card can recover saved passwords.](#what-the-reader-remembers)
2. For a private server, open **Settings → Tailscale** and turn it on.
   Leave it off for ordinary HTTPS.
3. In **Settings → KOReader Sync**, choose **BookOrbit** or **KOSync**,
   enter the server name, username and password, then tap **Save**.
   The keyboard supplies `https://`. Include any custom port and omit
   paths such as `/api/v1/koreader`.
4. For downloads, open **Settings → OPDS books** and save your separate
   catalog login. Either service can be configured first, even on an empty card.

If an action needs an account, enter it there and choose whether to remember
its password. If no saved network is visible, select or add one to continue.
On the first private request, approve only the expected **sinopia-x4** on
your own tailnet. Keep the approval link private.

## Which connection should I use?

Direct HTTPS is the initial choice. Enabling Tailscale makes it the
default for new accounts. Use **Connection** in a service's settings
to choose direct access for a public service alongside a private one.
Existing service choices stay in place. Typing a name never switches
routes. The reader checks that the name works with the chosen route.

| Server name | Connection |
| --- | --- |
| A regular hostname such as `books.example.com` | **Direct Wi-Fi** uses trusted HTTPS. No Tailscale account or enrollment is needed. |
| A machine name such as `reader` or its MagicDNS name `reader.example.ts.net` | **Tailscale** uses the reader’s own authorized connection. A failed private request stops here. |

Turning Tailscale off pauses private services and retains the reader's
authorization. Existing private accounts from earlier firmware keep
their route on upgrade. Neither route starts a background connection.

## Choose which passage to keep

Both excerpts come from your local EPUB. The heading tells you which
position is ahead. Tap the button under the passage you want.

| Choice | What happens |
| --- | --- |
| **Use server position** | Confirm **Replace reader position** to move this reader. The server stays unchanged. |
| **Use reader position** | Confirm **Replace server position** to update other readers’ starting point. If the server has no save, choose **Save to server**. |
| **Cancel** | Return to your book with both positions unchanged. |

The confirmation tells you if a save will move backward. It starts on
**Cancel**. There is no remote undo. Use touch or move with the page
keys, hold Next to select and hold Previous to leave.

**Already in sync** means the passages match. An unmapped position cannot
be applied from a percentage alone. Before either transfer the reader
reopens the EPUB and checks the server again. A changed position requires
a fresh comparison. The reader displays a restored page before saving it.

**Position saved** means the server confirmed the update on read-back.
**Save not confirmed** means the server may have changed. Check progress
again before deciding whether to send. Cancellation cannot recall a
write that reached the server. BookOrbit records the time of the update.
Standard KOSync assigns its own timestamp.

Use one reader at a time. Another client can write between the final
comparison and the upload. Wi-Fi shuts down while you decide. Confirming
a restore starts one new check. Confirming a send starts one Wi-Fi
session for the comparison, upload and read-back. On Tailscale these
requests share a tunnel. The reader checks the peer again and opens a
fresh verified TLS connection for each request.

## Tailscale sign-in

The reader keeps its own device identity across checks and restarts,
even if the sync request fails. Expiry or removal may require another
sign-in. Every private comparison needs a live authorized peer map.

Open **Home → Settings → Tailscale → Sign out of Tailscale**.
Confirm to remove this reader’s local identity. Saved Wi-Fi and sync
settings stay in place. Remove the device in the Tailscale admin console
to revoke access remotely, especially if you lose the reader.

The reader saves its Tailscale keys and handshake timestamp in a separate
namespace in internal flash. On an unlocked, unencrypted X4 Pro, someone
with flash access could copy those keys. Replacing the app alone leaves
the identity in place. **Remember** controls only the SD card settings.

## What the reader remembers

**Save** in Settings stores credentials under `/Sinopia`. Wi-Fi uses
`x4wifi.txt`, sync uses `x4sync.txt`, and OPDS uses `x4opds.txt`.
Older opted-in networks migrate to the shared list. With multiple
networks saved, each request scans for a visible match. The most recently
saved or successfully used network has priority. Save up to five.
Choose an entry under **Wi-Fi** to update or forget it. **Test Wi-Fi**
alone leaves the saved list unchanged.

**Treat the SD card as sensitive.** The reader masks the record using a
public device identifier. Anyone with the card can recover or change
the values. The checksum only detects accidental damage. Keep the card
under your control and check the displayed destination before connecting.
Sinopia never imports CrossPoint credentials or saves Tailscale keys or
approval links here.

Use **Forget account** in the corresponding service settings to remove
that login. Other accounts and Wi-Fi stay available. Changing the server,
username or server type clears the password in the draft. Tap **Save**
to commit changes. Forgetting a network removes it from the active list.
Older service files can still contain a copy until replaced or removed.
Deleting files on flash storage does not guarantee forensic erasure.

## Input and connection limits

Use the touch keyboard or move with the page buttons. Hold Next to select
and hold Previous to go back. Ordinary typing uses differential refresh
with a full cleanup after five partial updates. A visible password uses
full refreshes. Both paths can buffer up to eight inputs during panel
waits and combine consecutive edits into one redraw. An optional 48,000
byte PSRAM frame stages a burst. Sensitive transitions always redraw in
full and discard trailing input from the previous screen.

The worker inspects up to 32 access points in descending signal order
and keeps up to 18 distinct printable ASCII names on three pages. The
picker is limited to 2.4 GHz WPA2/WPA3 personal networks. Driver memory
for the initial scan is separate from these application limits. The
worker polls for cancellation every 20 ms during the scan, stops waiting
after ten seconds and releases the driver before showing results.
Scanning alone does not join a network.

* **Test Wi-Fi** requests only an IPv4 address using a personal network
  name and 8–63 character passphrase. It then shuts down the station.
* **Check progress** uses the existing clock if it is in range. When
  unset, it requires two agreeing time samples from distinct public
  addresses within ten seconds. It starts with `time.cloudflare.com`
  and `time.google.com`. If a lookup fails or a reply times out, it can
  try `time.nist.gov` once. A malformed reply or disagreement stops setup.
  Filtering DNS or UDP port 123 can prevent setup. These samples are unauthenticated. HTTPS still
  verifies certificate dates, the full server name and the chain.
* On **Tailscale**, the server must match a unique machine in the
  authenticated peer map. A short name uses the reader's own tailnet
  suffix. The full hostname goes to TLS and HTTP. The reader never
  retries a private request through ordinary DNS or a LAN connection.

**Cancel** stops a pending check. Home and Power wait for worker cleanup.
Direct Wi-Fi shares a 40-second network budget across the operation.
Tailscale allows up to 40 seconds to start, 180 seconds from
the first approval prompt, then 40 seconds to establish the peer
connection and complete all exchanges.
Shutdown can add time. Both cap headers at 8 KiB and the body at 16 KiB.
The adapter verifies the TLS hostname and chain using the ESP
certificate bundle. It rejects redirects and never retries automatically.

An exact comparison reports whether the remote passage is ahead, behind
or the same. Missing records and unmapped positions are separate results.
Only the selected service’s progress endpoint can receive a confirmed
update. The PUT body is capped at 4 KiB. OPDS uses separate GET requests.

## How Sinopia keeps time

The connected builds use the X4 Pro's BM8563 hardware clock as UTC.
Sinopia reads the calendar twice across the first screen refresh. It
checks the stop and low-voltage flags, calendar fields, elapsed time and
firmware build date. The build date can reject a stale clock but never
supplies the current time. A running calendar cannot prove UTC accuracy.

A valid ESP system clock takes precedence. If neither clock is usable,
only **Check progress** starts network time setup. After two agreeing
samples and a successful system clock readback, the main task writes the
seven UTC calendar fields and verifies them. A failed write leaves the
current system time usable. The worker never owns the I²C bus. Sinopia
does not change the chip's control, alarm, timer or output registers.
Other firmware can see the same calendar. This works without any other
reader's files or provisioning.

## Check DNS in the ESP32-S3 emulator

From `platforms/esp32/firmware` with the ESP toolchain and Espressif QEMU
on PATH, run the release build to exercise the Xtensa C/Rust boundary.

```sh
cargo +esp build --locked --release --example dns
python3 qemu.py --dns
```

The loopback server answers once. The production resolver must wait for
that answer and then resolve the same name from cache. Expect
`SINOPIA PASS DNS pending and cached`. This needs no Wi-Fi or account.

On the reader, `sync-clock-resolved` marks each successful time server
lookup. `sync-clock-ready` means the clock passed validation, including
when an existing clock skipped both lookups. Fixed `X4 clock` events
distinguish unavailable DNS, missing, rejected and accepted samples.
The station stays awake during the explicit check and stops afterward.

## Remaining physical measurements

The desktop client and simulator cannot establish the board's budget.

For a controlled Tailscale trial use an existing BookOrbit record on a test book.
Capture raw serial output privately from **Check progress** through a
confirmed send and **Position saved**. Repeat with a new page. Each send
updates the server. Keep failed or interrupted attempts in a separate log.
Run `python3 platforms/esp32/verify_x4_sync.py /path/to/capture.log`
from the repository root. It expects complete check and send pairs,
one station and tunnel each, with one then three verified HTTPS exchanges.
The counters alone cannot confirm the saved passage.

Compare send windows after warm-up. Each line shows elapsed milliseconds,
free bytes at release, heap low points, largest free internal block and
worker stack headroom. The window starts under the station lock, which
includes local confirmation work before radio startup. The worker stack
is already allocated. ESP-IDF adds the low marks of separate heaps, which
can occur at different instants. Watch for falling released memory or
shrinking blocks across jobs. The native build uses external RAM for
mbedTLS allocations, including small handshake objects.

* Measure internal free heap, largest internal allocation, PSRAM and task
  stack headroom with the book, 48,000-byte frame, SD, touch, SPI and key
  poller active. The poller requests a 6 KiB stack. Include task overhead,
  a second frame when showing an overlay, Wi-Fi buffers, TLS handshake and
  certificate verification. The configured 32 KiB internal reserve is not
  a measured network allowance. Check the application slot size too.
* Verify cancellation on sleep, hostname and chain rejection, timeouts
  and return to offline reading. Include tunnel overhead and verify
  the original server name remains intact for TLS.
* Recheck both memory pools at association, handshake, transfer and
  teardown. Test interruption, low memory and cancellation with synthetic
  data. Discard partial imports, preserve the acknowledged save, stop the
  radio and confirm prompt offline input after each failure. Measure
  repeated cycles before choosing limits or enabling the feature.

See the [transport trial plan](../../docs/networking.md#native-esp32-s3-feasibility).
