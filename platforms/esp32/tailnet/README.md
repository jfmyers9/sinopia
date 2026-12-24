# Native tunnel feasibility on ESP32-S3

This standalone ESP-IDF 5.5.5 experiment links a pinned
[MicroLink revision](https://github.com/CamM2325/microlink/tree/ebfd26ac770422f84492756efc298a11363d0f30)
and runs **only in QEMU with networking disabled**. Never flash the
standalone image. It has its own partition layout. The reader firmware
does not build or include this component.

## Reproduce offline

Use the ESP32-S3 IDF environment, its Python interpreter, Xtensa tools
and Espressif QEMU on PATH. Fetch the public dependency once outside
the source tree. Do not add credentials. From the repository root run

```sh
export ML_SOURCE="$PWD/target/microlink"
git clone https://github.com/CamM2325/microlink.git "$ML_SOURCE"
git -C "$ML_SOURCE" checkout --detach "$(cat platforms/esp32/tailnet/revision)"
python3 -B platforms/esp32/tailnet/verify.py
```

The verifier checks the revision and component tree, disables the IDF
component manager, builds in a temporary directory and checks the ELF
for the actual tunnel lifecycle and ESP-TLS symbols. Ignore generic
deployment suggestions printed by the SDK. Only disposable virtual
flash is created. No NVS initialization, Wi-Fi driver, login or service
credentials are supplied. The provider attempts discovery while offline.
QEMU has no network interface to reach the outside world.

## What passes

* The [probe](main/probe.c) rejects an absent or down interface, an
  address mismatch and duplicate interface indices. It attaches a
  temporary driverless interface to lwIP, binds a TCP socket with
  `SO_BINDTODEVICE`, removes the interface and verifies a fresh bind fails.
* Ten real client initialization, start, stop and destroy cycles run
  without connectivity. Each polls after 200 ms and samples released
  heap after another 100 ms. The verifier rejects a drop over 1 KiB from
  the first released sample in any later released sample.
* Round 26 produced a 651,920-byte **standalone** app. The largest
  sampled decreases from baseline were 52,980 bytes of internal heap
  and 21,824 bytes of PSRAM. The largest contiguous free internal block
  fell to 192,512 bytes. The final released sample had 12 fewer internal
  bytes and the same free PSRAM as the first released sample. These
  measurements exclude a book, panel, Wi-Fi, enrollment, online peer
  map, TLS handshake and live traffic. They cannot predict peak usage
  in the reader or the incremental size of a combined image.

## Before connecting a reader

The upstream [TCP helper](https://github.com/CamM2325/microlink/blob/ebfd26ac770422f84492756efc298a11363d0f30/components/microlink/src/ml_tcp.c)
can continue on bind failure. The probe instead links a connection step
that requires a live peer, binds to the WireGuard interface and uses a
numeric destination with the original certificate name. This step is
**link-tested only**. No TLS handshake runs in the probe. It relies on
private provider APIs. Review them and [ESP-TLS binding](https://github.com/espressif/esp-idf/blob/v5.5.5/components/esp-tls/esp_tls.c)
before changing either pin. The provider manually inserts its interface
into lwIP. Check actual index uniqueness with a station attached and
keep the interface stable through shutdown. Fail closed on ambiguity.

The [Rust host fixtures](../firmware/src/x4_board/network/tests/tailnet.rs)
check an authorized peer pin, expiry, certificate identity, cancellation
and teardown using synthetic direct and relay streams. The normal
experimental firmware rejects ts.net destinations before Wi-Fi starts.
It does not use the synthetic provider.

Before enabling a real provider, isolate enrollment and revocation from
CrossPoint storage, enforce bounded shutdown while connected, and join
these two paths. Use a separately authorized test tailnet and synthetic
service to verify direct and relay traffic, certificate rejection, peer
expiry and loss of the route without a LAN retry. Measure combined
reader memory, power and same-page return before any daily deployment.
