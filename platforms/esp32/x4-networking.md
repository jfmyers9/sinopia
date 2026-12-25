# KOReader Sync on the X4 Pro

Open a local EPUB and tap **page center → KOReader Sync**. This guide
covers the round 29 experimental firmware. Round 28 can compare positions
but cannot transfer them. Use the same EPUB file on both readers.

* Use [x4-tailnet](tailnet/README.md) for a private Tailscale server.
  The reader uses its own connection, independent of a computer.
* Use **x4-connected** for a server reachable directly over Wi-Fi with a
  trusted HTTPS certificate. It rejects short names and `ts.net` hosts.
* **x4-fast** stays offline. Neither connected build starts Wi-Fi during
  ordinary reading.

## One private comparison

1. Tap **Wi-Fi name**, select a network and enter its password. Use
   **Enter manually** for a hidden network. **Test Wi-Fi** is optional.
   It returns to the same form with your entries intact.
2. **Provider** starts on **BookOrbit**. Tap it to switch to **Standard
   KOSync** if you use a standalone KOReader sync server.
3. Tap **Sync server**. The keyboard supplies `https://`. On Tailscale,
   type just the machine name, for example `reader`, or the full MagicDNS
   name, for example `reader.example.ts.net`. Include a custom port if
   required. Leave out paths such as `/api/v1/koreader`.
4. Enter the sync username and password. Both password fields start
   masked. Tap **Show password** to check the spelling, then **Hide
   password** or **Done**. Dots between visible characters mark spaces.
   Use **Del** to correct the end of a field. **Discard edit** cancels
   the draft.
5. To reuse both passwords, tap **Remember** until it shows **Passwords**.
   Tap **Check progress** to save and start a single comparison. If a Tailscale approval link appears, open it on a
   trusted phone or computer. Only approve the expected **sinopia-x4**
   on your intended tailnet. Keep the link and credentials private.
6. Read the result. **Check progress** never changes either reading
   position. If the check fails, correct the setup or return to the book.

## Choose which passage to keep

| Choice | Effect after confirmation |
| --- | --- |
| **Resume reading** | Return to the current page with both saves intact. This is the default and needs no confirmation. |
| **Use server position** | Choose **Replace reader save** to move this reader to the exact passage. The server stays unchanged. |
| **Send to BookOrbit** | Choose **Set BookOrbit now** to publish this reader's position with the current time. The device has no reliable timestamp for the original page turn. |
| **Send reader position** | On standard KOSync, choose **Replace server save** or **Create server save**. The server supplies the timestamp. |

If **Server is ahead** and you want to catch up here, choose **Use server
position**. Sending instead can move the server backward. There is no
remote undo. The confirmation screen starts on **Cancel**. Tap a row or
move with the page keys and hold Next to select. Hold Previous to leave.

The reader offers only a send for an empty server. If the passages match,
or if either passage cannot be mapped exactly, keep reading. A percentage
alone never authorizes a change. No transfer runs when opening or closing
a book.

Before applying a choice the reader reopens the EPUB and checks the
server again. A changed review requires a new comparison. The reader
displays a restored passage before saving it to the card. For a send,
it submits one update, then reads it back. **Progress sent** means that
the passage, timestamp and device ID matched the receipt and request.
**Send uncertain** means the server may have changed. Check progress again
before deciding whether to send. Cancellation cannot recall an update
that has already reached the server.

Use one reader at a time. Another client can write between the final
comparison and the upload. Wi-Fi shuts down while you decide. Confirming
a restore starts one new check. Confirming a send starts one Wi-Fi
session for the comparison, upload and read-back. The native build keeps
one Tailscale tunnel for those three requests. It checks the peer again
and opens a fresh verified TLS connection for each request. A failed
connection ends the operation. Returning to the book requires no network.

## Tailscale sign-in

On builds with a **Tailscale** button at the top of setup, the reader
keeps its own device identity across checks and restarts, even if the
BookOrbit request fails. The earlier trial used a temporary identity.
Expect to approve the new device once. Leave it authorized for subsequent
checks. Expiry or removal may require another sign-in. Every comparison
still needs a live authorized peer map. Wi-Fi shuts down between checks.

**KOReader Sync → Tailscale → Sign out** removes this reader's local
identity after confirmation. It leaves saved Wi-Fi and sync settings
alone. Remove the device in the Tailscale admin console to revoke access
remotely, especially if you lose the reader.

The reader saves its Tailscale keys and handshake timestamp in a separate
namespace in internal flash. On an unlocked, unencrypted X4 Pro, someone
with flash access could copy those keys. Replacing the app alone leaves
the identity in place. **Remember** controls only the SD card settings.

## What the reader remembers

**Remember** starts off. On a physical X4 Pro, selecting **Passwords**
and tapping **Check progress** saves both passwords with the Wi-Fi name,
server, account and provider in `/Sinopia/x4sync.txt` before connecting.
This works even if the clock, sign-in or comparison fails. **Test Wi-Fi**
alone leaves the card unchanged. Earlier **Names only** profiles require
a fresh opt-in to save passwords.

**Treat the SD card as sensitive.** The reader masks the record using a
public device identifier. Anyone with the card can recover or change
the values. The checksum only detects accidental damage. Keep the card
under your control and check the displayed destination before connecting.
Sinopia never imports CrossPoint credentials or saves Tailscale keys or
approval links here.

After reopening setup or rebooting, tap **Check progress** directly.
Tap a saved password to replace it. The editor opens empty and **Discard
edit** retains the saved value. Changing the network clears the current
Wi-Fi password. Changing the server, account or provider clears the current
sync password. Submit again to save changes.

Set **Remember** to **Off** to delete the saved setup and its recovery
copies. Close setup to clear the active form too. Deleting a file on
flash storage does not guarantee forensic erasure.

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
Scanning alone does not join a network. Two buttons submit the form.

* **Test Wi-Fi** requests only an IPv4 address using a personal network
  name and 8–63 character passphrase. It then shuts down the station.
* **Check progress** uses the existing clock if it is in range. When
  unset, it requires two agreeing time samples from distinct public
  addresses within ten seconds. It starts with `time.cloudflare.com`
  and `time.google.com`. If a lookup fails or a reply times out, it can
  try `time.nist.gov` once. A malformed reply or disagreement stops setup.
  Filtering DNS or UDP port 123 can prevent setup. These samples are unauthenticated. HTTPS still
  verifies certificate dates, the full server name and the chain.
* On **x4-tailnet**, the server must match a unique machine in the
  authenticated peer map. A short name uses the reader's own tailnet
  suffix. The full hostname goes to TLS and HTTP. The reader never
  retries a private request through ordinary DNS or a LAN connection.

**Cancel** stops a pending check. Home and Power wait for worker cleanup.
Direct Wi-Fi shares a 40-second network budget across the operation.
The native profile allows up to 40 seconds to start, 180 seconds from
the first approval prompt, then 40 seconds to establish the peer
connection and complete all exchanges.
Shutdown can add time. Both cap headers at 8 KiB and the body at 16 KiB.
The adapter verifies the TLS hostname and chain using the ESP
certificate bundle. It rejects redirects and never retries automatically.

An exact comparison reports whether the remote passage is ahead, behind
or the same. Missing records and unmapped positions are separate results.
Only the selected service’s progress endpoint can receive a confirmed
update. The PUT body is capped at 4 KiB. OPDS downloads remain unavailable.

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

For a controlled trial use an existing BookOrbit record on a test book.
Capture raw serial output privately from **Check progress** through a
confirmed send and **Server verified**. Repeat with a new page. Each send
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
