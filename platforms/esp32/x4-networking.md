# X4 Pro on-demand BookOrbit check

The daily `x4-fast` build stays offline. Two experimental profiles
offer a manual, read-only check. `x4-connected` uses ordinary HTTPS
and rejects `ts.net` before starting the radio. [Build `x4-tailnet`](tailnet/README.md)
for native, interactive Tailscale enrollment. It has no ordinary BookOrbit
dialer. Both profiles leave the radio off during normal reading.

## One private comparison

1. Open a local EPUB and tap **page center → BookOrbit**. Use the same
   edition as your other reader. Tap **Wi-Fi name → Find nearby networks**,
   select your network and enter its password. Keep all credentials on
   the reader. Use **Enter manually** for hidden networks.
2. Use the full HTTPS origin of the BookOrbit machine, for example
   `https://reader.example.ts.net`, and its Tailscale IPv4 address in
   the separate peer field. A non-default port belongs in the origin.
   The name identifies the certificate. The address selects the tunnel
   peer. There is no MagicDNS lookup or LAN fallback.
3. Enter current UTC and tap **Check progress**. Open the private
   approval address on a trusted phone or computer. Only approve the
   expected **sinopia-x4** node on the intended tailnet. Never share a
   screenshot of that screen. Cancel if the address or device looks wrong.
4. Wait for **BookOrbit** and the comparison. Choose **Resume reading**.
   Check that your page is unchanged. A sign-in failure is separate from
   an unreachable peer or a failed certificate check.
5. Remove the temporary reader from your Tailscale administration console
   after the trial, including after a failed check if enrollment succeeded.
   The client keeps no reusable identity across checks. Ending the local
   session does not remove the server-side device entry.

## Controls in the experimental build

Open an EPUB, tap the center of the page and choose **BookOrbit**.
Use the on-screen keyboard or the side keys to enter ASCII text.
On discovery builds, selecting the Wi-Fi name starts a single scan.
Choose **Cancel** to go back, **Enter manually** to stop scanning and
type a name, or **Scan again** to refresh the results. Changing a
previously selected network clears the Wi-Fi password. Other fields
stay intact. The earlier `d86a102` image uses manual entry only.

The worker inspects up to 32 access points in descending signal order
and keeps up to 18 distinct printable ASCII names on three pages. The
picker is limited to 2.4 GHz WPA2/WPA3 personal networks. Driver memory
for the initial scan is separate from these application limits. The
worker polls for cancellation every 20 ms during the scan, stops waiting
after ten seconds and releases the driver before showing results.
Scanning alone does not join a network. Two buttons submit the form.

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
Ordinary HTTPS has a 40-second budget. The native profile allows up to
40 seconds to start, 180 seconds from the first approval prompt, then
40 seconds to establish the peer connection and read the response.
Shutdown can add time. Both cap headers at 8 KiB and the body at 16 KiB.
The adapter verifies the TLS hostname and chain using the ESP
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
