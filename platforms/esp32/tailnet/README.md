# X4 Pro native Tailscale experiment

The `x4-tailnet` reader and the isolated QEMU probe use ESP-IDF 5.5.5
and the same pinned [MicroLink revision](https://github.com/CamM2325/microlink/tree/ebfd26ac770422f84492756efc298a11363d0f30).
The reader offers [manual KOReader Sync and confirmed transfers](../x4-networking.md).
The standalone probe has its own partition layout. **Never install the
probe on hardware.**

## Reproduce offline

For the host-only checks, run `python3 -B platforms/esp32/tailnet/test_reconnect.py -v`
from the repository root with a C11 compiler on PATH. The fixture reuses a
single TLS slot for 100 cycles, injects a socket close failure and checks
that a changed endpoint or interface cannot be substituted. Synthetic
traces also exercise the heap checks below.

Use the ESP32-S3 IDF environment, its Python interpreter, Xtensa tools
and Espressif QEMU on PATH. Fetch the public dependency once outside
the source tree. Do not add credentials. From the repository root run

```sh
export ML_SOURCE="$PWD/target/microlink"
git clone https://github.com/CamM2325/microlink.git "$ML_SOURCE"
git -C "$ML_SOURCE" checkout --detach "$(cat platforms/esp32/tailnet/revision)"
python3 -B platforms/esp32/tailnet/verify.py
```

The verifier requires the Python `cryptography` package in the IDF
environment. It generates a short-lived test CA and server identity in
temporary storage and runs QEMU with its network adapter disabled.

From the same environment with the Rust ESP toolchain and cached
firmware dependencies, build the reader separately from the repository root.
The full X4 Pro build also needs a clean [TinyUSB 0.19.0 checkout](https://github.com/hathach/tinyusb/tree/331c263400dd5ccf77264cab1fa6bbd9f374b44e)
for USB Drive. Fetch it once. The builder verifies the revision and stages the
sources offline. The network-only QEMU probe skips this dependency.
The current USB identifiers are for local development. Allocate production
identifiers before distributing devices.

```sh
export TINYUSB_SOURCE="$PWD/target/x4-tinyusb"
git clone --depth 1 --branch 0.19.0 https://github.com/hathach/tinyusb.git "$TINYUSB_SOURCE"
cc -std=c11 -Wall -Wextra -Werror -Iplatforms/esp32/drive -I"$TINYUSB_SOURCE/src" \
  platforms/esp32/drive/medium.c platforms/esp32/drive/test_medium.c -o target/test-medium
target/test-medium
python3 -B platforms/esp32/tailnet/build.py
cargo test --locked --offline --manifest-path platforms/esp32/firmware/Cargo.toml --features x4-tailnet --bin sinopia-s3
```

[build.py](build.py) checks the pin, copies the component to a temporary
directory and assigns a free lwIP interface index before publication on
the TCP/IP task. A checked hook selects one peer from the authenticated
map on the coordination task, before hostname truncation and queueing.
The verifier stages the same changes. The original checkout stays unchanged. The ELF goes
under `platforms/esp32/firmware/target/tailnet/xtensa-esp32s3-espidf/release/`.
No enrollment key, Wi-Fi configuration or service credential belongs
in the build. The firmware uses RAM for the station. The default SDK logs
and provider management services are disabled. The Rust worker owns one
client per job. After each HTTPS exchange, `sinopia_ml_disconnect(ctx)`
releases TLS and invalidates I/O while retaining the selected peer,
original port and WireGuard route. A live context without a TLS handle
returns zero as well. A socket close error returns −1 and blocks reuse.
Always finish with `sinopia_ml_close(ctx)` before shutting down Wi-Fi,
including on cancellation or error. A stop timeout blocks new clients
until reboot. The native layer never retries an HTTP request.

The [identity adapter](native/identity.h) uses only the `sinopia_ts`
namespace in the shared NVS partition. Before contacting the coordinator
it loads or creates a versioned machine, node and discovery key record.
New keys must commit and read back successfully. Storage errors stop
enrollment. No partition erase or factory reset is attempted. NVS can
move pages during maintenance. The WireGuard timestamp floor uses the same
namespace. The build disables the provider's persistent peer cache.
Each check still obtains a new map and verifies the selected peer.
See [local sign-out and storage risks](../x4-networking.md#tailscale-sign-in).

The native profile uses the SDK's default allocator for TLS so allocations
over 4 KiB can use PSRAM. The serial diagnostics report route readiness,
free and largest internal blocks, numeric TLS errors, request completion,
HTTP status and shutdown failure. Keep logs private. Do not log hostnames,
authorization links, credentials or responses.

## What passes

* The [NVS fixture](main/identity_test.h) restarts the emulated board,
  compares all three public keys and checks the handshake timestamp.
  It exercises full storage, malformed state, sign-out, replacement identity and
  preservation of a sentinel in a separate namespace.
* [Synthetic maps](main/peer_test.h) exercise full and short names,
  a peer after the first four entries, ambiguity, removal, expiry and
  non-tailnet addresses. Resolution takes one pass through an already
  decoded map with fixed extra storage. No system lookup of the private
  hostname occurs.
* The [probe](main/probe.c) rejects an absent or down interface, an
  address mismatch and duplicate interface indices. It attaches a
  temporary driverless interface to lwIP, binds a TCP socket with
  `SO_BINDTODEVICE`, removes the interface and verifies a fresh bind fails.
* Ten real client initialization, start, stop and destroy cycles run
  without connectivity. Each polls after 200 ms and samples released
  heap after another 100 ms. The verifier rejects a drop over 1 KiB from
  the first released sample in any later released sample.
* The probe checks the [same route, approval transition and TLS setup](native/route.h)
  used by the firmware. A synthetic pair of lwIP interfaces carries three
  independent TLS handshakes and synthetic BookOrbit GETs. Each must
  present the original SNI and pass the firmware's TLS-only teardown.
  A separate mismatched hostname must fail certificate verification.
  Only this fixture substitutes a disposable test root.
* The probe samples free heap 100 ms after releasing both endpoints.
  Relative to the first release, it allows at most 4 KiB loss in each
  pool and a 32 KiB reduction in the largest internal block. These are
  regression thresholds allowing for retained TCP state and fragmentation.
  They do not measure the peak heap cost of a live tunnel.
* The [host workflow](../firmware/src/x4_board/daily/workflow.rs) enters
  the form by touch, presents the approval address, compares an EPUB
  through a simulated native boundary and returns to the saved page.
  The [restore](../firmware/src/x4_board/daily/workflow/restore.rs) and
  [send](../firmware/src/x4_board/daily/workflow/publish.rs) scenarios
  also test restart, confirmed replacement and stale read-back.
  The [failure tests](../firmware/src/x4_board/network/tests/native.rs)
  exercise cancellation, timeout, untrusted URLs, loss of authorization
  and teardown failures.

## Limits

The [provider bridge](native/session.c) depends on private MicroLink
interfaces. Review those and [ESP-TLS binding](https://github.com/espressif/esp-idf/blob/v5.5.5/components/esp-tls/esp_tls.c)
before changing either pin. It admits only the selected peer to the
four-slot provider and checks the WireGuard interface before each I/O.
The standalone probe never joins a tailnet. Its offline lifecycle samples
exclude the reader, live peer map, Wi-Fi and TLS exchange. Measure actual
direct and relay paths, cancellation, power, free memory and same-page
return separately before relying on this for daily reading.
