# X4 Pro on-demand BookOrbit check

The installed `x4-fast` reader is offline. Only the experimental
`x4-connected` profile includes the [ESP-IDF transport](firmware/src/x4_board/network.rs).
It has been built for Xtensa and exercised with host fixtures. It has no
native Tailscale client and cannot use a computer's Tailscale connection.
Keep this device offline until native Tailscale is ready.

The ordinary transport rejects `ts.net` before association. A separate
[native experiment](tailnet/README.md) checks MicroLink startup, shutdown
and interface selection in offline QEMU. Host tests supply synthetic
direct and relay peers to a [pinned HTTPS adapter](firmware/src/x4_board/network/tunnel.rs).
Those tests do not enroll a device or make the reader a Tailscale node.

## Controls in the experimental build

Open an EPUB, tap the center of the page and choose **BookOrbit**.
Use the on-screen keyboard or the side keys to enter ASCII text.
There are two independent actions.

* **Test Wi-Fi** uses just the network name and 8–63 character personal
  passphrase (WPA2 or WPA3). It requests an IPv4 address and shuts down
  the station without contacting BookOrbit.
* **Check progress** also needs a bare HTTPS origin with a DNS name,
  the KOReader sync username and password, and the current UTC date and
  time as `YYYYMMDDhhmm` (2024–2099). The clock is set from this value
  for certificate validation. Use a trusted clock. The catalog account
  is separate. The reader requests the matching EPUB's progress once.

Passwords are masked. The reader uses RAM-only station settings and
discards the form when the job ends or the reader leaves setup. Each
action needs a fresh form. **Cancel** or Back stops the check. Home and
Power also cancel and wait for the worker to exit before moving on.
The network budget is 40 seconds, with up to 8 KiB of headers and 16 KiB
of body. The adapter verifies the TLS hostname and chain using the ESP
certificate bundle. It rejects redirects and never retries automatically.

An exact comparison reports whether the remote passage is ahead, behind
or the same. Missing records and unmapped positions are separate results.
Closing the result returns to the local passage. There is no progress
upload, restore, automatic check or OPDS download in this firmware.

## Remaining physical measurements

The desktop client and simulator cannot establish the board's budget.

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
